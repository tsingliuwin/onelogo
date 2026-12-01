//! 导出：与后端无关的路径输出、离屏 PNG、SVG、项目文件。

pub mod png;
pub mod project;
pub mod sink;
pub mod svg;

pub use png::{render, RenderOptions};
pub use sink::{PathSink, ToPx};

use crate::color::Rgb;
use crate::model::Document;

/// 整个文档导出为 SVG 文本。
pub fn document_svg(doc: &Document) -> String {
    svg::svg(
        &doc.arrangement,
        |i| doc.fill_color_of_face(i),
        &svg::SvgOptions {
            background: doc.artboard.background,
            guides: None,
            guide_color: Rgb::new(0x9A_A0_A6),
        },
    )
}

/// 整个文档离屏渲染为 PNG（宽度 `width` 像素，高度按画板比例）。
pub fn document_png(doc: &Document, width: u32) -> Result<Vec<u8>, String> {
    let h = (width as f64 * doc.artboard.h / doc.artboard.w).round().max(1.0) as u32;
    let opts = RenderOptions {
        width,
        height: h,
        background: doc.artboard.background,
        guides: false,
        guide_color: Rgb::new(0x9A_A0_A6),
        guide_width: 1.0,
    };
    render(&doc.arrangement, |i| doc.fill_color_of_face(i), &opts)
        .encode_png()
        .map_err(|e| e.to_string())
}
