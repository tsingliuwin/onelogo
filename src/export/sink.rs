//! 与后端无关的路径输出：GPUI 画布、SVG 导出、tiny-skia 离屏渲染共用同一套轮廓发射逻辑。

use crate::geometry::{Curve, Pt, Vc};
use std::f64::consts::FRAC_PI_2;

pub trait PathSink {
    fn move_to(&mut self, p: Pt);
    fn line_to(&mut self, p: Pt);
    /// 从当前点沿圆弧（圆心 c、半径 r、扫过 sweep 弧度）到达 to。
    fn arc_to(&mut self, c: Pt, r: f64, sweep: f64, to: Pt);
    fn close(&mut self);
}

/// 写入一条曲线（假定已位于其起点）。
#[inline]
pub fn emit_curve<S: PathSink>(cv: Curve, s: &mut S) {
    match cv {
        Curve::Line { b, .. } => s.line_to(b),
        Curve::Arc { c, r, sweep, .. } => s.arc_to(c, r, sweep, cv.end()),
    }
}

/// 把一串首尾相接的定向曲线作为闭合子路径写入。
pub fn emit_closed<S: PathSink>(curves: impl IntoIterator<Item = Curve>, s: &mut S) {
    let mut it = curves.into_iter();
    let Some(first) = it.next() else {
        return;
    };
    s.move_to(first.start());
    emit_curve(first, s);
    for c in it {
        emit_curve(c, s);
    }
    s.close();
}

/// 把一个面的所有闭环（外环 + 内洞）各作为一个闭合子路径写入；配合 nonzero 规则即得到带洞区域。
pub fn emit_face<S: PathSink>(face: &crate::geometry::Face, pieces: &[crate::geometry::Piece], s: &mut S) {
    for edges in &face.loops {
        let mut it = edges.iter().map(|e| pieces[e.piece].curve(e.reversed));
        let Some(first) = it.next() else {
            continue;
        };
        s.move_to(first.start());
        emit_curve(first, s);
        for c in it {
            emit_curve(c, s);
        }
        s.close();
    }
}

/// 把单条曲线作为开放子路径写入（辅助线用）。
pub fn emit_open<S: PathSink>(c: Curve, s: &mut S) {
    s.move_to(c.start());
    emit_curve(c, s);
}

/// 用三次贝塞尔近似圆弧（每段不超过 90°），供只支持贝塞尔的后端使用。
pub fn arc_as_cubics(c: Pt, r: f64, start: f64, sweep: f64, mut cubic_to: impl FnMut(Pt, Pt, Pt)) {
    let n = (sweep.abs() / FRAC_PI_2).ceil().max(1.0) as usize;
    let seg = sweep / n as f64;
    // 切向量 tan 已含行进方向，控制点距离取正值
    let k = 4.0 / 3.0 * (seg.abs() / 4.0).tan();
    let sgn = if sweep < 0.0 { -1.0 } else { 1.0 };
    let on = |th: f64| Pt::new(c.x + r * th.cos(), c.y + r * th.sin());
    let tan = |th: f64| Vc::new(-th.sin() * sgn, th.cos() * sgn);
    let mut th = start;
    for _ in 0..n {
        let th2 = th + seg;
        cubic_to(on(th) + tan(th) * (k * r), on(th2) - tan(th2) * (k * r), on(th2));
        th = th2;
    }
}

/// tiny-skia 后端（离屏 PNG 与测试目检）。
pub struct SkiaSink {
    pb: tiny_skia::PathBuilder,
    cur: Pt,
    to_px: ToPx,
}

/// 文档坐标 → 像素坐标的缩放平移。
#[derive(Clone, Copy, Debug)]
pub struct ToPx {
    pub scale: f32,
    pub ox: f32,
    pub oy: f32,
}

impl ToPx {
    /// 让文档区域 bounds 等比适配到 w×h 像素并居中。
    pub fn fit(bounds: crate::geometry::Rect, w: u32, h: u32) -> ToPx {
        let bw = bounds.width().max(1e-9) as f32;
        let bh = bounds.height().max(1e-9) as f32;
        let scale = (w as f32 / bw).min(h as f32 / bh);
        ToPx {
            scale,
            ox: (w as f32 - bw * scale) / 2.0 - bounds.x0 as f32 * scale,
            oy: (h as f32 - bh * scale) / 2.0 - bounds.y0 as f32 * scale,
        }
    }

    pub fn pt(&self, p: Pt) -> (f32, f32) {
        (p.x as f32 * self.scale + self.ox, p.y as f32 * self.scale + self.oy)
    }
}

impl SkiaSink {
    pub fn new(to_px: ToPx) -> Self {
        Self {
            pb: tiny_skia::PathBuilder::new(),
            cur: Pt::default(),
            to_px,
        }
    }

    pub fn finish(self) -> Option<tiny_skia::Path> {
        self.pb.finish()
    }
}

impl PathSink for SkiaSink {
    fn move_to(&mut self, p: Pt) {
        let (x, y) = self.to_px.pt(p);
        self.pb.move_to(x, y);
        self.cur = p;
    }

    fn line_to(&mut self, p: Pt) {
        let (x, y) = self.to_px.pt(p);
        self.pb.line_to(x, y);
        self.cur = p;
    }

    fn arc_to(&mut self, c: Pt, r: f64, sweep: f64, to: Pt) {
        let start = (self.cur - c).angle();
        let Self { pb, to_px, .. } = self;
        arc_as_cubics(c, r, start, sweep, |c1, c2, p| {
            let (x1, y1) = to_px.pt(c1);
            let (x2, y2) = to_px.pt(c2);
            let (x, y) = to_px.pt(p);
            pb.cubic_to(x1, y1, x2, y2, x, y);
        });
        self.cur = to;
    }

    fn close(&mut self) {
        self.pb.close();
    }
}
