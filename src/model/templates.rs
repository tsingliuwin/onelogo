//! 构图模板：古法 logo 常用的辅助网格，一次生成一组构建图形。

use crate::geometry::{Pt, Rect};
use crate::model::shapes::ShapeGeom;
use serde::{Deserialize, Serialize};

/// 黄金比例。
pub const PHI: f64 = 1.618_033_988_749_895;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Pattern {
    /// 重叠圆阵（生命之花式）：相邻圆心距 = 半径，奇数行错开半个半径。
    OverlappingCircles { c: Pt, r: f64, cols: u32, rows: u32 },
    /// 同心圆，半径按 ratio 递减。
    Concentric { c: Pt, r: f64, count: u32, ratio: f64 },
    /// 画板均分线（竖 cols 条 + 横 rows 条）。
    SquareGrid { cols: u32, rows: u32 },
    /// 黄金圆螺线：半径按 1/φ 递减，相邻圆内切，切点每步转 90°。
    GoldenCircles { c: Pt, r: f64, count: u32, start_deg: f64 },
    /// 同一正多边形绕中心旋转 copies 份。
    RotatedPolygons { c: Pt, r: f64, sides: u32, copies: u32, step_deg: f64 },
}

impl Pattern {
    pub fn name(&self) -> &'static str {
        match self {
            Pattern::OverlappingCircles { .. } => "overlapping_circles",
            Pattern::Concentric { .. } => "concentric",
            Pattern::SquareGrid { .. } => "square_grid",
            Pattern::GoldenCircles { .. } => "golden_circles",
            Pattern::RotatedPolygons { .. } => "rotated_polygons",
        }
    }

    pub fn generate(&self, artboard: Rect) -> Vec<ShapeGeom> {
        match *self {
            Pattern::OverlappingCircles { c, r, cols, rows } => overlapping_circles(c, r, cols, rows),
            Pattern::Concentric { c, r, count, ratio } => concentric(c, r, count, ratio),
            Pattern::SquareGrid { cols, rows } => square_grid(artboard, cols, rows),
            Pattern::GoldenCircles { c, r, count, start_deg } => golden_circles(c, r, count, start_deg),
            Pattern::RotatedPolygons { c, r, sides, copies, step_deg } => {
                rotated_polygons(c, r, sides, copies, step_deg)
            }
        }
    }
}

pub fn overlapping_circles(c: Pt, r: f64, cols: u32, rows: u32) -> Vec<ShapeGeom> {
    let (cols, rows) = (cols.max(1) as f64, rows.max(1) as f64);
    let dy = r * 3.0f64.sqrt() / 2.0;
    let x0 = c.x - (cols - 1.0) * r / 2.0;
    let y0 = c.y - (rows - 1.0) * dy / 2.0;
    let mut out = Vec::new();
    for row in 0..rows as u32 {
        for col in 0..cols as u32 {
            let x = x0 + col as f64 * r + if row % 2 == 1 { r / 2.0 } else { 0.0 };
            let y = y0 + row as f64 * dy;
            out.push(ShapeGeom::circle(Pt::new(x, y), r));
        }
    }
    out
}

pub fn concentric(c: Pt, r: f64, count: u32, ratio: f64) -> Vec<ShapeGeom> {
    let ratio = if ratio > 1.0 { 1.0 / ratio } else { ratio };
    (0..count.max(1))
        .map(|k| ShapeGeom::circle(c, r * ratio.powi(k as i32)))
        .collect()
}

pub fn square_grid(artboard: Rect, cols: u32, rows: u32) -> Vec<ShapeGeom> {
    let mut out = Vec::new();
    let (x0, y0, x1, y1) = (artboard.x0, artboard.y0, artboard.x1, artboard.y1);
    for i in 1..cols.max(1) {
        let x = x0 + artboard.width() * i as f64 / cols as f64;
        out.push(ShapeGeom::line(Pt::new(x, y0), Pt::new(x, y1)));
    }
    for j in 1..rows.max(1) {
        let y = y0 + artboard.height() * j as f64 / rows as f64;
        out.push(ShapeGeom::line(Pt::new(x0, y), Pt::new(x1, y)));
    }
    out
}

pub fn golden_circles(c: Pt, r: f64, count: u32, start_deg: f64) -> Vec<ShapeGeom> {
    let mut out = Vec::new();
    let (mut cx, mut cy, mut cr) = (c.x, c.y, r);
    for k in 0..count.max(1) {
        out.push(ShapeGeom::circle(Pt::new(cx, cy), cr));
        let nr = cr / PHI;
        let th = (start_deg + 90.0 * (k + 1) as f64).to_radians();
        cx += (cr - nr) * th.cos();
        cy += (cr - nr) * th.sin();
        cr = nr;
    }
    out
}

pub fn rotated_polygons(c: Pt, r: f64, sides: u32, copies: u32, step_deg: f64) -> Vec<ShapeGeom> {
    (0..copies.max(1))
        .map(|k| ShapeGeom::polygon(c, r, sides, step_deg * k as f64))
        .collect()
}
