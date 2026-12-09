use onelogo::agent::config::LlmConfig;
use onelogo::agent::llm::{self, LlmEvent, Message, ToolCall};
use onelogo::agent::session::{self, AgentEvent, TurnInput};
use onelogo::agent::tools;
use onelogo::model::{Document, ShapeKind};
use serde_json::{json, Value};
use std::sync::atomic::AtomicBool;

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
    assert!(prompt.contains("想出至少 5 个互不相同的构思") && prompt.contains("排除套路"));
    assert!(!prompt.contains("#1B2A4A"), "示例颜色会把所有配色引向同一种蓝");
    // 压缩摘要与设计方向并入系统提示词
    let with = onelogo::agent::prompt::system_prompt_with(Some("先前摘要"), None, false);
    assert!(with.starts_with(prompt));
    assert!(with.ends_with("先前摘要"));
    assert_eq!(onelogo::agent::prompt::system_prompt_with(None, None, false), prompt);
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
    // 明确要碎面时仍然可以列出
    let all = tools::execute(&mut doc, &ToolCall::new("c", "list_regions", r#"{"min_area":0}"#)).unwrap();
    assert!(all["total"].as_u64().unwrap() > regions.len() as u64);
}

#[test]
fn design_direction_reaches_the_model_and_the_chat() {
    use onelogo::agent::direction::{CreativeDirection, MARK};
    let direction = CreativeDirection::from_seed(3);
    let (composition, palette) = (direction.composition, direction.palette);
    // 画板是空的：直接按方向设计
    let seen = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
    let seen2 = seen.clone();
    let request = move |_cfg: &LlmConfig, msgs: &[Message], _t: &Value, sink: &mut dyn FnMut(LlmEvent)| {
        *seen2.lock().unwrap() = msgs[0].content.clone();
        sink(LlmEvent::Done(onelogo::agent::llm::AssistantTurn { text: "完成".into(), tool_calls: vec![] }));
        Ok(())
    };
    let (tx, mut rx) = futures::channel::mpsc::unbounded();
    let cancel = AtomicBool::new(false);
    let handle = std::thread::spawn(move || {
        session::run_turn(
            &LlmConfig::default(),
            TurnInput { user_message: "设计一个咖啡品牌的 logo".into(), direction: Some(direction), ..Default::default() },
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
    let system = seen.lock().unwrap().clone();
    assert!(system.contains("本次设计方向"));
    assert!(system.contains(&format!("构图：{composition}。")));
    assert!(system.contains(palette));
    assert!(!system.contains("这是一次重新设计"), "空画板上不是重新设计");
    // 面板里显示为一张卡片
    assert!(matches!(events.first(), Some(AgentEvent::Direction(t)) if t.starts_with("本次设计方向：")));
    let messages = match events.into_iter().find(|e| matches!(e, AgentEvent::Done { .. })) {
        Some(AgentEvent::Done { messages, .. }) => messages,
        _ => panic!("no done"),
    };
    // system + 用户需求 + 方向（写进对话，之后各轮可见）+ 助手
    assert_eq!(messages.len(), 4);
    assert!(messages[2].content.starts_with(MARK));
    let items = onelogo::ui::chat::items_from_messages(&messages[1..]);
    assert!(matches!(&items[1], onelogo::ui::chat::ChatItem::Direction(t) if t.starts_with("本次设计方向：")));

    // 画板上已有内容：带着方向的这一回合是重新设计，先清空
    let seen = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
    let seen2 = seen.clone();
    let request = move |_cfg: &LlmConfig, msgs: &[Message], _t: &Value, sink: &mut dyn FnMut(LlmEvent)| {
        *seen2.lock().unwrap() = msgs[0].content.clone();
        sink(LlmEvent::Done(onelogo::agent::llm::AssistantTurn { text: "完成".into(), tool_calls: vec![] }));
        Ok(())
    };
    let mut doc = Document::new(Default::default());
    tools::execute(&mut doc, &ToolCall::new("c", "add_motif", r#"{"kind":"disc","size":300,"color":"navy"}"#)).unwrap();
    let (tx, _rx) = futures::channel::mpsc::unbounded();
    session::run_turn(
        &LlmConfig::default(),
        TurnInput { user_message: "换一个方向".into(), direction: Some(CreativeDirection::from_seed(9)), ..Default::default() },
        doc,
        &tx,
        &request,
        &AtomicBool::new(false),
    );
    assert!(seen.lock().unwrap().contains("这是一次重新设计") && seen.lock().unwrap().contains("先调用 clear"));

    // 没有方向的一回合：提示词保持原样
    let seen = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
    let seen2 = seen.clone();
    let request = move |_cfg: &LlmConfig, msgs: &[Message], _t: &Value, sink: &mut dyn FnMut(LlmEvent)| {
        *seen2.lock().unwrap() = msgs[0].content.clone();
        sink(LlmEvent::Done(onelogo::agent::llm::AssistantTurn { text: "完成".into(), tool_calls: vec![] }));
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
        &hook,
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
        &hook,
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
