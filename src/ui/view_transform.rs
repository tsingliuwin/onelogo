//! 文档坐标 ↔ 屏幕坐标的平移缩放变换。

use crate::export::sink::ToPx;
use crate::geometry::{Pt, Rect};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CanvasView {
    /// 每文档单位对应的逻辑像素数。
    pub scale: f64,
    pub ox: f64,
    pub oy: f64,
}

pub const MIN_SCALE: f64 = 0.02;
pub const MAX_SCALE: f64 = 40.0;

impl CanvasView {
    pub fn new() -> Self {
        Self {
            scale: 1.0,
            ox: 0.0,
            oy: 0.0,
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
        let (avail_w, avail_h) = ((vw - 2.0 * margin) as f64, (vh - margin - top_margin) as f64);
        if avail_w <= 0.0 || avail_h <= 0.0 {
            return;
        }
        let scale = (avail_w / doc.width().max(1e-9)).min(avail_h / doc.height().max(1e-9));
        let c = doc.center();
        self.scale = scale.clamp(MIN_SCALE, MAX_SCALE);
        self.ox = avail_w / 2.0 - c.x * self.scale + margin as f64;
        self.oy = avail_h / 2.0 - c.y * self.scale + top_margin as f64;
    }

    /// 以屏幕点 (sx, sy) 为锚缩放，该点下的文档内容保持不动。
    pub fn zoom_at(&mut self, factor: f64, sx: f32, sy: f32) {
        let new_scale = (self.scale * factor).clamp(MIN_SCALE, MAX_SCALE);
        let factor = new_scale / self.scale;
        self.ox = sx as f64 - (sx as f64 - self.ox) * factor;
        self.oy = sy as f64 - (sy as f64 - self.oy) * factor;
        self.scale = new_scale;
    }

    pub fn pan(&mut self, dx: f32, dy: f32) {
        self.ox += dx as f64;
        self.oy += dy as f64;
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
}
