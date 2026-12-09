//! 离屏渲染（tiny-skia）：PNG 导出与几何测试目检共用。

use crate::color::Rgb;
use crate::export::sink::{emit_face, emit_open, SkiaSink, ToPx};
use crate::geometry::Arrangement;
use tiny_skia::{FillRule, Paint, Pixmap, Transform};

pub struct RenderOptions {
    pub width: u32,
    pub height: u32,
    pub background: Option<Rgb>,
    /// 是否绘制构建辅助线。
    pub guides: bool,
    pub guide_color: Rgb,
    /// 辅助线宽度（像素）。
    pub guide_width: f32,
}

impl RenderOptions {
    pub fn square(size: u32) -> RenderOptions {
        RenderOptions {
            width: size,
            height: size,
            background: Some(Rgb::WHITE),
            guides: true,
            guide_color: Rgb::new(0x9A_A0_A6),
            guide_width: 1.0,
        }
    }
}

fn skia_color(c: Rgb) -> tiny_skia::Color {
    let (r, g, b, a) = c.to_rgba8();
    tiny_skia::Color::from_rgba8(r, g, b, a)
}

/// 渲染细分结果：`fill_of(face_index)` 返回该面的填色。
pub fn render(
    arr: &Arrangement,
    fill_of: impl Fn(usize) -> Option<Rgb>,
    opts: &RenderOptions,
) -> Pixmap {
    render_in(arr, fill_of, opts, None)
}

/// 同 [`render`]，但以 `viewport`（文档坐标）为取景范围；None 表示整个细分边界。
pub fn render_in(
    arr: &Arrangement,
    fill_of: impl Fn(usize) -> Option<Rgb>,
    opts: &RenderOptions,
    viewport: Option<crate::geometry::Rect>,
) -> Pixmap {
    let mut pixmap = Pixmap::new(opts.width, opts.height).expect("invalid pixmap size");
    if let Some(bg) = opts.background {
        pixmap.fill(skia_color(bg));
    }
    let to_px = ToPx::fit(viewport.unwrap_or(arr.bounds), opts.width, opts.height);

    // 同色面合并进一个路径（nonzero 规则），避免相邻面之间出现抗锯齿接缝
    let mut groups: Vec<(Rgb, Vec<usize>)> = Vec::new();
    for (i, _) in arr.faces.iter().enumerate() {
        if let Some(c) = fill_of(i) {
            match groups.iter_mut().find(|(gc, _)| *gc == c) {
                Some((_, list)) => list.push(i),
                None => groups.push((c, vec![i])),
            }
        }
    }
    for (color, ids) in groups {
        let mut sink = SkiaSink::new(to_px);
        for &i in &ids {
            emit_face(&arr.faces[i], &arr.pieces, &mut sink);
        }
        if let Some(path) = sink.finish() {
            let mut paint = Paint::default();
            let (r, g, b, a) = color.to_rgba8();
            paint.set_color_rgba8(r, g, b, a);
            pixmap.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
        }
    }

    if opts.guides {
        let mut sink = SkiaSink::new(to_px);
        for p in &arr.pieces {
            emit_open(p.curve, &mut sink);
        }
        if let Some(path) = sink.finish() {
            let mut paint = Paint::default();
            let (r, g, b, a) = opts.guide_color.to_rgba8();
            paint.set_color_rgba8(r, g, b, a);
            let stroke = tiny_skia::Stroke {
                width: opts.guide_width,
                ..Default::default()
            };
            pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
        }
    }

    pixmap
}
