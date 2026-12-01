use easylogo::export::{document_png, document_svg, project, svg};
use easylogo::model::samples;

fn tmp(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("easylogo-test-{}", std::process::id()));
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
            guide_color: easylogo::color::Rgb::new(0x9A_A0_A6),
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
    let path = tmp("sample.easylogo.json");
    project::save(&doc, &path).unwrap();
    let back = project::load(&path).unwrap();
    assert_eq!(back.shapes, doc.shapes);
    assert_eq!(back.filled_face_count(), doc.filled_face_count());
    assert!(project::load(&tmp("missing.easylogo.json")).is_err());

    // 命令行导出
    let exe = env!("CARGO_BIN_EXE_easylogo");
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
