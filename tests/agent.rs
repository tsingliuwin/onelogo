use onelogo::agent::config::LlmConfig;
use onelogo::agent::llm::{self, AssistantTurn, LlmEvent, Message, ToolCall};
use onelogo::agent::session::{self, AgentEvent, TurnInput, NUDGE};
use onelogo::agent::tools;
use onelogo::model::{Document, ShapeKind};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

fn sse(chunks: &[Value]) -> String {
    let mut s = String::new();
    for c in chunks {
        s.push_str(&format!("data: {}\n\n", c));
    }
    s.push_str("data: [DONE]\n\n");
    s
}

#[test]
fn parses_content_and_split_tool_call_arguments() {
    let text = sse(&[
        json!({"choices":[{"delta":{"content":"设计"},"finish_reason":null}]}),
        json!({"choices":[{"delta":{"content":"一个"},"finish_reason":null}]}),
        json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_1","type":"function","function":{"name":"add_circle","arguments":"{\"x\":"}}]},"finish_reason":null}]}),
        json!({"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":" 512, \"y\": 512, \"r\": 300}"}}]},"finish_reason":null}]}),
        json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}]}),
    ]);
    let events = llm::parse_sse(&text).unwrap();
    assert_eq!(events[0], LlmEvent::Delta("设计".into()));
    assert_eq!(events[1], LlmEvent::Delta("一个".into()));
    // 参数流完即报 ToolReady（不等流结束），携带拼装完整的调用
    match &events[2] {
        LlmEvent::ToolReady(tc) => {
            assert_eq!(tc.id, "call_1");
            assert_eq!(tc.function.name, "add_circle");
            assert_eq!(tc.args().unwrap(), json!({"x": 512, "y": 512, "r": 300}));
        }
        other => panic!("unexpected {other:?}"),
    }
    match &events[3] {
        LlmEvent::Done(turn) => {
            assert_eq!(turn.text, "设计一个");
            assert_eq!(turn.tool_calls.len(), 1);
            assert_eq!(turn.tool_calls[0].id, "call_1");
            assert_eq!(turn.tool_calls[0].args().unwrap(), json!({"x": 512, "y": 512, "r": 300}));
        }
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(events.len(), 4);
}

#[test]
fn tool_ready_fires_when_index_advances() {
    // 多个工具调用：index 前进时前一个立即完成，不必等 [DONE]
    let text = sse(&[
        json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c1","function":{"name":"add_circle","arguments":"{\"x\":1}"}}]},"finish_reason":null}]}),
        json!({"choices":[{"delta":{"tool_calls":[{"index":1,"id":"c2","function":{"name":"add_rect","arguments":"{\"x\":2}"}}]},"finish_reason":null}]}),
        json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}]}),
    ]);
    let events = llm::parse_sse(&text).unwrap();
    let ready: Vec<&str> = events
        .iter()
        .filter_map(|e| match e {
            LlmEvent::ToolReady(tc) => Some(tc.function.name.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(ready, vec!["add_circle", "add_rect"]);
    // 第一个在流中就绪（先于最后一个与 Done）
    assert!(matches!(&events[0], LlmEvent::ToolReady(tc) if tc.id == "c1"));
    assert!(matches!(events.last(), Some(LlmEvent::Done(_))));
    if let LlmEvent::Done(turn) = events.last().unwrap() {
        assert_eq!(turn.tool_calls.len(), 2);
    }
}

#[test]
fn request_body_carries_tools_and_stream() {
    let cfg = LlmConfig::default();
    let msgs = vec![Message::system("s"), Message::user("hi")];
    let body = llm::build_request(&cfg, &msgs, &tools::schemas());
    assert_eq!(body["stream"], true);
    assert_eq!(body["tool_choice"], "auto");
    assert_eq!(body["model"], cfg.model);
    assert!(body["tools"].as_array().unwrap().len() >= 15);
    let without = llm::build_request(&cfg, &msgs, &json!([]));
    assert!(without.get("tools").is_none());
}

/// 假请求：按调用次序返回预设回复。
fn scripted(
    script: Vec<Vec<LlmEvent>>,
) -> impl Fn(&LlmConfig, &[Message], &Value, &mut dyn FnMut(LlmEvent)) -> Result<(), String> {
    let n = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    move |_cfg, _msgs, _tools, sink: &mut dyn FnMut(LlmEvent)| {
        let i = n.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        match script.get(i) {
            Some(evs) => {
                for ev in evs.clone() {
                    sink(ev);
                }
                Ok(())
            }
            None => Err("no more script".to_string()),
        }
    }
}

fn tool_round(calls: Vec<ToolCall>) -> Vec<LlmEvent> {
    vec![LlmEvent::Done(onelogo::agent::llm::AssistantTurn { text: String::new(), tool_calls: calls })]
}

#[test]
fn turn_executes_tools_and_fills_region() {
    let script = vec![
        tool_round(vec![
            ToolCall::new("c1", "add_circle", r#"{"x":512,"y":512,"r":300}"#),
            ToolCall::new("c2", "list_regions", r#"{"unfilled_only":true}"#),
        ]),
        tool_round(vec![ToolCall::new("c3", "fill_region", r##"{"x":512,"y":512,"color":"#1F6FEB"}"##)]),
        vec![
            LlmEvent::Delta("完成".into()),
            LlmEvent::Done(onelogo::agent::llm::AssistantTurn { text: "完成".into(), tool_calls: vec![] }),
        ],
    ];
    let (tx, mut rx) = futures::channel::mpsc::unbounded();
    let doc = Document::new(Default::default());
    let cancel = AtomicBool::new(false);
    let handle = std::thread::spawn(move || {
        session::run_turn(
            &LlmConfig::default(),
            TurnInput { user_message: "画一个圆".into(), ..Default::default() },
            doc,
            &tx,
            &scripted(script),
            &cancel,
        )
    });
    handle.join().unwrap();
    let mut events = Vec::new();
    while let Ok(Some(ev)) = rx.try_next() {
        events.push(ev);
    }
    let names: Vec<String> = events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::ToolStart { name, .. } => Some(name.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(names, vec!["add_circle", "list_regions", "fill_region"]);
    assert!(events.iter().all(|e| !matches!(e, AgentEvent::ToolEnd { ok: false, .. })));
    let doc_changes = events.iter().filter(|e| matches!(e, AgentEvent::DocChanged(_))).count();
    assert_eq!(doc_changes, 2, "add_circle and fill_region change the document");
    let done = events.iter().rev().find_map(|e| match e {
        AgentEvent::Done { messages, .. } => Some(messages.clone()),
        _ => None,
    }).expect("done event");
    // system, user, [assistant(2 calls), tool, tool], [assistant(1 call), tool], assistant
    assert_eq!(done.len(), 8);
    assert_eq!(done[0].role, "system");
    assert_eq!(done[1].role, "user");
    assert_eq!(done[2].role, "assistant");
    assert_eq!(done[2].tool_calls.as_ref().unwrap().len(), 2);
    assert_eq!(done[3].tool_call_id.as_deref(), Some("c1"));
    assert_eq!(done[4].tool_call_id.as_deref(), Some("c2"));
    let last: Value = serde_json::from_str(&done[6].content).unwrap();
    assert_eq!(last["tool_calls"], 3);
    assert_eq!(done[5].tool_calls.as_ref().unwrap().len(), 1);
    assert_eq!(done[6].tool_call_id.as_deref(), Some("c3"));
    assert_eq!(done[7].role, "assistant");
    assert_eq!(done[7].content, "完成");
    assert_eq!(session::trim_history(&done).len(), 7);
}

#[test]
fn turn_executes_tools_as_they_stream() {
    // 流中执行：ToolReady 一到就执行并发 ToolStart（先于后续文字增量），
    // 结果消息在 assistant 消息之后按调用顺序并入，文档随流生效
    let c1 = ToolCall::new("c1", "add_circle", r#"{"x":512,"y":512,"r":300}"#);
    let script = vec![
        vec![
            LlmEvent::ToolReady(c1.clone()),
            LlmEvent::Delta("画好了".into()),
            LlmEvent::Done(onelogo::agent::llm::AssistantTurn {
                text: "画好了".into(),
                tool_calls: vec![c1],
            }),
        ],
        vec![LlmEvent::Done(onelogo::agent::llm::AssistantTurn {
            text: "完成".into(),
            tool_calls: vec![],
        })],
    ];
    let (tx, mut rx) = futures::channel::mpsc::unbounded();
    let doc = Document::new(Default::default());
    let cancel = AtomicBool::new(false);
    let handle = std::thread::spawn(move || {
        session::run_turn(
            &LlmConfig::default(),
            TurnInput { user_message: "画一个圆".into(), ..Default::default() },
            doc,
            &tx,
            &scripted(script),
            &cancel,
        )
    });
    handle.join().unwrap();
    let mut events = Vec::new();
    while let Ok(Some(ev)) = rx.try_next() {
        events.push(ev);
    }
    // 工具事件先于后续文字：画布在模型还在生成时就更新
    let tool_start = events.iter().position(|e| matches!(e, AgentEvent::ToolStart { .. })).unwrap();
    let text_at = events.iter().position(|e| matches!(e, AgentEvent::TextDelta(s) if s == "画好了")).unwrap();
    assert!(tool_start < text_at, "ToolStart must precede later text delta");
    // 事件流中就有文档变更（不用等 Done）
    assert!(events.iter().take(tool_start + 3).any(|e| matches!(e, AgentEvent::DocChanged(_))));
    let done = events.iter().rev().find_map(|e| match e {
        AgentEvent::Done { messages, .. } => Some(messages.clone()),
        _ => None,
    }).expect("done event");
    // system, user, assistant(tool_calls), tool(c1), assistant("完成")
    assert_eq!(done.len(), 5);
    assert_eq!(done[2].role, "assistant");
    assert_eq!(done[2].tool_calls.as_ref().unwrap().len(), 1);
    assert_eq!(done[3].tool_call_id.as_deref(), Some("c1"));
    assert_eq!(done[3].role, "tool");
    // 工具结果带有本回合的调用次数，模型据此控制打磨的轮数
    let payload: Value = serde_json::from_str(&done[3].content).unwrap();
    assert_eq!(payload["tool_calls"], 1);
    assert_eq!(done[4].content, "完成");
}

#[test]
fn turn_runs_the_methodology_flow() {
    // 新流程走一遍：先黑白 → 适配关键线 → 检查 → 上色 → 再检查 → 交付说明
    let script = vec![
        tool_round(vec![
            ToolCall::new("c1", "add_pattern", r#"{"kind":"concentric","r":300,"count":3,"ratio":0.6}"#),
            ToolCall::new("c2", "fill_region", r##"{"x":512,"y":512,"color":"#111111"}"##),
            // 黑白剪影：中心圆盘和最外圈的环
            ToolCall::new("c2b", "fill_region", r##"{"x":752,"y":512,"color":"#111111"}"##),
        ]),
        tool_round(vec![ToolCall::new("c2c", "check_design", r#"{}"#)]),
        tool_round(vec![ToolCall::new("c3", "fit_design", r#"{}"#)]),
        tool_round(vec![ToolCall::new("c4", "check_design", r#"{}"#)]),
        // 上色：适配后外环落在半径 282–469 之间
        tool_round(vec![ToolCall::new("c5", "set_fill_color", r##"{"x":887,"y":512,"color":"#1B2A4A"}"##)]),
        tool_round(vec![ToolCall::new("c6", "check_design", r#"{}"#)]),
        vec![
            LlmEvent::Delta("设计完成".into()),
            LlmEvent::Done(onelogo::agent::llm::AssistantTurn {
                text: "设计完成".into(),
                tool_calls: vec![],
            }),
        ],
    ];
    let (tx, mut rx) = futures::channel::mpsc::unbounded();
    let doc = Document::new(Default::default());
    let cancel = AtomicBool::new(false);
    let handle = std::thread::spawn(move || {
        session::run_turn(
            &LlmConfig::default(),
            TurnInput { user_message: "为一家咖啡馆设计极简 logo".into(), ..Default::default() },
            doc,
            &tx,
            &scripted(script),
            &cancel,
        )
    });
    handle.join().unwrap();
    let mut events = Vec::new();
    while let Ok(Some(ev)) = rx.try_next() {
        events.push(ev);
    }
    let names: Vec<String> = events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::ToolStart { name, .. } => Some(name.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        names,
        vec![
            "add_pattern",
            "fill_region",
            "fill_region",
            "check_design",
            "fit_design",
            "check_design",
            "set_fill_color",
            "check_design",
        ]
    );
    assert!(events.iter().all(|e| !matches!(e, AgentEvent::ToolEnd { ok: false, .. })));
    // 聊天面板里的摘要
    let summaries: Vec<String> = events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::ToolEnd { summary, .. } => Some(summary.clone()),
            _ => None,
        })
        .collect();
    assert!(summaries.iter().any(|s| s == "主体已对齐圆形关键线"), "{summaries:?}");
    assert!(summaries.iter().any(|s| s.starts_with("设计检查：")), "{summaries:?}");
    // 适配会改动文档：画布随之更新
    let doc_changes = events.iter().filter(|e| matches!(e, AgentEvent::DocChanged(_))).count();
    assert_eq!(doc_changes, 5, "add_pattern, two fills, fit_design, set_fill_color");
    let last = events.iter().rev().find_map(|e| match e {
        AgentEvent::DocChanged(d) => Some(d.clone()),
        _ => None,
    }).expect("doc");
    let color_at = |d: &Document, x: f64, y: f64| {
        d.face_at(onelogo::geometry::Pt::new(x, y)).and_then(|f| d.fill_color_of_face(f)).map(|c| c.to_hex())
    };
    assert_eq!(color_at(&last, 512.0, 512.0).as_deref(), Some("#111111"));
    assert_eq!(color_at(&last, 887.0, 512.0).as_deref(), Some("#1B2A4A"));
    assert_eq!(color_at(&last, 737.0, 512.0), None);
    // 第二次检查：主体已经对齐关键线
    let done = events.iter().rev().find_map(|e| match e {
        AgentEvent::Done { messages, .. } => Some(messages.clone()),
        _ => None,
    }).expect("done");
    let checks: Vec<&Message> = done.iter().filter(|m| m.role == "tool" && m.content.contains("preview_16")).collect();
    // 三次检查：适配之前主体偏小，适配之后不再有这个问题
    assert_eq!(checks.len(), 3);
    assert!(checks[0].content.contains("整体偏小"));
    assert!(checks[1].content.contains("\"keyline\":{\"name\":\"circle\""));
    assert!(!checks[1].content.contains("整体偏小"));
    assert!(!checks[2].content.contains("整体偏小"));
}

#[test]
fn tools_cover_the_workflow() {
    let mut doc = Document::new(Default::default());
    let call = |name: &str, args: Value| ToolCall::new("t", name, args.to_string());
    let added = tools::execute(&mut doc, &call("add_pattern", json!({"kind":"overlapping_circles","r":150,"cols":3,"rows":3}))).unwrap();
    assert_eq!(added["ids"].as_array().unwrap().len(), 9);
    assert!(doc.shapes.iter().all(|s| s.geom.kind() == ShapeKind::Circle));

    let regions = tools::execute(&mut doc, &call("list_regions", json!({"max_results":200}))).unwrap();
    assert_eq!(regions["total"], 33);
    // 取一个被两个圆覆盖的"花瓣"区域，它有对称副本可供 fill_similar
    let first = regions["regions"].as_array().unwrap().iter().find(|r| r["depth"] == 2).expect("depth-2 region");
    let (x, y) = (first["x"].as_f64().unwrap(), first["y"].as_f64().unwrap());
    assert!(doc.face_at(onelogo::geometry::Pt::new(x, y)).is_some(), "representative point must be inside a region");

    let filled = tools::execute(&mut doc, &call("fill_region", json!({"x":x,"y":y,"color":"navy"}))).unwrap();
    assert_eq!(filled["color"], "#1E2A3A");
    assert_eq!(doc.filled_face_count(), 1);

    let similar = tools::execute(&mut doc, &call("fill_similar", json!({"x":x,"y":y,"color":"gold"}))).unwrap();
    assert!(similar["changed"].as_u64().unwrap() >= 1);
    // 回归：fill_similar 对已填色区域不再静默跳过，已填 navy 的区域被统一改成 gold
    assert_eq!(
        doc.fill_color_of_face(doc.face_at(onelogo::geometry::Pt::new(x, y)).unwrap()),
        Some(tools::parse_color("gold").unwrap())
    );

    let preview = tools::execute(&mut doc, &call("preview", json!({}))).unwrap();
    let grid = preview["grid"].as_str().unwrap();
    assert_eq!(grid.lines().count(), 40);
    assert!(grid.lines().all(|l| l.chars().count() == 40));
    assert!(grid.contains('A'));
    assert!(preview["legend"].as_str().unwrap().contains("=#"));

    // color null：一次取消所有相似区域的填充；省略 color 视为参数错误
    let unfilled = tools::execute(&mut doc, &call("fill_similar", json!({"x":x,"y":y,"color":null}))).unwrap();
    assert!(unfilled["changed"].as_u64().unwrap() >= 1);
    assert_eq!(doc.fill_color_of_face(doc.face_at(onelogo::geometry::Pt::new(x, y)).unwrap()), None);
    assert!(tools::execute(&mut doc, &call("fill_similar", json!({"x":x,"y":y}))).is_err());

    let listed = tools::execute(&mut doc, &call("list_shapes", json!({}))).unwrap();
    assert_eq!(listed.as_array().unwrap().len(), 9);

    tools::execute(&mut doc, &call("mirror_shapes", json!({"ids":[1,2],"horizontal":true}))).unwrap();
    tools::execute(&mut doc, &call("move_shape", json!({"id":1,"dx":10,"dy":0}))).unwrap();
    tools::execute(&mut doc, &call("rotate_shape", json!({"id":1,"deg":15}))).unwrap();
    tools::execute(&mut doc, &call("scale_shape", json!({"id":1,"factor":1.1}))).unwrap();
    tools::execute(&mut doc, &call("set_background", json!({"color":"#101010"}))).unwrap();
    assert_eq!(doc.artboard.background.map(|c| c.to_hex()), Some("#101010".to_string()));
    tools::execute(&mut doc, &call("add_polygon", json!({"x":512,"y":512,"r":300,"sides":6}))).unwrap();
    tools::execute(&mut doc, &call("add_rect", json!({"x":512,"y":512,"w":400,"h":200,"rotation_deg":45}))).unwrap();
    tools::execute(&mut doc, &call("add_line", json!({"x1":0,"y1":0,"x2":1024,"y2":1024}))).unwrap();
    tools::execute(&mut doc, &call("remove_shape", json!({"id":1}))).unwrap();
    let cleared = tools::execute(&mut doc, &call("clear", json!({}))).unwrap();
    assert_eq!(cleared["ok"], true);
    assert!(doc.shapes.is_empty());
}

#[test]
fn design_tools_check_fit_and_move() {
    use onelogo::geometry::Pt;
    // 同心圆：中心圆盘填深蓝，外环填金色，中间一圈留空
    let call = |name: &str, args: Value| ToolCall::new("t", name, args.to_string());
    let mut doc = Document::new(Default::default());
    tools::execute(&mut doc, &call("add_pattern", json!({"kind":"concentric","r":300,"count":3,"ratio":0.6}))).unwrap();
    tools::execute(&mut doc, &call("fill_region", json!({"x":512,"y":512,"color":"#1B2A4A"}))).unwrap();
    tools::execute(&mut doc, &call("fill_region", json!({"x":752,"y":512,"color":"#D4A017"}))).unwrap();

    // 检查：主体只有 600 宽，远小于关键线
    let before = tools::execute(&mut doc, &call("check_design", json!({}))).unwrap();
    assert_eq!(before["ink"]["w"], 600.0);
    assert_eq!(before["keyline"]["name"], "circle");
    assert_eq!(before["small_size"]["min_ok_px"], 16);
    let messages: Vec<&str> = before["issues"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["msg"].as_str().unwrap())
        .collect();
    assert!(messages.iter().any(|m| m.contains("整体偏小")), "{messages:?}");

    // 适配关键线：整体等比放大并居中
    let fitted = tools::execute(&mut doc, &call("fit_design", json!({}))).unwrap();
    assert_eq!(fitted["keyline"], "circle");
    // 适配的结果自带检查结论，不必紧接着再检查一次
    assert!(fitted["issues"].is_array());
    assert_eq!(fitted["min_ok_px"], 16);
    let w = fitted["ink"]["w"].as_f64().unwrap();
    assert!((w - 176.0 * 1024.0 / 192.0).abs() < 0.2, "ink width {w}");
    assert_eq!(fitted["ink"]["cx"], 512.0);
    assert_eq!(fitted["ink"]["cy"], 512.0);
    // 填色严格跟着各自的区域走：中心还是深蓝、外环还是金色，中间那圈仍然是空的
    let color_at = |doc: &Document, x: f64, y: f64| {
        doc.face_at(Pt::new(x, y)).and_then(|f| doc.fill_color_of_face(f)).map(|c| c.to_hex())
    };
    let k = w / 600.0;
    assert_eq!(color_at(&doc, 512.0, 512.0).as_deref(), Some("#1B2A4A"));
    assert_eq!(color_at(&doc, 512.0 + 240.0 * k, 512.0).as_deref(), Some("#D4A017"));
    assert_eq!(color_at(&doc, 512.0 + 144.0 * k, 512.0), None, "留空的一圈不能被染色");

    // 再检查：大小已经合格
    let after = tools::execute(&mut doc, &call("check_design", json!({}))).unwrap();
    let messages: Vec<&str> = after["issues"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["msg"].as_str().unwrap())
        .collect();
    assert!(!messages.iter().any(|m| m.contains("整体偏小")), "{messages:?}");
    let colors: Vec<&str> = after["colors"].as_array().unwrap().iter().map(|c| c["hex"].as_str().unwrap()).collect();
    // 颜色按面积从大到小排列：金色外环比中心圆盘大
    assert_eq!(colors, vec!["#D4A017", "#1B2A4A"]);
    assert_eq!(after["colors"][0]["rgb"], json!([212, 160, 23]));

    // 整体平移
    tools::execute(&mut doc, &call("move_design", json!({"dx":0,"dy":-20}))).unwrap();
    let moved = tools::execute(&mut doc, &call("check_design", json!({}))).unwrap();
    assert_eq!(moved["ink"]["cy"], 492.0);
    assert_eq!(moved["ink"]["w"], after["ink"]["w"]);
    assert_eq!(color_at(&doc, 512.0, 492.0).as_deref(), Some("#1B2A4A"));

    // 错误路径
    assert!(tools::execute(&mut doc, &call("fit_design", json!({"keyline":"nope"}))).is_err());
    let mut empty = Document::new(Default::default());
    assert!(tools::execute(&mut empty, &call("check_design", json!({}))).is_err());
    assert!(tools::execute(&mut empty, &call("fit_design", json!({}))).is_err());
}

#[test]
fn prompt_is_the_methodology_guide_and_names_every_tool() {
    let prompt = onelogo::agent::prompt::SYSTEM_PROMPT;
    assert!(prompt.contains("商业级几何 Logo 设计方法论与规范指南"));
    assert!(prompt.contains("关键线") && prompt.contains("先黑白，后色彩"));
    // 方法论里提到的工具必须都存在：文档与工具清单保持同步
    for t in tools::schemas().as_array().unwrap() {
        let name = t["function"]["name"].as_str().unwrap();
        assert!(prompt.contains(name), "方法论没有提到工具 {name}");
    }
    // 方法论要求先发散、排除套路，并且不再用示例颜色固定配色
    // 设计方向由模型按需求提出：方法论里写明先提出 3 个方向，并排除套路
    assert!(prompt.contains("提出 3 个") && prompt.contains("propose_design_directions") && prompt.contains("排除套路"));
    assert!(!prompt.contains("#1B2A4A"), "示例颜色会把所有配色引向同一种蓝");
    // 压缩摘要与设计方向并入系统提示词
    let with = onelogo::agent::prompt::system_prompt_with(Some("先前摘要"), None);
    assert!(with.starts_with(prompt));
    assert!(with.ends_with("先前摘要"));
    assert_eq!(onelogo::agent::prompt::system_prompt_with(None, None), prompt);
    // 新的设计：先提出设计方向的说明排在摘要之前
    let fresh = onelogo::agent::prompt::system_prompt_with(Some("先前摘要"), Some("# 本次是新的设计\n\n先提出方向"));
    assert!(fresh.starts_with(prompt) && fresh.ends_with("先前摘要"));
    assert!(fresh.contains("先提出方向"));
}

#[test]
fn add_motif_tool_stamps_fills_and_cuts() {
    let mut doc = Document::new(Default::default());
    let call = ToolCall::new("c1", "add_motif", r##"{"kind":"star","size":300,"count":5,"rotation_deg":-90,"color":"#B5541C"}"##);
    let out = tools::execute(&mut doc, &call).unwrap();
    assert_eq!(out["ids"].as_array().unwrap().len(), 5);
    assert_eq!(out["filled"], 6, "五个尖角与中心");
    assert_eq!(session::summarize(&out), "造型落笔：新增 5 个图形，填充 6 块区域");
    let ink = |d: &Document, x: f64, y: f64| {
        d.face_at(onelogo::geometry::Pt::new(x, y)).and_then(|f| d.fill_color_of_face(f)).map(|c| c.to_hex())
    };
    assert_eq!(ink(&doc, 512.0, 512.0 - 250.0).as_deref(), Some("#B5541C"));

    // color 为 null：在已有的星形上切出横向条纹（镂空）
    let call = ToolCall::new("c2", "add_motif", r#"{"kind":"bars","size":300,"count":5,"color":null}"#);
    let out = tools::execute(&mut doc, &call).unwrap();
    assert_eq!(session::summarize(&out), "造型落笔：新增 5 个图形，镂空 10 块区域");
    assert!(ink(&doc, 512.0, 512.0).is_none(), "条纹经过的间隙被镂空");

    // 参数不合法时给出原因，画板不变
    let before = doc.clone();
    let call = ToolCall::new("c3", "add_motif", r#"{"kind":"ring","size":300,"thickness":500,"color":"navy"}"#);
    let err = tools::execute(&mut doc, &call).unwrap_err();
    assert!(err.contains("thickness"), "{err}");
    assert_eq!(doc, before);
    let call = ToolCall::new("c4", "add_motif", r#"{"kind":"blob","size":300,"color":"navy"}"#);
    assert!(tools::execute(&mut doc, &call).unwrap_err().contains("未知造型"));
}

#[test]
fn region_listing_skips_slivers_at_tangencies() {
    // 相切处的碎面：代表点在边界上，列出来会让模型按点填色时填到相邻的大面（比如背景）上
    let mut doc = Document::new(Default::default());
    tools::execute(&mut doc, &ToolCall::new("c", "add_motif", r#"{"kind":"pin","size":500,"rotation_deg":33,"color":null}"#)).unwrap();
    let listed = tools::execute(&mut doc, &ToolCall::new("c", "list_regions", r#"{}"#)).unwrap();
    let regions = listed["regions"].as_array().unwrap();
    assert!(regions.iter().all(|r| r["area"].as_f64().unwrap() >= 100.0), "{regions:?}");
    let outer = doc.face_at(onelogo::geometry::Pt::new(5.0, 5.0)).unwrap();
    assert!(regions.iter().any(|r| r["id"].as_u64().unwrap() == outer as u64), "背景本身是一个正常的区域，照常列出");
    assert!(regions.iter().all(|r| r["id"].as_u64().unwrap() != 3), "面积为零的碎面不列出");
    // 按列出的代表点逐个给其余区域填色，背景始终不受影响
    for r in regions.iter().filter(|r| r["id"].as_u64().unwrap() != outer as u64) {
        let (x, y) = (r["x"].as_f64().unwrap(), r["y"].as_f64().unwrap());
        let id = r["id"].as_u64().unwrap() as usize;
        tools::execute(&mut doc, &ToolCall::new("c", "fill_region", &format!(r#"{{"x":{x},"y":{y},"color":"navy"}}"#))).unwrap();
        assert!(doc.fill_color_of_face(id).is_some(), "填 ({x}, {y}) 应当落在区域 {id} 上");
        assert!(doc.fill_color_of_face(outer).is_none(), "填 ({x}, {y}) 时背景被填色");
    }
    // 相切处不再产生面积为零的碎面（两个交点合并成一个切点）：明确要全部区域时，列出的就是全部的面
    let all = tools::execute(&mut doc, &ToolCall::new("c", "list_regions", r#"{"min_area":0}"#)).unwrap();
    assert_eq!(all["total"].as_u64().unwrap(), doc.arrangement.faces.len() as u64);
    assert_eq!(all["total"].as_u64().unwrap(), regions.len() as u64);

    // 真正细小的面（两个圆只重叠一丝）默认同样不列出，明确要时才列出
    let mut thin = Document::new(Default::default());
    tools::execute(&mut thin, &ToolCall::new("c", "add_circle", r#"{"x":512,"y":512,"r":300}"#)).unwrap();
    tools::execute(&mut thin, &ToolCall::new("c", "add_circle", r#"{"x":1111,"y":512,"r":300}"#)).unwrap();
    let hidden = tools::execute(&mut thin, &ToolCall::new("c", "list_regions", r#"{}"#)).unwrap();
    assert!(hidden["regions"].as_array().unwrap().iter().all(|r| r["area"].as_f64().unwrap() >= 100.0));
    let every = tools::execute(&mut thin, &ToolCall::new("c", "list_regions", r#"{"min_area":0}"#)).unwrap();
    assert!(every["regions"].as_array().unwrap().iter().any(|r| r["area"].as_f64().unwrap() < 100.0));
}

#[test]
fn design_direction_is_proposed_by_the_model_and_chosen_by_the_app() {
    use onelogo::agent::direction::{CreativeDirection, MARK};
    use onelogo::agent::llm::AssistantTurn;
    use std::sync::{Arc, Mutex};
    let proposals = r#"{"directions":[
        {"concept":"香气的涟漪，一圈圈荡开的弧也是杯口的涟漪","composition":"同心弧由密到疏","layers":"外圈的长弧 / 断开的短弧 / 中心的圆点","action":"渐变节奏","weight":"轻盈","palette":"墨绿"},
        {"concept":"一杯唤醒的晨光，杯口的弧线也是初升的太阳","composition":"主体偏置，小圆点在对侧配重","layers":"杯身的弧 / 杯口的热气 / 负空间里的月牙","action":"断开留白","weight":"厚重","palette":"酒红"},
        {"concept":"豆粒与叶脉共用一条弧线，一形两读","composition":"两形交叠","layers":"豆粒 / 叶脉 / 豆粒中央的镂空","action":"交叠换色","weight":"适中","palette":"靛青"}
    ]}"#;
    let concepts = ["香气的涟漪", "一杯唤醒的晨光", "豆粒与叶脉"];
    let script = vec![
        tool_round(vec![ToolCall::new("d1", "propose_design_directions", proposals)]),
        tool_round(vec![ToolCall::new("c1", "add_motif", r#"{"kind":"disc","size":300,"color":"navy"}"#)]),
        // 没做检查就想结束：应用提醒它继续（流程提示不显示在面板里），再结束一次才真正结束
        vec![LlmEvent::Done(AssistantTurn { text: "完成".into(), tool_calls: vec![] })],
        vec![LlmEvent::Done(AssistantTurn { text: "完成".into(), tool_calls: vec![] })],
    ];
    // 记录每次请求收到的系统提示词
    let inner = scripted(script);
    let systems = Arc::new(Mutex::new(Vec::new()));
    let seen = systems.clone();
    let request = move |cfg: &LlmConfig, msgs: &[Message], tools: &Value, sink: &mut dyn FnMut(LlmEvent)| {
        seen.lock().unwrap().push(msgs[0].content.clone());
        inner(cfg, msgs, tools, sink)
    };
    let (tx, mut rx) = futures::channel::mpsc::unbounded();
    let cancel = AtomicBool::new(false);
    let handle = std::thread::spawn(move || {
        session::run_turn(
            &LlmConfig::default(),
            TurnInput { user_message: "为一家独立咖啡馆设计 logo".into(), fresh_design: true, ..Default::default() },
            Document::new(Default::default()),
            &tx,
            &request,
            &cancel,
        )
    });
    handle.join().unwrap();
    let mut events = Vec::new();
    while let Ok(Some(ev)) = rx.try_next() {
        events.push(ev);
    }
    assert!(matches!(events.first(), Some(AgentEvent::ToolStart { name, .. }) if name == "propose_design_directions"));
    let first_end = events.iter().position(|e| matches!(e, AgentEvent::ToolEnd { .. })).expect("tool end");
    assert!(
        matches!(&events[first_end], AgentEvent::ToolEnd { ok: true, summary } if summary.starts_with("提出 3 个设计方向，选定「")),
        "{:?}",
        &events[first_end]
    );
    // 卡片排在提出方向的那次工具调用之后，内容是模型提出的方向之一
    let card = events.iter().position(|e| matches!(e, AgentEvent::Direction(_))).expect("direction card");
    assert!(card > first_end, "卡片排在工具调用之后");
    let AgentEvent::Direction(label) = &events[card] else { unreachable!() };
    let selected = concepts.iter().find(|c| label.contains(**c)).expect("选定的必须是模型提出的方向之一");
    assert!(label.starts_with("设计方向："));

    // 第一轮提示词要求先提出方向；选定之后，各轮的系统提示词都带着选定的方向
    let systems = systems.lock().unwrap().clone();
    assert_eq!(systems.len(), 4);
    assert!(systems[0].contains("本次是新的设计") && systems[0].contains("propose_design_directions"));
    assert!(!systems[0].contains("选定的设计方向"));
    for s in &systems[1..] {
        assert!(s.contains("选定的设计方向") && s.contains(selected));
    }
    assert!(events.iter().any(|e| matches!(e, AgentEvent::Notice(note) if note.contains("打磨"))));
    // 对话：system、用户需求、工具往返、方向（紧跟在工具结果之后，之后各轮可见）、后续往返
    let AgentEvent::Done { messages, .. } = events.into_iter().rev().find(|e| matches!(e, AgentEvent::Done { .. })).unwrap()
    else { unreachable!() };
    assert_eq!(messages.len(), 10);
    assert_eq!(messages[3].role, "tool");
    assert!(messages[3].tool_call_id.as_deref() == Some("d1"));
    let result: Value = serde_json::from_str(&messages[3].content).unwrap();
    assert!(result["selected"]["concept"].as_str().is_some_and(|c| c.contains(*selected)));
    assert!(result["selected"]["layers"].as_str().is_some());
    assert_eq!(result["tool_calls"], 1);
    assert!(messages[4].content.starts_with(MARK) && messages[4].content.contains(selected));
    assert_eq!(messages[5].role, "assistant");
    assert!(messages[8].content.starts_with(session::NUDGE) && messages[8].content.contains("check_design"));
    let items = onelogo::ui::chat::items_from_messages(&messages[1..]);
    // 用户的话、提出方向的工具行、方向卡片，然后是后续的往返；流程提示不显示
    assert_eq!(items.len(), 6);
    assert!(matches!(&items[0], onelogo::ui::chat::ChatItem::User(_)));
    assert!(matches!(&items[1], onelogo::ui::chat::ChatItem::Tool { name, ok: Some(true), .. } if name == "propose_design_directions"));
    assert!(matches!(&items[2], onelogo::ui::chat::ChatItem::Direction(t) if t.starts_with("设计方向：") && t.contains(selected) && t.contains("\n层次：")));

    // 新的设计里没有先提出方向就开始作画：被拦下并提示，画板不变；选定方向之后的作画才生效
    let script = vec![
        tool_round(vec![ToolCall::new("c1", "add_circle", r#"{"x":512,"y":512,"r":300}"#)]),
        tool_round(vec![ToolCall::new("d1", "propose_design_directions", proposals)]),
        tool_round(vec![ToolCall::new("c2", "add_motif", r#"{"kind":"disc","size":300,"color":"navy"}"#)]),
        vec![LlmEvent::Done(AssistantTurn { text: "完成".into(), tool_calls: vec![] })],
        vec![LlmEvent::Done(AssistantTurn { text: "完成".into(), tool_calls: vec![] })],
    ];
    let (tx, mut rx) = futures::channel::mpsc::unbounded();
    let cancel = AtomicBool::new(false);
    let handle = std::thread::spawn(move || {
        session::run_turn(
            &LlmConfig::default(),
            TurnInput { user_message: "为一家独立咖啡馆设计 logo".into(), fresh_design: true, ..Default::default() },
            Document::new(Default::default()),
            &tx,
            &scripted(script),
            &cancel,
        )
    });
    handle.join().unwrap();
    let mut events = Vec::new();
    while let Ok(Some(ev)) = rx.try_next() {
        events.push(ev);
    }
    let blocked = events.iter().find_map(|e| match e {
        AgentEvent::ToolEnd { ok: false, summary } if summary.contains("propose_design_directions") => Some(summary.clone()),
        _ => None,
    });
    assert!(blocked.is_some(), "直接作画的调用应当被拦下");
    assert_eq!(events.iter().filter(|e| matches!(e, AgentEvent::DocChanged(_))).count(), 1, "只有选定方向之后的调用才改动画板");
    assert!(events.iter().any(|e| matches!(e, AgentEvent::Direction(_))));

    // 不是新的设计：没有额外要求，直接作画的调用照常执行
    let seen = Arc::new(Mutex::new(String::new()));
    let seen2 = seen.clone();
    let request = move |_cfg: &LlmConfig, msgs: &[Message], _t: &Value, sink: &mut dyn FnMut(LlmEvent)| {
        *seen2.lock().unwrap() = msgs[0].content.clone();
        sink(LlmEvent::Done(AssistantTurn { text: "完成".into(), tool_calls: vec![] }));
        Ok(())
    };
    let (tx, _rx) = futures::channel::mpsc::unbounded();
    session::run_turn(
        &LlmConfig::default(),
        TurnInput { user_message: "把颜色改成红色".into(), ..Default::default() },
        Document::new(Default::default()),
        &tx,
        &request,
        &AtomicBool::new(false),
    );
    assert_eq!(*seen.lock().unwrap(), onelogo::agent::prompt::SYSTEM_PROMPT);

    // 重新设计：提示词列出这段对话里用过的方向；画板上已有内容时要先清空
    let history = vec![
        Message::user("为一家独立咖啡馆设计 logo"),
        Message::user(&format!("{MARK}设计方向：香气的涟漪（构图：…）。")),
    ];
    let seen = Arc::new(Mutex::new(String::new()));
    let seen2 = seen.clone();
    let request = move |_cfg: &LlmConfig, msgs: &[Message], _t: &Value, sink: &mut dyn FnMut(LlmEvent)| {
        *seen2.lock().unwrap() = msgs[0].content.clone();
        sink(LlmEvent::Done(AssistantTurn { text: "完成".into(), tool_calls: vec![] }));
        Ok(())
    };
    let mut doc = Document::new(Default::default());
    tools::execute(&mut doc, &ToolCall::new("c", "add_motif", r#"{"kind":"disc","size":300,"color":"navy"}"#)).unwrap();
    let (tx, _rx) = futures::channel::mpsc::unbounded();
    session::run_turn(
        &LlmConfig::default(),
        TurnInput { user_message: "换一个方向".into(), history, fresh_design: true, ..Default::default() },
        doc,
        &tx,
        &request,
        &AtomicBool::new(false),
    );
    let system = seen.lock().unwrap().clone();
    assert!(system.contains("香气的涟漪") && system.contains("先调用 clear"));

    // 提出的方向不够：说明原因，由模型修正后重试
    let mut doc = Document::new(Default::default());
    let two = r#"{"directions":[{"concept":"只有两个","composition":"a","layers":"甲 / 乙 / 丙","action":"b","weight":"适中","palette":"c"},{"concept":"第二个","composition":"a","layers":"甲 / 乙 / 丙","action":"b","weight":"适中","palette":"c"}]}"#;
    let err = tools::execute(&mut doc, &ToolCall::new("d", "propose_design_directions", two)).unwrap_err();
    assert!(err.contains("3 个"), "{err}");
    assert!(doc.shapes.is_empty());
    let list = CreativeDirection::parse_all(&serde_json::from_str::<Value>(proposals).unwrap()).unwrap();
    assert_eq!(list[1].weight, "厚重");
    let one = serde_json::json!({"concept":"甲","composition":"乙","layers":"A / B / C","action":"丙","weight":"适中","palette":"丁"});
    assert_eq!(CreativeDirection::from_value(&one).unwrap().concept, "甲");
}

#[test]
fn a_whole_canvas_transform_keeps_every_filled_region() {
    // 回归：相切处（胶囊端头的半圆与矩形在角点相切）带着舍入误差时，细分在整体缩放之后
    // 变了样——端头的半圆并进背景，种子点把整个背景染上色。fit_design 每次设计都会调用。
    let call = |name: &str, args: Value| ToolCall::new("t", name, args.to_string());
    let c = onelogo::geometry::Pt::new(512.0, 512.0);
    let filled_areas = |doc: &Document| -> Vec<f64> {
        let mut v: Vec<f64> = (0..doc.arrangement.faces.len())
            .filter(|&i| doc.fill_color_of_face(i).is_some())
            .map(|i| doc.arrangement.faces[i].area)
            .collect();
        v.sort_by(|a, b| a.total_cmp(b));
        v
    };
    for args in [
        json!({"kind":"pill","x":448,"y":416,"size":144,"thickness":48,"rotation_deg":45,"color":"#22282F"}),
        json!({"kind":"pill","x":512,"y":512,"size":200,"thickness":80,"color":"#22282F"}),
        json!({"kind":"pin","x":512,"y":512,"size":200,"rotation_deg":33,"color":"#22282F"}),
        json!({"kind":"drop","size":200,"x":512,"y":512,"color":"#22282F"}),
        json!({"kind":"wave","size":150,"x":512,"y":512,"color":"#22282F"}),
        json!({"kind":"leaf","x":512,"y":512,"size":200,"rotation_deg":-90,"color":"#22282F"}),
    ] {
        let mut doc = Document::new(Default::default());
        tools::execute(&mut doc, &call("add_motif", args.clone())).unwrap();
        let before = filled_areas(&doc);
        assert!(!before.is_empty(), "{args}");
        for factor in [0.79, 1.3] {
            let mut d = doc.clone();
            d.execute(onelogo::model::Command::TransformAll { factor, about: c, center: c }).unwrap();
            let after = filled_areas(&d);
            assert_eq!(after.len(), before.len(), "{args} ×{factor}: 每块填色都要保留");
            for (a, b) in after.iter().zip(before.iter()) {
                assert!((a - b * factor * factor).abs() <= 1e-3 * b * factor * factor, "{args} ×{factor}");
            }
            let (background, _) = d.arrangement.faces.iter().enumerate().max_by(|(_, a), (_, b)| a.area.total_cmp(&b.area)).unwrap();
            assert!(d.fill_color_of_face(background).is_none(), "{args} ×{factor}: 背景被染上色");
        }
    }
}

#[test]
fn trim_fills_cuts_filled_shapes_along_a_construction_shape() {
    // 回归（用户实测中反复出现）：模型想用一个三角形把条纹削成尖头，只能逐块取消、补填，
    // 同一件事做了四遍。沿一个构建图形的轮廓裁剪应当一步完成。
    let call = |name: &str, args: Value| ToolCall::new("t", name, args.to_string());
    let at = |doc: &Document, x: f64, y: f64| doc.fill_color_of_face(doc.face_at(onelogo::geometry::Pt::new(x, y)).unwrap());
    let mut doc = Document::new(Default::default());
    tools::execute(&mut doc, &call("add_circle", json!({"x":512,"y":512,"r":300}))).unwrap();
    tools::execute(&mut doc, &call("fill_region", json!({"x":512,"y":512,"color":"navy"}))).unwrap();
    // 另一个不相干的填色圆盘：不该被裁剪影响
    tools::execute(&mut doc, &call("add_circle", json!({"x":120,"y":120,"r":80}))).unwrap();
    tools::execute(&mut doc, &call("fill_region", json!({"x":120,"y":120,"color":"gold"}))).unwrap();
    let (navy, gold) = (at(&doc, 512.0, 512.0), at(&doc, 120.0, 120.0));

    // 横向的矩形把中间的圆盘切成中间一条和上下两个弓形，填色都跟着保留
    let band = tools::execute(&mut doc, &call("add_rect", json!({"x":512,"y":512,"w":640,"h":300}))).unwrap();
    let band = band["id"].as_u64().unwrap();
    assert_eq!(doc.filled_face_count(), 4);

    let out = tools::execute(&mut doc, &call("trim_fills", json!({"id":band}))).unwrap();
    assert_eq!(out["removed"], 2);
    assert_eq!(doc.filled_face_count(), 2);
    assert_eq!(at(&doc, 512.0, 512.0), navy, "the part inside the outline keeps its fill");
    assert_eq!(at(&doc, 512.0, 790.0), None, "the caps outside the outline are unfilled");
    assert_eq!(at(&doc, 120.0, 120.0), gold, "a shape the outline never cut is untouched");

    // 再裁一次已经没有可取消的填色
    let again = tools::execute(&mut doc, &call("trim_fills", json!({"id":band}))).unwrap();
    assert_eq!(again["removed"], 0);
    assert_eq!(doc.filled_face_count(), 2);

    // 直线没有"轮廓内外"之分
    let line = tools::execute(&mut doc, &call("add_line", json!({"x1":0,"y1":0,"x2":100,"y2":100}))).unwrap();
    let line = line["id"].as_u64().unwrap();
    assert!(tools::execute(&mut doc, &call("trim_fills", json!({"id":line}))).is_err());
}

#[test]
fn trim_fills_removes_pieces_whose_fill_indices_are_out_of_order() {
    // 回归：取消、补填过之后，填充的序号和面的序号并不同序。裁剪按面的顺序从后往前删，
    // 删掉一条后其余的序号都会前移，结果删错或者越界崩溃（真实模型的第一回合就这样中断过）。
    let call = |name: &str, args: Value| ToolCall::new("t", name, args.to_string());
    let at = |doc: &Document, x: f64, y: f64| doc.fill_color_of_face(doc.face_at(onelogo::geometry::Pt::new(x, y)).unwrap());
    let mut doc = Document::new(Default::default());
    for x in [212.0, 512.0, 812.0] {
        tools::execute(&mut doc, &call("add_circle", json!({"x":x,"y":512,"r":150}))).unwrap();
        tools::execute(&mut doc, &call("fill_region", json!({"x":x,"y":512,"color":"navy"}))).unwrap();
    }
    // 一条横带把三个圆盘各切成上、中、下三块
    let band = tools::execute(&mut doc, &call("add_rect", json!({"x":512,"y":512,"w":1000,"h":100}))).unwrap();
    let band = band["id"].as_u64().unwrap();
    assert_eq!(doc.filled_face_count(), 9);
    // 把六个弓形（上下各三个）取消，再从右往左补回来：靠左的面反而对应更大的填充序号
    tools::execute(&mut doc, &call("fill_similar", json!({"x":212,"y":400,"color":null}))).unwrap();
    assert_eq!(doc.filled_face_count(), 3);
    for x in [812.0, 512.0, 212.0] {
        for y in [400.0, 620.0] {
            tools::execute(&mut doc, &call("fill_region", json!({"x":x,"y":y,"color":"navy"}))).unwrap();
        }
    }
    assert_eq!(doc.filled_face_count(), 9);

    let out = tools::execute(&mut doc, &call("trim_fills", json!({"id":band}))).unwrap();
    assert_eq!(out["removed"], 6);
    assert_eq!(doc.filled_face_count(), 3);
    for x in [212.0, 512.0, 812.0] {
        assert!(at(&doc, x, 512.0).is_some(), "横带里的部分保留");
        assert_eq!(at(&doc, x, 400.0), None, "横带上方的弓形取消");
        assert_eq!(at(&doc, x, 620.0), None, "横带下方的弓形取消");
    }
}

#[test]
fn whole_canvas_moves_report_where_the_fills_are_now() {
    // 回归：fit_design 之后模型拿旧坐标去改色，填到了背景上。整体缩放、平移之后，
    // 结果里直接给出已填色区域的新坐标。
    let call = |name: &str, args: Value| ToolCall::new("t", name, args.to_string());
    let mut doc = Document::new(Default::default());
    tools::execute(&mut doc, &call("add_circle", json!({"x":512,"y":512,"r":400}))).unwrap();
    tools::execute(&mut doc, &call("fill_region", json!({"x":512,"y":512,"color":"navy"}))).unwrap();
    for (name, args) in [("fit_design", json!({})), ("move_design", json!({"dx":20,"dy":-30}))] {
        let out = tools::execute(&mut doc, &call(name, args)).unwrap();
        let regions = out["filled"]["regions"].as_array().unwrap();
        assert_eq!(regions.len(), doc.filled_face_count(), "{name}");
        for r in regions {
            let p = onelogo::geometry::Pt::new(r["x"].as_f64().unwrap(), r["y"].as_f64().unwrap());
            assert!(doc.fill_color_of_face(doc.face_at(p).unwrap()).is_some(), "{name}: ({}, {})", p.x, p.y);
        }
    }
}

#[test]
fn clear_after_filling_does_not_panic() {
    // 回归：clear 清空填充后沿用通用重算，其中的"填充继承"会按旧的"面 → 填充"映射
    // 去取已经被清掉的填充，真实模型清空重来时因此崩溃（数组越界）
    let empty = Document::new(Default::default());
    let probe = empty.arrangement.faces[0].sample; // 空画板唯一区域的代表点
    let call = |name: &str, args: Value| ToolCall::new("t", name, args.to_string());
    let mut doc = Document::new(Default::default());
    tools::execute(
        &mut doc,
        &call("add_circle", json!({"x":probe.x,"y":probe.y,"r":300})),
    )
    .unwrap();
    tools::execute(&mut doc, &call("fill_region", json!({"x":probe.x,"y":probe.y,"color":"#111111"}))).unwrap();
    assert!(doc.fill_color_of_face(doc.face_at(probe).unwrap()).is_some());

    tools::execute(&mut doc, &call("clear", json!({}))).unwrap();
    assert!(doc.shapes.is_empty() && doc.fills.is_empty());
    assert_eq!(doc.arrangement.faces.len(), 1);
    assert!(doc.face_fill.iter().all(|f| f.is_none()));
    // 清空之后可以正常重新开始
    tools::execute(&mut doc, &call("add_circle", json!({"x":512,"y":512,"r":300}))).unwrap();
    tools::execute(&mut doc, &call("fill_region", json!({"x":512,"y":512,"color":"navy"}))).unwrap();
    assert_eq!(doc.filled_face_count(), 1);
}

#[test]
fn a_tool_result_reports_fills_dropped_by_a_merge() {
    // 改动图形让一块填色并进了旁边没填色的区域：填色取消（不扩散过去），
    // 并且要写进结果里，模型才好当场处理
    let call = |name: &str, args: Value| ToolCall::new("t", name, args.to_string());
    let mut doc = Document::new(Default::default());
    tools::execute(&mut doc, &call("add_circle", json!({"x":512,"y":512,"r":300}))).unwrap();
    tools::execute(&mut doc, &call("add_circle", json!({"x":512,"y":770,"r":60}))).unwrap();
    let filled = tools::execute(&mut doc, &call("fill_region", json!({"x":512,"y":824,"color":"#2E86AB"}))).unwrap();
    assert!(filled.get("dropped_fills").is_none());
    assert_eq!(doc.filled_face_count(), 1);

    // 大圆缩小一半：小圆露在外面，小块并进了小圆其余没填色的部分
    let scaled = tools::execute(&mut doc, &call("scale_shape", json!({"id":1,"factor":0.5}))).unwrap();
    assert_eq!(doc.filled_face_count(), 0);
    assert_eq!(scaled["dropped_fills"]["count"], 1);
    assert_eq!(scaled["dropped_fills"]["regions"][0]["color"], "#2E86AB");

    // 只在这一个工具的结果里出现，不带到后面的结果里
    let next = tools::execute(&mut doc, &call("list_shapes", json!({}))).unwrap();
    assert!(next.get("dropped_fills").is_none());
}

#[test]
fn relationship_construction_is_exact() {
    // 回归：模型手算 r=360@(512,592) 想让顶点落在 r=320 的圆上，实际戳出 7.41px——
    // 贴合关系改由引擎构造后必须精确到浮点尾数
    let mut doc = Document::new(Default::default());
    let call = |name: &str, args: Value| ToolCall::new("t", name, args.to_string());
    tools::execute(&mut doc, &call("add_circle", json!({"x":512,"y":512,"r":320}))).unwrap();
    use onelogo::model::ShapeGeom;

    // 内接三角形：顶点精确落在圆上
    let g = tools::execute(&mut doc, &call("add_polygon", json!({"sides":3,"rotation_deg":90,"inscribed_in":1}))).unwrap();
    assert_eq!(g["id"], 2);
    for v in doc.shapes[1].geom.vertices() {
        let d = v.dist(onelogo::geometry::Pt::new(512.0, 512.0));
        assert!((d - 320.0).abs() < 1e-9, "顶点 {v:?} 偏离圆 {:+.3}px", d - 320.0);
    }

    // 外切三角形：每条边到圆心距离 = 内切圆半径（= 320）
    tools::execute(&mut doc, &call("add_polygon", json!({"sides":3,"circumscribed_around":1}))).unwrap();
    let ShapeGeom::Polygon { r: pr, sides, .. } = doc.shapes[2].geom else { panic!() };
    assert!((pr * (std::f64::consts::PI / sides as f64).cos() - 320.0).abs() < 1e-9, "内切半径应精确等于 320");

    // 内接于正多边形（共享外接圆）：六边形顶点也落在同一圆上
    tools::execute(&mut doc, &call("add_polygon", json!({"sides":6,"rotation_deg":-90,"inscribed_in":2}))).unwrap();
    for v in doc.shapes[3].geom.vertices() {
        let d = v.dist(onelogo::geometry::Pt::new(512.0, 512.0));
        assert!((d - 320.0).abs() < 1e-9, "共享外接圆：顶点距圆心应为 320");
    }

    // 圆内切于三角形（气孔式构造）：半径 = 320·cos(π/3) = 160
    let g = tools::execute(&mut doc, &call("add_circle", json!({"inscribed_in":2}))).unwrap();
    assert_eq!(g["id"], 5);
    let inr = 320.0 * (std::f64::consts::PI / 3.0).cos();
    match doc.shapes[4].geom {
        ShapeGeom::Circle { r, .. } => assert!((r - inr).abs() < 1e-9, "内切圆半径 {r} 应为 {inr}"),
        _ => panic!(),
    }

    // 两圆外切：圆心距 = 半径和
    tools::execute(&mut doc, &call("add_circle", json!({"x":932,"y":512,"tangent_to":1}))).unwrap();
    let ShapeGeom::Circle { r: r_ext, .. } = doc.shapes[5].geom else { panic!() };
    let d = onelogo::geometry::Pt::new(932.0, 512.0).dist(onelogo::geometry::Pt::new(512.0, 512.0));
    assert!((d - (320.0 + r_ext)).abs() < 1e-9, "外切圆心距应等于半径和");

    // 两圆内切：圆心距 = 半径差
    tools::execute(&mut doc, &call("add_circle", json!({"x":612,"y":512,"tangent_to":1,"internal":true}))).unwrap();
    let ShapeGeom::Circle { r: r_int, .. } = doc.shapes[6].geom else { panic!() };
    assert!((r_int - 220.0).abs() < 1e-9, "内切半径 = 320 - 100");
    assert!((100.0 - (320.0 - r_int)).abs() < 1e-9);

    // 关系参数的错误路径
    assert!(tools::execute(&mut doc, &call("add_polygon", json!({"sides":3,"inscribed_in":99}))).is_err(), "目标不存在");
    assert!(tools::execute(&mut doc, &call("add_circle", json!({"x":512,"y":512,"tangent_to":2}))).is_err(), "tangent_to 目标应是圆");
    assert!(tools::execute(&mut doc, &call("add_circle", json!({"x":530,"y":512,"tangent_to":1}))).is_err(), "圆心太近无法外切");
    assert!(tools::execute(&mut doc, &call("add_circle", json!({"x":512,"y":512}))).is_err(), "无关系时缺少 r 应报错");
}

#[test]
fn tools_report_errors_without_panicking() {
    let mut doc = Document::new(Default::default());
    let call = |name: &str, args: Value| ToolCall::new("t", name, args.to_string());
    assert!(tools::execute(&mut doc, &call("nope", json!({}))).is_err());
    assert!(tools::execute(&mut doc, &call("add_circle", json!({"x":1,"y":1}))).is_err());
    assert!(tools::execute(&mut doc, &call("fill_region", json!({"x":-5,"y":10,"color":"#000000"}))).is_err());
    assert!(tools::execute(&mut doc, &call("fill_region", json!({"x":10,"y":10,"color":"notacolor"}))).is_err());
    assert!(tools::execute(&mut doc, &call("move_shape", json!({"id":999,"dx":1,"dy":1}))).is_err());
    let bad = ToolCall::new("t", "list_shapes", "{not json");
    assert!(tools::execute(&mut doc, &bad).is_err());
}

#[test]
fn settings_roundtrip_and_defaults() {
    // 设置文件是 JSON：llm 平铺 + 工作区
    let text = serde_json::to_string_pretty(&onelogo::settings::Settings::default()).unwrap();
    let back: onelogo::settings::Settings = serde_json::from_str(&text).unwrap();
    assert_eq!(back.llm.chat_url(), "https://open.bigmodel.cn/api/paas/v4/chat/completions");
    assert_eq!(back.workspaces, vec![onelogo::model::files::default_dir()]);
    assert!(back.show_files);
    // 缺字段走默认
    let partial: onelogo::settings::Settings =
        serde_json::from_str("{\"api_key\":\"k\",\"base_url\":\"http://localhost:1234/\",\"workspaces\":[]}").unwrap();
    assert_eq!(partial.llm.base_url, "http://localhost:1234/");
    assert_eq!(partial.llm.model, LlmConfig::default().model);
    assert!(partial.llm.is_configured());
    assert!(partial.show_files, "缺失的 show_files 默认 true");
}

/// 极简 HTTP 服务：按脚本顺序每个连接回一次响应（状态码、额外头、body）。
fn serve(script: Vec<(u16, &'static str, String)>) -> (String, std::thread::JoinHandle<()>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let handle = std::thread::spawn(move || {
        for (status, extra, body) in script {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
            let mut len = 0usize;
            loop {
                let mut line = String::new();
                std::io::BufRead::read_line(&mut reader, &mut line).unwrap();
                if line.trim().is_empty() {
                    break;
                }
                if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    len = v.trim().parse().unwrap_or(0);
                }
            }
            let mut buf = vec![0u8; len];
            std::io::Read::read_exact(&mut reader, &mut buf).unwrap();
            let mut resp = format!(
                "HTTP/1.1 {status} S\r\nContent-Length: {}\r\nConnection: close\r\n",
                body.len()
            );
            resp.push_str(extra);
            resp.push_str("\r\n");
            resp.push_str(&body);
            std::io::Write::write_all(&mut stream, resp.as_bytes()).unwrap();
            std::io::Write::flush(&mut stream).unwrap();
        }
    });
    (url, handle)
}

fn notes_sink() -> (
    std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    impl Fn(&str) + Clone,
) {
    let notes = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink = notes.clone();
    (notes, move |n: &str| sink.lock().unwrap().push(n.to_string()))
}

#[test]
fn rate_limit_retries_then_succeeds() {
    let ok_body = sse(&[json!({"choices":[{"delta":{"content":"好"},"finish_reason":"stop"}]})]);
    let (url, handle) = serve(vec![
        (429, "Retry-After: 0\r\n", "{}".into()),
        (429, "Retry-After: 0\r\n", "{}".into()),
        (200, "", ok_body),
    ]);
    let mut cfg = LlmConfig::default();
    cfg.base_url = url;
    let (notes, hook) = notes_sink();
    let mut events = Vec::new();
    llm::request_blocking_with_hook(
        &cfg,
        &[Message::user("hi")],
        &json!([]),
        &mut |ev| events.push(ev),
        &llm::RequestOptions {
            hook: Some(&hook),
            ..Default::default()
        },
    )
    .unwrap();
    handle.join().unwrap();
    assert!(matches!(events.last(), Some(LlmEvent::Done(_))));
    assert_eq!(notes.lock().unwrap().len(), 2, "两次限流各报告一次重试");
}

#[test]
fn rate_limit_gives_up_after_three_retries() {
    let (url, handle) = serve(vec![(429, "Retry-After: 0\r\n", "slow down".to_string()); 4]);
    let mut cfg = LlmConfig::default();
    cfg.base_url = url;
    let (notes, hook) = notes_sink();
    let err = llm::request_blocking_with_hook(
        &cfg,
        &[Message::user("hi")],
        &json!([]),
        &mut |_ev| {},
        &llm::RequestOptions {
            hook: Some(&hook),
            ..Default::default()
        },
    )
    .unwrap_err();
    handle.join().unwrap();
    assert!(err.contains("429"), "{err}");
    assert!(err.contains("已重试 3 次"), "{err}");
    assert_eq!(notes.lock().unwrap().len(), 3);
}

#[test]
fn history_compacts_and_persists_session() {
    use std::path::PathBuf;

    let dir = std::env::temp_dir().join("onelogo-compact-test");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let doc_path: PathBuf = dir.join("logo.onelogo.json");
    let doc_path_for_check = doc_path.clone();
    // session_store 用全局 sessions 目录：开头先清掉历史残留，保证测试隔离
    onelogo::agent::session_store::remove(&doc_path);

    // 5 条历史，阈值 3 → 压掉 3 条、保留 2 条
    let history: Vec<Message> = (0..5)
        .map(|i| Message::user(&format!("历史{i}")))
        .collect();
    // 前几回合的消息已在会话文件里（每回合追加写）
    onelogo::agent::session_store::append(&doc_path, &history).unwrap();
    let script = vec![
        vec![LlmEvent::Done(onelogo::agent::llm::AssistantTurn {
            text: "用户要求画圆并保持简洁。".into(),
            tool_calls: vec![],
        })],
        vec![LlmEvent::Done(onelogo::agent::llm::AssistantTurn {
            text: "完成".into(),
            tool_calls: vec![],
        })],
    ];
    let (tx, mut rx) = futures::channel::mpsc::unbounded();
    let cancel = AtomicBool::new(false);
    let doc = Document::new(Default::default());
    let handle = std::thread::spawn(move || {
        session::run_turn(
            &LlmConfig::default(),
            TurnInput {
                user_message: "继续".into(),
                history,
                doc_path: Some(doc_path),
                compact_after: Some(3),
                ..Default::default()
            },
            doc,
            &tx,
            &scripted(script),
            &cancel,
        )
    });
    handle.join().unwrap();
    let mut events = Vec::new();
    while let Ok(Some(ev)) = rx.try_next() {
        events.push(ev);
    }
    // 压缩事件：展示不变，插分隔线
    assert!(events.iter().any(|e| matches!(e, AgentEvent::Compacted(3))));
    let done = events.iter().rev().find_map(|e| match e {
        AgentEvent::Done { messages, summary, .. } => Some((messages.clone(), summary.clone())),
        _ => None,
    }).expect("done");
    let (messages, summary) = done;
    assert_eq!(summary.as_deref(), Some("用户要求画圆并保持简洁。"));
    // system + 保留的 2 条 + user + assistant = 5
    assert_eq!(messages.len(), 5);
    assert_eq!(messages[1].content, "历史3");
    assert_eq!(messages[2].content, "历史4");
    assert_eq!(messages[4].content, "完成");

    // 会话文件：compat 行 keep=2，不重写保留消息；上下文 = 保留 2 条 + 本回合 2 条
    let session = onelogo::agent::session_store::load(&doc_path_for_check);
    assert_eq!(session.summary.as_deref(), Some("用户要求画圆并保持简洁。"));
    let roles: Vec<&str> = session.messages.iter().map(|m| m.role.as_str()).collect();
    assert_eq!(roles, vec!["user", "user", "user", "assistant"]);
    assert_eq!(session.messages[2].content, "继续");
    // 展示：完整 5 条历史 + 本回合 2 条，分隔线在第 3 条前
    assert_eq!(session.display.len(), 7);
    assert_eq!(session.dividers, vec![3]);
    let items = onelogo::ui::chat::items_from_display(&session.display, &session.dividers);
    assert!(matches!(items[3], onelogo::ui::chat::ChatItem::Compacted));
    assert_eq!(items.len(), 8);
    // session_store 用的是全局 sessions 目录，测试结束要清掉写进去的会话文件
    onelogo::agent::session_store::remove(&doc_path_for_check);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn compaction_failure_falls_back_to_truncation() {
    // 摘要请求失败 → 截断并提示，回合照常进行
    use std::sync::atomic::AtomicUsize;
    let history: Vec<Message> = (0..5).map(|i| Message::user(&format!("历史{i}"))).collect();
    let n = std::sync::Arc::new(AtomicUsize::new(0));
    let request = move |_cfg: &LlmConfig, _m: &[Message], _t: &Value, sink: &mut dyn FnMut(LlmEvent)| {
        let i = n.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if i == 0 {
            Err("网络错误".to_string())
        } else {
            sink(LlmEvent::Done(onelogo::agent::llm::AssistantTurn {
                text: "完成".into(),
                tool_calls: vec![],
            }));
            Ok(())
        }
    };
    let (tx, mut rx) = futures::channel::mpsc::unbounded();
    let cancel = AtomicBool::new(false);
    let doc = Document::new(Default::default());
    let handle = std::thread::spawn(move || {
        session::run_turn(
            &LlmConfig::default(),
            TurnInput {
                user_message: "继续".into(),
                history,
                compact_after: Some(3),
                ..Default::default()
            },
            doc,
            &tx,
            &request,
            &cancel,
        )
    });
    handle.join().unwrap();
    let mut events = Vec::new();
    while let Ok(Some(ev)) = rx.try_next() {
        events.push(ev);
    }
    // 用户视角：正在压缩 → 分隔线（不再有冗长文案，摘要失败同样只给分隔线）
    assert!(events.iter().any(|e| matches!(e, AgentEvent::Compacting)));
    assert!(events.iter().any(|e| matches!(e, AgentEvent::Compacted(_))));
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, AgentEvent::Notice(n) if n.contains("截断")))
    );
    let done = events
        .iter()
        .rev()
        .find_map(|e| match e {
            AgentEvent::Done { summary, .. } => Some(summary.clone()),
            _ => None,
        })
        .expect("done");
    assert!(done.is_none(), "摘要失败时 summary 保持 None");
}

#[test]
fn turn_persists_session_at_done() {
    use std::path::PathBuf;
    let dir = std::env::temp_dir().join("onelogo-persist-test");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let doc_path: PathBuf = dir.join("p.jsonl-logo.onelogo.json");
    onelogo::agent::session_store::remove(&doc_path);
    let script = vec![
        vec![LlmEvent::Done(onelogo::agent::llm::AssistantTurn {
            text: "完成".into(),
            tool_calls: vec![],
        })],
    ];
    let (tx, mut rx) = futures::channel::mpsc::unbounded();
    let cancel = AtomicBool::new(false);
    let doc = Document::new(Default::default());
    let handle = std::thread::spawn(move || {
        session::run_turn(
            &LlmConfig::default(),
            TurnInput {
                user_message: "画一个圆".into(),
                doc_path: Some(doc_path),
                ..Default::default()
            },
            doc,
            &tx,
            &scripted(script),
            &cancel,
        )
    });
    handle.join().unwrap();
    let mut events = Vec::new();
    while let Ok(Some(ev)) = rx.try_next() {
        events.push(ev);
    }
    let done = events.iter().any(|e| matches!(e, AgentEvent::Done { .. }));
    let session = onelogo::agent::session_store::load(&dir.join("p.jsonl-logo.onelogo.json"));
    assert!(done, "turn should complete");
    assert!(
        !session.messages.is_empty(),
        "session should be persisted, got: {:?}",
        session.messages.len()
    );
    onelogo::agent::session_store::remove(&dir.join("p.jsonl-logo.onelogo.json"));
}

#[test]
fn an_interrupted_turn_still_keeps_what_the_user_asked() {
    // 回归：回合意外中断时，用户这句话既不在对话历史里，也不在会话文件里；
    // 用户接着说"继续"，模型已经不知道要设计的是什么，只能对着画板上的图形另编一个概念
    use std::path::PathBuf;
    let dir = std::env::temp_dir().join("onelogo-interrupted-test");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let doc_path: PathBuf = dir.join("i.onelogo.json");
    onelogo::agent::session_store::remove(&doc_path);
    let path = doc_path.clone();
    let (tx, _rx) = futures::channel::mpsc::unbounded();
    let cancel = AtomicBool::new(false);
    let handle = std::thread::spawn(move || {
        session::run_turn(
            &LlmConfig::default(),
            TurnInput {
                user_message: "为一家五金店设计一个 logo".into(),
                doc_path: Some(path.clone()),
                ..Default::default()
            },
            Document::new(Default::default()),
            &tx,
            &|_cfg, _msgs, _tools, _sink| panic!("模型接口崩溃"),
            &cancel,
        )
    });
    assert!(handle.join().is_err(), "the turn itself crashed");
    let session = onelogo::agent::session_store::load(&dir.join("i.onelogo.json"));
    assert_eq!(session.messages.len(), 1);
    assert_eq!(session.messages[0].role, "user");
    assert_eq!(session.messages[0].content, "为一家五金店设计一个 logo");
    onelogo::agent::session_store::remove(&doc_path);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_crashing_tool_ends_the_call_instead_of_the_turn() {
    // 回归：一个工具内部的程序缺陷让整个回合中断。现在这一次调用按失败处理、文档恢复原样，
    // 模型收到提示后可以换一种做法继续
    use std::path::PathBuf;
    let dir = std::env::temp_dir().join("onelogo-crash-test");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let doc_path: PathBuf = dir.join("c.onelogo.json");
    onelogo::agent::session_store::remove(&doc_path);
    let path = doc_path.clone();
    let mut doc = Document::new(Default::default());
    tools::execute(&mut doc, &ToolCall::new("t", "add_circle", r#"{"x":512,"y":512,"r":200}"#)).unwrap();
    tools::execute(&mut doc, &ToolCall::new("t", "fill_region", r#"{"x":512,"y":512,"color":"navy"}"#)).unwrap();
    // 人为把"面 → 填充"映射弄坏：裁剪工具在删除时越界
    doc.face_fill[0] = Some(999);
    let script = vec![
        vec![
            LlmEvent::ToolReady(ToolCall::new("a", "trim_fills", r#"{"id":1}"#)),
            LlmEvent::Done(llm::AssistantTurn {
                text: String::new(),
                tool_calls: vec![ToolCall::new("a", "trim_fills", r#"{"id":1}"#)],
            }),
        ],
        vec![LlmEvent::Done(llm::AssistantTurn {
            text: "换一种做法".into(),
            tool_calls: vec![],
        })],
    ];
    let (tx, mut rx) = futures::channel::mpsc::unbounded();
    let cancel = AtomicBool::new(false);
    let handle = std::thread::spawn(move || {
        session::run_turn(
            &LlmConfig::default(),
            TurnInput {
                user_message: "裁一下".into(),
                doc_path: Some(path.clone()),
                ..Default::default()
            },
            doc,
            &tx,
            &scripted(script),
            &cancel,
        )
    });
    assert!(handle.join().is_ok(), "the turn must survive a crashing tool");
    let mut events = Vec::new();
    while let Ok(Some(ev)) = rx.try_next() {
        events.push(ev);
    }
    assert!(
        events.iter().any(|e| matches!(e, AgentEvent::ToolEnd { ok: false, .. })),
        "the crashing call is reported as a failed call: {events:?}"
    );
    let done = events.iter().find_map(|e| match e {
        AgentEvent::Done { messages, .. } => Some(messages.clone()),
        _ => None,
    });
    let done = done.expect("the turn finishes normally");
    assert!(done.iter().any(|m| m.role == "tool" && m.content.contains("程序出错")));
    onelogo::agent::session_store::remove(&doc_path);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_new_design_is_polished_before_it_is_delivered() {
    use onelogo::agent::llm::AssistantTurn;
    use onelogo::agent::session::{NUDGE, POLISH_CHANGES};
    let proposals = r#"{"directions":[
        {"concept":"山的剪影也是杯口的弧","composition":"上下呼应","layers":"山峰 / 水面线 / 山脚的镂空","action":"负空间","weight":"厚重","palette":"墨绿"},
        {"concept":"蒸汽盘成一片叶","composition":"主体居中","layers":"螺旋的蒸汽 / 叶脉 / 中心的圆点","action":"弧线延伸","weight":"轻盈","palette":"黛蓝"},
        {"concept":"杯柄里藏着一弯月牙","composition":"主体偏置","layers":"杯身 / 杯柄里的月牙 / 杯口的断口","action":"共用形","weight":"适中","palette":"酒红"}
    ]}"#;
    let disc = r#"{"kind":"disc","size":460,"color":"navy"}"#;
    let done = || vec![LlmEvent::Done(AssistantTurn { text: "完成".into(), tool_calls: vec![] })];
    let check = |id: &str| tool_round(vec![ToolCall::new(id, "check_design", r#"{}"#)]);
    let call = |id: &str, name: &str, args: &str| tool_round(vec![ToolCall::new(id, name, args)]);

    // 跑一个回合并收集（工具结束摘要, 流程提示条数, 最终消息）
    let run = |script: Vec<Vec<LlmEvent>>, fresh: bool| {
        let (tx, mut rx) = futures::channel::mpsc::unbounded();
        let handle = std::thread::spawn(move || {
            session::run_turn(
                &LlmConfig::default(),
                TurnInput { user_message: "为一家独立咖啡馆设计 logo".into(), fresh_design: fresh, ..Default::default() },
                Document::new(Default::default()),
                &tx,
                &scripted(script),
                &AtomicBool::new(false),
            )
        });
        handle.join().unwrap();
        let mut events = Vec::new();
        while let Ok(Some(ev)) = rx.try_next() {
            events.push(ev);
        }
        let summaries: Vec<String> = events
            .iter()
            .filter_map(|e| match e {
                AgentEvent::ToolEnd { summary, .. } => Some(summary.clone()),
                _ => None,
            })
            .collect();
        let notices = events
            .iter()
            .filter(|e| matches!(e, AgentEvent::Notice(note) if note.contains("打磨")))
            .count();
        let messages = match events.into_iter().rev().find(|e| matches!(e, AgentEvent::Done { .. })) {
            Some(AgentEvent::Done { messages, .. }) => messages,
            _ => panic!("no done"),
        };
        (summaries, notices, messages)
    };
    let checks = |messages: &[Message]| -> Vec<Value> {
        messages
            .iter()
            .filter(|m| m.role == "tool")
            .filter_map(|m| serde_json::from_str::<Value>(&m.content).ok())
            .filter(|v| v.get("polish").is_some())
            .collect()
    };

    // 初稿通过检查之后：只改颜色不算打磨，造型修改累计够了才能交付
    let (summaries, notices, messages) = run(
        vec![
            call("d1", "propose_design_directions", proposals),
            call("c1", "add_motif", disc),
            call("c2", "fit_design", "{}"),
            check("c3"),
            call("c4", "set_fill_color", r#"{"x":512,"y":512,"color":"maroon"}"#),
            check("c5"),
            call("c6", "add_motif", r#"{"kind":"ring","size":560,"thickness":40,"color":null}"#),
            check("c7"),
            call("c8", "add_motif", r#"{"kind":"drop","size":80,"x":512,"y":512,"color":null}"#),
            check("c9"),
            done(),
        ],
        true,
    );
    let polish = checks(&messages);
    assert_eq!(polish.len(), 4, "每次通过的检查都带有打磨进度");
    for (i, expected) in [0, 0, 1, POLISH_CHANGES].into_iter().enumerate() {
        assert_eq!(polish[i]["polish"]["changes"], expected, "第 {} 次检查", i + 1);
        assert_eq!(polish[i]["polish"]["required"], expected < POLISH_CHANGES);
        assert!(polish[i]["polish"]["note"].as_str().is_some_and(|n| !n.is_empty()));
    }
    assert!(polish[0]["structure"]["blobs"].as_u64().is_some(), "检查结果里带有画面结构");
    assert_eq!(summaries.len(), 10);
    // 四次检查依次是：初稿通过、改了颜色不算、改了一处、打磨完成
    for (at, want) in [(3, "初稿通过检查，还需要打磨"), (5, "初稿通过检查，还需要打磨"), (7, "打磨中：已修改 1/2 处"), (9, "打磨完成，可以交付")] {
        assert_eq!(summaries[at], want);
    }
    assert_eq!(notices, 0, "走完流程的回合没有提醒");

    // 没做检查就想结束：提醒一次并继续，再结束才真正结束
    let (summaries, notices, messages) =
        run(vec![call("d1", "propose_design_directions", proposals), call("c1", "add_motif", disc), done(), done()], true);
    assert_eq!(notices, 1);
    assert_eq!(summaries.len(), 2, "提醒之后没有再调用工具");
    let nudges: Vec<&Message> = messages.iter().filter(|m| m.content.starts_with(NUDGE)).collect();
    assert_eq!(nudges.len(), 1, "同一种提醒只发一次");
    assert!(nudges[0].content.contains("check_design"));

    // 打磨没做完就想结束：提醒它继续；提醒过一次之后就随它结束
    let (summaries, notices, messages) = run(
        vec![
            call("d1", "propose_design_directions", proposals),
            call("c1", "add_motif", disc),
            call("c2", "fit_design", "{}"),
            check("c3"),
            done(),
            call("c6", "add_motif", r#"{"kind":"ring","size":560,"thickness":40,"color":null}"#),
            done(),
            done(),
        ],
        true,
    );
    assert_eq!(notices, 1);
    assert_eq!(summaries.len(), 5);
    let nudges: Vec<&Message> = messages.iter().filter(|m| m.content.starts_with(NUDGE)).collect();
    assert_eq!(nudges.len(), 1);
    assert!(nudges[0].content.contains("造型修改"));
    let items = onelogo::ui::chat::items_from_messages(&messages[1..]);
    assert!(!items.iter().any(|i| matches!(i, onelogo::ui::chat::ChatItem::User(t) if t.starts_with(NUDGE))));

    // 不是新的设计（例如修改现有方案）：不要求打磨
    let (_, notices, messages) =
        run(vec![call("c1", "add_motif", disc), call("c2", "fit_design", "{}"), check("c3"), done()], false);
    assert_eq!(notices, 0);
    assert!(checks(&messages).is_empty(), "检查结果里没有打磨进度");

    // 画板上已有作品，模型选定方向后先向用户提问、还没动笔就结束：不提醒它继续
    let mut doc = Document::new(Default::default());
    tools::execute(&mut doc, &ToolCall::new("c", "add_motif", disc)).unwrap();
    let (tx, mut rx) = futures::channel::mpsc::unbounded();
    let handle = std::thread::spawn(move || {
        session::run_turn(
            &LlmConfig::default(),
            TurnInput { user_message: "换一个方向".into(), fresh_design: true, ..Default::default() },
            doc,
            &tx,
            &scripted(vec![call("d1", "propose_design_directions", proposals), done()]),
            &AtomicBool::new(false),
        )
    });
    handle.join().unwrap();
    let mut events = Vec::new();
    while let Ok(Some(ev)) = rx.try_next() {
        events.push(ev);
    }
    assert!(!events.iter().any(|e| matches!(e, AgentEvent::Notice(_))), "还没动笔就结束，不提醒");
    let Some(AgentEvent::Done { messages, .. }) = events.pop() else {
        panic!("no done");
    };
    assert!(messages.iter().all(|m| !m.content.starts_with(NUDGE)));
}

#[test]
fn settings_form_validation_names_each_invalid_field() {
    // 这一组用例不涉及附加请求参数（第五项），统一传空串
    let check = |url: &str, model: &str, rounds: &str, temperature: &str| {
        LlmConfig::validate(url, model, rounds, temperature, "")
    };
    let none = check("", "", "", "");
    assert!(none.base_url.is_some());
    assert!(none.model.is_some());
    assert!(none.max_tool_rounds.is_some());
    assert!(none.temperature.is_some());
    assert!(none.extra_body.is_none(), "附加请求参数留空不算错");

    // 前后空白、地址末尾的斜杠、大写的协议头都不算错；边界值 0 和 2 有效
    let ok = check(" HTTPS://open.bigmodel.cn/api/paas/v4/ ", " glm-5.3 ", "1", " 2 ");
    assert!(ok.is_empty(), "{ok:?}");
    assert!(check("http://127.0.0.1:18765/v4", "m", "4294967295", "0").is_empty());

    let bad = check("ftp://example.com/v4", "glm", "0", "2.5");
    assert_eq!(bad.base_url.as_deref(), Some("地址需要以 http:// 或 https:// 开头"));
    assert_eq!(bad.model, None);
    assert_eq!(bad.max_tool_rounds.as_deref(), Some("请输入大于 0 的整数"));
    assert_eq!(bad.temperature.as_deref(), Some("请输入 0 到 2 之间的数字"));

    assert_eq!(check("", "glm", "1", "0").base_url.as_deref(), Some("请填写模型地址"));
    assert_eq!(
        check("https:///v4", "glm", "1", "0").base_url.as_deref(),
        Some("地址不完整，缺少主机名")
    );
    assert_eq!(check("http://h/v4", "  ", "1", "0").model.as_deref(), Some("请填写模型名称"));
    for rounds in ["abc", "1.5", "-1", "4294967296"] {
        assert!(check("http://h/v4", "m", rounds, "0").max_tool_rounds.is_some(), "{rounds}");
    }
    for temperature in ["abc", "-0.1", "2.01", "inf", "nan"] {
        assert!(check("http://h/v4", "m", "1", temperature).temperature.is_some(), "{temperature}");
    }

    // 附加请求参数：必须是 JSON 对象；留空或只有空白表示不附加
    let extra = |text: &str| LlmConfig::validate("http://h/v4", "m", "1", "0", text).extra_body;
    assert_eq!(extra("   "), None);
    assert_eq!(extra(r#" {"reasoning_effort":"none"} "#), None);
    assert_eq!(extra(r#"{"thinking":{"type":"disabled"}}"#), None);
    for invalid in [r#"{"a":""#, "[1,2]", "\"text\"", "reasoning_effort=none"] {
        assert!(extra(invalid).is_some(), "{invalid}");
    }
}

/// 空回复的一个回合：既没有文字，也没有工具调用。
fn empty_round() -> Vec<LlmEvent> {
    vec![LlmEvent::Done(AssistantTurn {
        text: String::new(),
        tool_calls: vec![],
    })]
}

fn text_round(text: &str) -> Vec<LlmEvent> {
    vec![
        LlmEvent::Delta(text.into()),
        LlmEvent::Done(AssistantTurn {
            text: text.into(),
            tool_calls: vec![],
        }),
    ]
}

/// 在独立线程上跑一个回合，收集全部事件。
fn run_events(
    script: Vec<Vec<LlmEvent>>,
    input: TurnInput,
    cancel: Arc<AtomicBool>,
) -> Vec<AgentEvent> {
    let (tx, mut rx) = futures::channel::mpsc::unbounded();
    let doc = Document::new(Default::default());
    let handle = std::thread::spawn(move || {
        session::run_turn(&LlmConfig::default(), input, doc, &tx, &scripted(script), &cancel);
    });
    handle.join().unwrap();
    let mut events = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        events.push(ev);
    }
    events
}

#[test]
fn empty_reply_is_nudged_once_then_reported() {
    // 第一次空回复：提醒模型继续，回合接着走完；空的那条不进对话历史
    let events = run_events(
        vec![empty_round(), text_round("接着做")],
        TurnInput { user_message: "画一个圆".into(), ..Default::default() },
        Arc::new(AtomicBool::new(false)),
    );
    assert_eq!(
        events.iter().find_map(|e| match e {
            AgentEvent::Notice(note) => Some(note.as_str()),
            _ => None,
        }),
        Some("模型返回了空回复，请它继续")
    );
    let Some(AgentEvent::Done { messages, cancelled, .. }) = events.last() else {
        panic!("回合应正常结束：{events:?}");
    };
    assert!(!cancelled);
    // system, user, user(提醒), assistant
    assert_eq!(messages.len(), 4);
    assert_eq!(messages[2].role, "user");
    assert!(messages[2].content.starts_with(NUDGE));
    assert_eq!(messages[3].content, "接着做");

    // 提醒之后仍然为空：明确报错，不再无声结束，也不再继续请求
    let (tx, mut rx) = futures::channel::mpsc::unbounded();
    let requests = Arc::new(AtomicUsize::new(0));
    let seen = requests.clone();
    let counting = move |cfg: &LlmConfig, m: &[Message], t: &Value, sink: &mut dyn FnMut(LlmEvent)| {
        seen.fetch_add(1, Ordering::SeqCst);
        scripted(vec![empty_round(), empty_round()])(cfg, m, t, sink)
    };
    let doc = Document::new(Default::default());
    let handle = std::thread::spawn(move || {
        session::run_turn(
            &LlmConfig::default(),
            TurnInput { user_message: "画一个圆".into(), ..Default::default() },
            doc,
            &tx,
            &counting,
            &AtomicBool::new(false),
        );
    });
    handle.join().unwrap();
    let mut events = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        events.push(ev);
    }
    assert_eq!(requests.load(Ordering::SeqCst), 2, "提醒一次之后不再请求");
    let Some(AgentEvent::Error(err)) = events.last() else {
        panic!("第二次空回复应报错：{events:?}");
    };
    assert!(err.contains("连续返回空回复"), "{err}");
    assert!(err.contains("llm.log"), "错误里给出请求日志的位置：{err}");
}

#[test]
fn stopping_mid_stream_ends_the_turn_and_completes_tool_results() {
    // 流中执行了 c1 之后被停止：c2、c3 没有执行。历史里每次调用都要有对应的结果
    //（严格的接口会拒绝没有结果的工具调用），回合按「已停止」收尾而不是出错
    let c1 = ToolCall::new("c1", "add_circle", r#"{"x":512,"y":512,"r":300}"#);
    let c2 = ToolCall::new("c2", "add_rect", r#"{"x":100,"y":100,"w":80,"h":80}"#);
    let c3 = ToolCall::new("c3", "add_line", r#"{"x1":0,"y1":0,"x2":1024,"y2":1024}"#);
    let cancel = Arc::new(AtomicBool::new(false));
    let flag = cancel.clone();
    let (a, b, c) = (c1.clone(), c2.clone(), c3.clone());
    let request = move |_: &LlmConfig, _: &[Message], _: &Value, sink: &mut dyn FnMut(LlmEvent)| {
        sink(LlmEvent::ToolReady(a.clone()));
        flag.store(true, Ordering::SeqCst);
        sink(LlmEvent::Done(AssistantTurn {
            text: "画三个图形".into(),
            tool_calls: vec![a.clone(), b.clone(), c.clone()],
        }));
        Ok(())
    };
    let (tx, mut rx) = futures::channel::mpsc::unbounded();
    let doc = Document::new(Default::default());
    let cancel_for_turn = cancel.clone();
    let handle = std::thread::spawn(move || {
        session::run_turn(
            &LlmConfig::default(),
            TurnInput { user_message: "画三个图形".into(), ..Default::default() },
            doc,
            &tx,
            &request,
            &cancel_for_turn,
        );
    });
    handle.join().unwrap();
    let mut events = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        events.push(ev);
    }
    assert!(!events.iter().any(|e| matches!(e, AgentEvent::Error(_))), "{events:?}");
    assert_eq!(
        events.iter().filter(|e| matches!(e, AgentEvent::ToolStart { .. })).count(),
        1,
        "只有停止之前的 c1 被执行"
    );
    let Some(AgentEvent::Done { messages, cancelled: true, .. }) = events.last() else {
        panic!("应按已停止收尾：{events:?}");
    };
    // system, user, assistant(3 calls), tool c1, tool c2, tool c3
    assert_eq!(messages.len(), 6);
    let results: Vec<Value> = messages[3..]
        .iter()
        .map(|m| serde_json::from_str(&m.content).unwrap())
        .collect();
    assert!(results[0].get("error").is_none(), "c1 执行成功：{}", results[0]);
    for (name, result) in [("c2", &results[1]), ("c3", &results[2])] {
        assert_eq!(result["stopped"], true, "{name} 没有执行，应补上已停止的结果");
        assert!(messages.iter().any(|m| m.tool_call_id.as_deref() == Some(name)));
    }
    assert_eq!(
        session::summarize(&results[1]),
        "已停止，没有执行",
        "面板里显示成「已停止」，而不是错误"
    );
}

#[test]
fn request_cancelled_by_stop_is_not_an_error() {
    // 请求层被停止后返回 Err：回合按「已停止」收尾，不在面板里报错
    let (tx, mut rx) = futures::channel::mpsc::unbounded();
    let doc = Document::new(Default::default());
    let cancel = Arc::new(AtomicBool::new(false));
    let flag = cancel.clone();
    let handle = std::thread::spawn(move || {
        session::run_turn(
            &LlmConfig::default(),
            TurnInput { user_message: "画一个圆".into(), ..Default::default() },
            doc,
            &tx,
            &move |_: &LlmConfig, _: &[Message], _: &Value, _: &mut dyn FnMut(LlmEvent)| {
                flag.store(true, Ordering::SeqCst);
                Err(llm::CANCELLED.to_string())
            },
            &cancel,
        );
    });
    handle.join().unwrap();
    let mut events = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        events.push(ev);
    }
    assert!(matches!(events.last(), Some(AgentEvent::Done { cancelled: true, .. })), "{events:?}");
    assert!(!events.iter().any(|e| matches!(e, AgentEvent::Error(_))));
}

#[test]
fn reasoning_streams_report_thinking_progress() {
    // 推理增量不进对话历史，只变成思考进度；密集的增量按时间节流（第一段立即报告）
    let (tx, mut rx) = futures::channel::mpsc::unbounded();
    let doc = Document::new(Default::default());
    let handle = std::thread::spawn(move || {
        session::run_turn(
            &LlmConfig::default(),
            TurnInput { user_message: "画一个圆".into(), ..Default::default() },
            doc,
            &tx,
            &scripted(vec![vec![
                LlmEvent::Reasoning("先想".into()),
                LlmEvent::Reasoning("一想构图".into()),
                LlmEvent::Reasoning("。".into()),
                LlmEvent::Delta("好了".into()),
                LlmEvent::Done(AssistantTurn { text: "好了".into(), tool_calls: vec![] }),
            ]]),
            &AtomicBool::new(false),
        );
    });
    handle.join().unwrap();
    let mut events = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        events.push(ev);
    }
    let progress: Vec<usize> = events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::Thinking(chars) => Some(*chars),
            _ => None,
        })
        .collect();
    assert_eq!(progress.len(), 1, "同一时刻的增量只报一次：{progress:?}");
    assert_eq!(progress[0], 2, "报告的是到那一刻的累计字数");
    assert!(progress.windows(2).all(|w| w[0] <= w[1]));
    let Some(AgentEvent::Done { messages, .. }) = events.last() else {
        panic!("no done");
    };
    assert_eq!(messages.last().unwrap().content, "好了");
    // 系统提示词是应用写的，这里只看对话消息
    assert!(
        messages.iter().skip(1).all(|m| !m.content.contains("先想")),
        "推理不进对话历史"
    );
}

#[test]
fn reasoning_deltas_are_separate_events_with_usage_and_finish() {
    let text = sse(&[
        json!({"choices":[{"delta":{"reasoning_content":"先想"},"finish_reason":null}],"usage":null}),
        json!({"choices":[{"delta":{"reasoning":"一想"},"finish_reason":null}]}),
        json!({"choices":[{"delta":{"content":"好了"},"finish_reason":null}]}),
        json!({"choices":[{"delta":{"content":"！"},"finish_reason":"stop"}]}),
        json!({"choices":[],"usage":{"prompt_tokens":10,"completion_tokens":7,"completion_tokens_details":{"reasoning_tokens":5}}}),
    ]);
    let mut state = llm::StreamState::default();
    let mut events = Vec::new();
    for line in text.lines() {
        if let Some(data) = line.strip_prefix("data:") {
            events.extend(state.feed(data).unwrap());
        }
    }
    assert_eq!(
        events,
        vec![
            LlmEvent::Reasoning("先想".into()),
            LlmEvent::Reasoning("一想".into()),
            LlmEvent::Delta("好了".into()),
            LlmEvent::Delta("！".into()),
            LlmEvent::Done(AssistantTurn {
                text: "好了！".into(),
                tool_calls: vec![],
            }),
        ]
    );
    let (finish, usage) = state.outcome();
    assert_eq!(finish, Some("stop"));
    assert_eq!(usage.unwrap()["completion_tokens"], 7);
    // 整条流解析完：推理不混进回复文字
    let events = llm::parse_sse(&text).unwrap();
    let Some(LlmEvent::Done(turn)) = events.last() else {
        panic!("no done");
    };
    assert_eq!(turn.text, "好了！");
}

#[test]
fn extra_params_merge_into_the_request_body() {
    let mut cfg = LlmConfig::default();
    cfg.extra_body = r#" {"reasoning_effort":"none","top_k":5,"model":"别的","stream":false,"messages":[]} "#.into();
    let msgs = vec![Message::system("s"), Message::user("hi")];
    let body = llm::build_request(&cfg, &msgs, &json!([]));
    assert_eq!(body["reasoning_effort"], "none");
    assert_eq!(body["top_k"], 5);
    // 这几项由应用决定，附加参数改不了
    assert_eq!(body["model"], cfg.model);
    assert_eq!(body["stream"], true);
    assert_eq!(body["messages"].as_array().unwrap().len(), 2);

    // 留空，或者填的不是 JSON 对象：什么都不附加
    for ignored in ["", "  ", "[1]", "not json", "\"x\""] {
        cfg.extra_body = ignored.into();
        assert_eq!(llm::build_request(&cfg, &msgs, &json!([])), llm::build_request(&LlmConfig::default(), &msgs, &json!([])));
        assert!(cfg.extra_params().is_none());
    }
    cfg.extra_body = r#"{"thinking":{"type":"disabled"}}"#.into();
    assert_eq!(
        llm::build_request(&cfg, &msgs, &json!([]))["thinking"],
        json!({"type": "disabled"})
    );
}

/// 临时日志文件（每个测试一个独立的名字，互不干扰）。
fn temp_log(name: &str) -> PathBuf {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    std::env::temp_dir().join(format!("onelogo-llm-log-{name}-{unique}.jsonl"))
}

/// 读出日志文件里的全部记录并删掉文件。
fn read_log(path: &PathBuf) -> Vec<Value> {
    let text = std::fs::read_to_string(path).unwrap();
    let _ = std::fs::remove_file(path);
    text.lines()
        .map(|line| serde_json::from_str(line).expect("每行是一条合法的 JSON"))
        .collect()
}

#[test]
fn request_log_records_timing_counts_and_usage() {
    let body = sse(&[
        json!({"choices":[{"delta":{"reasoning_content":"想想"},"finish_reason":null}]}),
        json!({"choices":[{"delta":{"content":"好"},"finish_reason":"stop"}],"usage":null}),
        json!({"choices":[],"usage":{"prompt_tokens":11,"completion_tokens":9,"completion_tokens_details":{"reasoning_tokens":4}}}),
    ]);
    let (url, handle) = serve(vec![(200, "", body)]);
    let mut cfg = LlmConfig::default();
    cfg.base_url = url.clone();    let path = temp_log("ok");
    let mut events = Vec::new();
    llm::request_blocking_with_hook(
        &cfg,
        &[Message::user("秘密的对话内容")],
        &json!([]),
        &mut |ev| events.push(ev),
        &llm::RequestOptions {
            log: Some(&path),
            ..Default::default()
        },
    )
    .unwrap();
    handle.join().unwrap();
    assert!(matches!(events.last(), Some(LlmEvent::Done(_))));
    let records = read_log(&path);
    assert_eq!(records.len(), 1, "每次请求一行");
    let record = &records[0];
    assert_eq!(record["status"], 200);
    assert_eq!(record["model"], cfg.model);
    assert_eq!(record["host"], url.trim_start_matches("http://"));
    assert_eq!(record["messages"], 1);
    assert_eq!(record["reasoning_chars"], 2);
    assert_eq!(record["text_chars"], 1);
    assert_eq!(record["tool_calls"], 0);
    assert_eq!(record["finish"], "stop");
    assert_eq!(record["prompt_tokens"], 11);
    assert_eq!(record["completion_tokens"], 9);
    assert_eq!(record["reasoning_tokens"], 4);
    assert_eq!(record["aborted"], false);
    assert!(record["error"].is_null());
    // 各阶段时刻：响应头不晚于第一段推理，推理不晚于第一段正文，都不超过总耗时
    let at = |key: &str| record[key].as_f64().expect(key);
    assert!(at("headers_s") <= at("reasoning_s"));
    assert!(at("reasoning_s") <= at("text_s"));
    assert!(at("text_s") <= at("total_s"));
    // 日志只记观测数据，不记对话内容
    assert!(
        !serde_json::to_string(&records).unwrap().contains("秘密的对话内容"),
        "{records:?}"
    );
}

#[test]
fn request_log_records_failures_without_the_key() {
    // 接口报错时在响应里回显了请求带的 key：返回的错误和日志里都要去掉
    let (url, handle) = serve(vec![(500, "", "bad key sk-test-secret-123".into())]);
    let mut cfg = LlmConfig::default();
    cfg.base_url = url;
    cfg.api_key = "sk-test-secret-123".into();
    let path = temp_log("err");
    let err = llm::request_blocking_with_hook(
        &cfg,
        &[Message::user("x")],
        &json!([]),
        &mut |_ev| {},
        &llm::RequestOptions {
            log: Some(&path),
            ..Default::default()
        },
    )
    .unwrap_err();
    handle.join().unwrap();
    assert!(err.contains("500"), "{err}");
    assert!(!err.contains("sk-test-secret-123"), "{err}");
    let records = read_log(&path);
    assert_eq!(records.len(), 1);
    assert_eq!(records[0]["status"], 500);
    assert!(records[0]["error"].as_str().unwrap().contains("<key>"));
    assert!(!serde_json::to_string(&records).unwrap().contains("sk-test-secret-123"));
}

#[test]
fn stop_flag_disconnects_the_request() {
    // 停止标志已置位：读到第一行数据就断开，返回「已停止」，不交给界面任何事件
    let body = sse(&[json!({"choices":[{"delta":{"content":"好"},"finish_reason":"stop"}]})]);
    let (url, handle) = serve(vec![(200, "", body)]);
    let mut cfg = LlmConfig::default();
    cfg.base_url = url;
    let path = temp_log("abort");
    let stop = AtomicBool::new(true);
    let mut events = Vec::new();
    let err = llm::request_blocking_with_hook(
        &cfg,
        &[Message::user("x")],
        &json!([]),
        &mut |ev| events.push(ev),
        &llm::RequestOptions {
            cancel: Some(&stop),
            log: Some(&path),
            ..Default::default()
        },
    )
    .unwrap_err();
    handle.join().unwrap();
    assert_eq!(err, llm::CANCELLED);
    assert!(events.is_empty(), "{events:?}");
    let records = read_log(&path);
    assert_eq!(records[0]["aborted"], true);
    assert_eq!(records[0]["status"], 200);
}
