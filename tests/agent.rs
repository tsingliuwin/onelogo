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
    assert_eq!(done[4].content, "完成");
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
