//! GPUI 画布绘制：把文档（填充区域 + 构建辅助线）画到窗口上。

use crate::color::Rgb;
use crate::export::sink::{emit_face, emit_open, PathSink, ToPx};
use crate::geometry::{Curve, Pt, Rect};
use crate::model::{Document, ShapeGeom, ShapeId};
use gpui_kit::*;
use std::f64::consts::PI;

pub struct PaintOptions {
    pub hover_face: Option<usize>,
    pub selected: Vec<ShapeId>,
    pub show_guides: bool,
    /// 正在绘制的橡皮筋图形。
    pub rubber: Option<ShapeGeom>,
    /// 画板外区域的底色。
    pub canvas_bg: Hsla,
    pub guide: Rgba,
    pub guide_selected: Rgba,
    pub accent: Rgba,
    pub border: Hsla,
}

/// GPUI 后端的路径输出。
pub struct GpuiSink {
    pub pb: PathBuilder,
    cur: Pt,
    to_px: ToPx,
}

impl GpuiSink {
    pub fn fill(to_px: ToPx) -> Self {
        Self {
            pb: PathBuilder::fill().with_style(PathStyle::Fill(FillOptions {
                fill_rule: FillRule::NonZero,
            })),
            cur: Pt::default(),
            to_px,
        }
    }

    pub fn stroke(to_px: ToPx, width: f32) -> Self {
        Self {
            pb: PathBuilder::stroke(px(width)),
            cur: Pt::default(),
            to_px,
        }
    }

    pub fn dashed(mut self) -> Self {
        self.pb = self.pb.dash_array(&[px(5.0), px(4.0)]);
        self
    }

    pub fn build(self) -> Option<Path> {
        self.pb.build().ok()
    }
}

impl PathSink for GpuiSink {
    fn move_to(&mut self, p: Pt) {
        let (x, y) = self.to_px.pt(p);
        self.pb.move_to(point(px(x), px(y)));
        self.cur = p;
    }

    fn line_to(&mut self, p: Pt) {
        let (x, y) = self.to_px.pt(p);
        self.pb.line_to(point(px(x), px(y)));
        self.cur = p;
    }

    fn arc_to(&mut self, c: Pt, r: f64, sweep: f64, to: Pt) {
        let rad = px((r * self.to_px.scale as f64).max(0.0) as f32);
        let (x, y) = self.to_px.pt(to);
        let _ = c;
        self.pb.arc_to(
            point(rad, rad),
            px(0.0),
            sweep.abs() > PI,
            sweep > 0.0,
            point(px(x), px(y)),
        );
        self.cur = to;
    }

    fn close(&mut self) {
        self.pb.close();
    }
}

fn rgba(c: Rgb) -> Rgba {
    let [r, g, b, a] = c.to_rgba();
    Rgba { r, g, b, a }
}

fn screen_rect(to_px: ToPx, r: Rect) -> Bounds<Pixels> {
    let (x0, y0) = to_px.pt(Pt::new(r.x0, r.y0));
    let (x1, y1) = to_px.pt(Pt::new(r.x1, r.y1));
    Bounds {
        origin: point(px(x0), px(y0)),
        size: size(px(x1 - x0), px(y1 - y0)),
    }
}

/// 绘制整个画布区域：底色、画板、填充区域、悬停高亮、辅助线、橡皮筋。
pub fn paint_canvas(
    window: &mut Window,
    canvas: Bounds<Pixels>,
    doc: &Document,
    opts: &PaintOptions,
    view: ToPx,
) {
    // 所有绘制都裁剪在画布元素范围内（放大时图形会伸出画板）
    window.with_content_mask(Some(ContentMask { bounds: canvas }), |window| {
        paint_inner(window, canvas, doc, opts, view);
    });
}

fn paint_inner(
    window: &mut Window,
    canvas: Bounds<Pixels>,
    doc: &Document,
    opts: &PaintOptions,
    view: ToPx,
) {
    window.paint_quad(fill(canvas, opts.canvas_bg));

    let artboard = screen_rect(view, doc.bounds());
    // 画板阴影与底色
    let shadow = artboard.dilate(px(3.0));
    window.paint_quad(fill(shadow, Rgba { r: 0.0, g: 0.0, b: 0.0, a: 0.18 }));
    let bg = doc.artboard.background.unwrap_or(Rgb::WHITE);
    window.paint_quad(fill(artboard, rgba(bg)));

    let mask = Some(ContentMask { bounds: artboard });
    window.with_content_mask(mask, |window| {
        // 填充区域按颜色分组，一组一个路径（nonzero），相邻面之间没有接缝
        let mut groups: Vec<(Rgb, Vec<usize>)> = Vec::new();
        for (i, _) in doc.arrangement.faces.iter().enumerate() {
            if let Some(c) = doc.fill_color_of_face(i) {
                match groups.iter_mut().find(|(gc, _)| *gc == c) {
                    Some((_, list)) => list.push(i),
                    None => groups.push((c, vec![i])),
                }
            }
        }
        for (color, ids) in groups {
            let mut sink = GpuiSink::fill(view);
            for &i in &ids {
                emit_face(&doc.arrangement.faces[i], &doc.arrangement.pieces, &mut sink);
            }
            if let Some(path) = sink.build() {
                window.paint_path(path, rgba(color));
            }
        }

        // 悬停高亮
        if let Some(i) = opts.hover_face {
            let mut sink = GpuiSink::fill(view);
            emit_face(&doc.arrangement.faces[i], &doc.arrangement.pieces, &mut sink);
            if let Some(path) = sink.build() {
                window.paint_path(path, opts.accent.opacity(0.35));
            }
        }

        // 构建辅助线
        if opts.show_guides {
            let b = doc.bounds();
            for shape in doc.shapes.iter().filter(|s| s.visible) {
                let selected = opts.selected.contains(&shape.id);
                let mut sink = GpuiSink::stroke(view, if selected { 1.8 } else { 1.0 });
                for cv in shape.geom.outlines(b) {
                    emit_open(cv, &mut sink);
                }
                if let Some(path) = sink.build() {
                    window.paint_path(
                        path,
                        if selected { opts.guide_selected } else { opts.guide },
                    );
                }
            }
        }

        // 橡皮筋
        if let Some(g) = opts.rubber {
            let mut sink = GpuiSink::stroke(view, 1.5).dashed();
            for cv in g.raw_outlines() {
                emit_open(cv, &mut sink);
            }
            if let Some(path) = sink.build() {
                window.paint_path(path, opts.accent);
            }
        }
    });

    // 画板边框（不裁剪）
    window.paint_quad(outline(artboard, opts.border, BorderStyle::Solid));
}

/// 供测试与导出复用：把一组曲线写入 GPUI 路径（屏幕坐标）。
pub fn stroke_curves(curves: &[Curve], view: ToPx, width: f32) -> Option<Path> {
    let mut sink = GpuiSink::stroke(view, width);
    for cv in curves {
        emit_open(*cv, &mut sink);
    }
    sink.build()
}
