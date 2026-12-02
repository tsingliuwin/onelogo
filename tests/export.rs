use onelogo::export::{document_png, document_svg, project, svg};
use onelogo::model::samples;

fn tmp(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("onelogo-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(name)
}

#[test]
fn svg_uses_exact_arcs_and_groups_by_color() {
    let doc = samples::mandala();
    let text = document_svg(&doc);
    assert!(text.starts_with("<svg xmlns=\"http://www.w3.org/2000/svg\""));
    assert!(text.contains("viewBox=\"0 0 1024 1024\""));
    assert!(text.contains("fill-rule=\"nonzero\""));
    // 圆弧必须是精确的 A 命令，而不是贝塞尔近似
    assert!(text.contains(" A450 450 0 "), "expected arc commands: {}", &text[..text.len().min(400)]);
    assert!(!text.contains(" C"), "no cubic Béziers in SVG");
    // 按颜色分组：三种填色 → 三条 path
    assert_eq!(text.matches("<path fill=").count(), 3, "{text}");
    assert!(text.contains("fill=\"#1F6FEB\"") && text.contains("fill=\"#F2BD1B\"") && text.contains("fill=\"#1E2A3A\""));
    assert!(text.contains("<rect"), "background rect");
    assert!(!text.contains("id=\"guides\""), "no guides by default");

    // 可选辅助线图层
    let with_guides = svg::svg(
        &doc.arrangement,
        |i| doc.fill_color_of_face(i),
        &svg::SvgOptions {
            background: doc.artboard.background,
            guides: Some(doc.guide_paths()),
            guide_color: onelogo::color::Rgb::new(0x9A_A0_A6),
        },
    );
    assert!(with_guides.contains("<g id=\"guides\""));
    assert!(with_guides.contains("stroke-dasharray"));
}

#[test]
fn png_renders_at_requested_width() {
    let doc = samples::mandala();
    let bytes = document_png(&doc, 320).unwrap();
    assert!(bytes.starts_with(&[0x89, b'P', b'N', b'G']));
    // IHDR 宽度
    let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    assert_eq!((w, h), (320, 320));
}

#[test]
fn project_file_roundtrip_and_cli_export() {
    let doc = samples::mandala();
    let path = tmp("sample.onelogo.json");
    project::save(&doc, &path).unwrap();
    let back = project::load(&path).unwrap();
    assert_eq!(back.shapes, doc.shapes);
    assert_eq!(back.filled_face_count(), doc.filled_face_count());
    assert!(project::load(&tmp("missing.onelogo.json")).is_err());
    // 无历史的文件读出来是空会话
    let (_, chat) = project::load_with_chat(&path).unwrap();
    assert!(chat.is_empty());

    // 命令行导出
    let exe = env!("CARGO_BIN_EXE_onelogo");
    let svg_out = tmp("sample.svg");
    let png_out = tmp("sample.png");
    let ok = std::process::Command::new(exe)
        .args(["--svg", path.to_str().unwrap(), svg_out.to_str().unwrap()])
        .status()
        .unwrap();
    assert!(ok.success());
    let svg = std::fs::read_to_string(&svg_out).unwrap();
    assert!(svg.contains(" A") && svg.contains("fill-rule=\"nonzero\""));

    let ok = std::process::Command::new(exe)
        .args(["--png", path.to_str().unwrap(), png_out.to_str().unwrap(), "256"])
        .status()
        .unwrap();
    assert!(ok.success());
    let png = std::fs::read(&png_out).unwrap();
    assert_eq!(u32::from_be_bytes([png[16], png[17], png[18], png[19]]), 256);

    let bad = std::process::Command::new(exe).args(["--nope"]).status().unwrap();
    assert!(!bad.success());
}

#[test]
fn legacy_chat_key_migrates_and_items_rebuild() {
    use onelogo::agent::llm::{Message, ToolCall};
    use onelogo::ui::chat::{items_from_messages, items_from_messages_with_summary, ChatItem};

    let doc = samples::mandala();
    let path = tmp("with-chat.onelogo.json");
    let mut messages = vec![Message::user("画一个咖啡杯 logo")];
    let turn = onelogo::agent::llm::AssistantTurn {
        text: "先加两个重叠圆".into(),
        tool_calls: vec![ToolCall::new("c1", "add_circle", r#"{"x":512,"y":512,"r":300}"#)],
    };
    messages.push(turn.to_message());
    messages.push(Message::tool("c1", r#"{"ids":[1]}"#.into()));
    messages.push(Message::user("再加一个矩形"));

    // 旧版格式：文档 + 根对象 chat 键（手工构造，save 不再写 chat）
    let mut value = serde_json::to_value(&doc).unwrap();
    value
        .as_object_mut()
        .unwrap()
        .insert("chat".into(), serde_json::to_value(&messages).unwrap());
    std::fs::write(&path, serde_json::to_string_pretty(&value).unwrap()).unwrap();
    let (back, chat) = project::load_with_chat(&path).unwrap();
    assert_eq!(back.shapes, doc.shapes);
    assert_eq!(chat, messages);
    // 新版保存不含 chat 键
    project::save(&doc, &path).unwrap();
    let (_, chat2) = project::load_with_chat(&path).unwrap();
    assert!(chat2.is_empty());

    // 重建的展示行：用户/助手气泡 + 工具行带执行结果
    let items = items_from_messages(&chat);
    assert_eq!(items.len(), 4);
    assert_eq!(items[0], ChatItem::User("画一个咖啡杯 logo".into()));
    match &items[1] {
        ChatItem::Assistant { text, streaming } => {
            assert_eq!(text, "先加两个重叠圆");
            assert!(!*streaming);
        }
        other => panic!("unexpected {other:?}"),
    }
    match &items[2] {
        ChatItem::Tool { name, ok, summary, .. } => {
            assert_eq!(name, "add_circle");
            assert_eq!(*ok, Some(true));
            assert_eq!(summary, "新增 1 个图形");
        }
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(items[3], ChatItem::User("再加一个矩形".into()));

    // 带摘要时最前面多一条摘要块
    let items = items_from_messages_with_summary(&chat, Some("早期需求：咖啡杯".into()));
    assert!(matches!(&items[0], ChatItem::Summary(s) if s == "早期需求：咖啡杯"));
    assert_eq!(items.len(), 5);
}
