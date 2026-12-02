//! 文档坐标 ↔ 屏幕坐标的平移缩放变换。

use crate::export::sink::ToPx;
use crate::geometry::{Pt, Rect};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CanvasView {
    /// 每文档单位对应的逻辑像素数。
    pub scale: f64,
    pub ox: f64,
    pub oy: f64,
    /// 是否处于「适配」状态：布局变化（侧边栏开关/拖宽）时自动重新适配；
    /// 手动缩放/平移后为 false，布局变化改为把画板拉回可视区。
    pub fitted: bool,
}

pub const MIN_SCALE: f64 = 0.02;
pub const MAX_SCALE: f64 = 40.0;

/// 把文档完整放进 avail_w×avail_h 所需的缩放（夹在 MIN/MAX 之间）；空间不足返回 None。
pub fn fit_scale(doc: Rect, avail_w: f32, avail_h: f32) -> Option<f64> {
    if avail_w <= 0.0 || avail_h <= 0.0 {
        return None;
    }
    let s = (avail_w as f64 / doc.width().max(1e-9)).min(avail_h as f64 / doc.height().max(1e-9));
    Some(s.clamp(MIN_SCALE, MAX_SCALE))
}

impl CanvasView {
    pub fn new() -> Self {
        Self {
            scale: 1.0,
            ox: 0.0,
            oy: 0.0,
            fitted: false,
        }
    }

    pub fn to_screen(&self, p: Pt) -> (f32, f32) {
        (
            (p.x * self.scale + self.ox) as f32,
            (p.y * self.scale + self.oy) as f32,
        )
    }

    /// 从相对画布左上角的屏幕坐标换算回文档坐标。
    pub fn to_doc(&self, sx: f32, sy: f32) -> Pt {
        Pt::new(
            (sx as f64 - self.ox) / self.scale,
            (sy as f64 - self.oy) / self.scale,
        )
    }

    /// 让文档区域在 vw×vh 的视口内居中：四周留 `margin`，顶部留 `top_margin`
    /// （画布顶部悬浮着工具栏，画板要避开它）。
    pub fn fit(&mut self, doc: Rect, vw: f32, vh: f32, margin: f32, top_margin: f32) {
        self.fit_with_margins(doc, vw, vh, margin, top_margin, margin, margin);
    }

    /// 非对称边距适配：左/上/右/下各自留出悬浮层（工具栏、属性面板、对话胶囊、缩放条）的空间，
    /// 保证适配后的画板完整可见、不被任何悬浮层遮挡。
    pub fn fit_with_margins(
        &mut self,
        doc: Rect,
        vw: f32,
        vh: f32,
        left: f32,
        top: f32,
        right: f32,
        bottom: f32,
    ) {
        let Some(scale) = fit_scale(doc, vw - left - right, vh - top - bottom) else {
            return;
        };
        let c = doc.center();
        self.scale = scale;
        self.ox = (left + (vw - left - right) / 2.0) as f64 - c.x * self.scale;
        self.oy = (top + (vh - top - bottom) / 2.0) as f64 - c.y * self.scale;
        self.fitted = true;
    }

    /// 以屏幕点 (sx, sy) 为锚缩放，该点下的文档内容保持不动。
    pub fn zoom_at(&mut self, factor: f64, sx: f32, sy: f32) {
        let new_scale = (self.scale * factor).clamp(MIN_SCALE, MAX_SCALE);
        let factor = new_scale / self.scale;
        self.ox = sx as f64 - (sx as f64 - self.ox) * factor;
        self.oy = sy as f64 - (sy as f64 - self.oy) * factor;
        self.scale = new_scale;
        self.fitted = false;
    }

    pub fn pan(&mut self, dx: f32, dy: f32) {
        self.ox += dx as f64;
        self.oy += dy as f64;
        self.fitted = false;
    }

/// 视口变化或缩放后保持画板可见（与 [`Self::fit`] 同一套边距约定）：
/// - 画板在某个方向放得下：中心跑出视口才拉回居中，部分可见时尊重用户的平移；
/// - 放不下（如 100% 时画板高过视口）：顶/左对齐留边距（顶部避开悬浮工具栏），
///   溢出向下/向右，可以平移查看；用户已平移到画板中下部（顶部在视口内）则不动。
pub fn clamp_to(&mut self, doc: Rect, vw: f32, vh: f32, margin: f32, top_margin: f32) {
    let avail_w = vw - 2.0 * margin;
    let avail_h = vh - margin - top_margin;
    if avail_w <= 0.0 || avail_h <= 0.0 {
        return;
    }
    let (x0, y0) = self.to_screen(Pt::new(doc.x0, doc.y0));
    let (x1, y1) = self.to_screen(Pt::new(doc.x1, doc.y1));
    // 水平
    if (x1 - x0).abs() <= avail_w {
        let c = (x0 + x1) / 2.0;
        if !(0.0..=vw).contains(&c) {
            self.ox += (vw / 2.0 - c) as f64;
        }
    } else if !(margin..=vw).contains(&x0) {
        self.ox += (margin - x0) as f64;
    }
    // 垂直
    if (y1 - y0).abs() <= avail_h {
        let c = (y0 + y1) / 2.0;
        if !(0.0..=vh).contains(&c) {
            self.oy += (top_margin + avail_h / 2.0 - c) as f64;
        }
    } else if !(top_margin..=vh).contains(&y0) {
        self.oy += (top_margin - y0) as f64;
    }
}

    pub fn to_px(&self) -> ToPx {
        ToPx {
            scale: self.scale as f32,
            ox: self.ox as f32,
            oy: self.oy as f32,
        }
    }

    /// 某个屏幕像素容差对应的文档单位。
    pub fn tolerance(&self, px: f64) -> f64 {
        px / self.scale
    }
}

impl Default for CanvasView {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zoom_keeps_anchor_fixed() {
        let mut v = CanvasView::new();
        v.fit(Rect::from_xywh(0.0, 0.0, 1000.0, 1000.0), 800.0, 600.0, 20.0, 20.0);
        let doc = v.to_doc(300.0, 200.0);
        v.zoom_at(1.5, 300.0, 200.0);
        let after = v.to_doc(300.0, 200.0);
        assert!((doc.x - after.x).abs() < 1e-9 && (doc.y - after.y).abs() < 1e-9);
        let (sx, sy) = v.to_screen(doc);
        assert!((sx - 300.0).abs() < 1e-3 && (sy - 200.0).abs() < 1e-3);
    }

    #[test]
    fn fit_centers_document() {
        let mut v = CanvasView::new();
        v.fit(Rect::from_xywh(0.0, 0.0, 1000.0, 500.0), 800.0, 600.0, 20.0, 20.0);
        let (sx, sy) = v.to_screen(Pt::new(500.0, 250.0));
        assert!((sx - 400.0).abs() < 1e-6 && (sy - 300.0).abs() < 1e-6);
        // 可用区域 760×560，宽度受限：scale = 760 / 1000
        assert!((v.scale - 0.76).abs() < 1e-9);
        // 顶部留白更大时，画板在剩余区域内垂直居中：可用高度 680，scale 0.68
        v.fit(Rect::from_xywh(0.0, 0.0, 1000.0, 1000.0), 800.0, 800.0, 20.0, 100.0);
        let (_, sy) = v.to_screen(Pt::new(500.0, 500.0));
        assert!((sy - 440.0).abs() < 1e-6, "center of 100..780 band");
        assert!((v.scale - 0.68).abs() < 1e-9);
    }

    #[test]
    fn layout_change_keeps_board_visible() {
        let doc = Rect::from_xywh(0.0, 0.0, 1000.0, 1000.0);

        // 100%（画板既宽也高都放不下）：顶对齐 + 左对齐，溢出向下/向右
        let mut v = CanvasView::new();
        v.fit(doc, 800.0, 600.0, 20.0, 20.0);
        v.zoom_at(1.0 / v.scale, 400.0, 300.0);
        assert!(!v.fitted, "缩放后脱离适配态");
        v.clamp_to(doc, 800.0, 600.0, 20.0, 20.0);
        let (x0, y0) = v.to_screen(Pt::new(0.0, 0.0));
        assert!((x0 - 20.0).abs() < 1e-6, "放不下时左对齐边距");
        assert!((y0 - 20.0).abs() < 1e-6, "放不下时顶对齐（避开顶部悬浮工具栏）");

        // 已向下平移（画板顶部在 top_margin..vh 内）→ 不动，尊重平移
        v.pan(0.0, 300.0);
        let before = (v.ox, v.oy);
        v.clamp_to(doc, 800.0, 600.0, 20.0, 20.0);
        assert_eq!((v.ox, v.oy), before);

        // 放得下：中心跑出视口才拉回居中
        let mut v2 = CanvasView::new();
        v2.fit(doc, 2000.0, 2000.0, 20.0, 20.0);
        v2.pan(5000.0, 0.0);
        v2.clamp_to(doc, 2000.0, 2000.0, 20.0, 20.0);
        let (sx, sy) = v2.to_screen(doc.center());
        assert!((sx - 1000.0).abs() < 1e-6, "拉回水平居中");
        assert!((sy - 1000.0).abs() < 1e-6, "垂直未跑出则不动");

        // 部分可见（中心在视口内）→ 不动
        let mut v3 = CanvasView::new();
        v3.fit(doc, 2000.0, 2000.0, 20.0, 20.0);
        v3.pan(100.0, 100.0);
        let before = (v3.ox, v3.oy);
        v3.clamp_to(doc, 2000.0, 2000.0, 20.0, 20.0);
        assert_eq!((v3.ox, v3.oy), before, "部分可见时不夹取");

        // 适配态：视口变化后重新 fit（fitted 保持 true）
        let mut v4 = CanvasView::new();
        v4.fit(doc, 800.0, 600.0, 20.0, 20.0);
        v4.fit(doc, 400.0, 600.0, 20.0, 20.0);
        assert!(v4.fitted);
        assert!((v4.scale - 0.36).abs() < 1e-9, "按新视口宽度重新适配");
    }
}
