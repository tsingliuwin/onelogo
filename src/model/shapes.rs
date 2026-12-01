//! 构建图形：用户（或 Agent）画在画板上的圆、直线、正多边形与矩形。

use crate::geometry::{Boundary, Curve, Pt, Rect, Vc};
use serde::{Deserialize, Serialize};
use std::f64::consts::{PI, TAU};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ShapeId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ShapeKind {
    Circle,
    Line,
    Polygon,
    Rect,
}

impl ShapeKind {
    pub fn label(self) -> &'static str {
        match self {
            ShapeKind::Circle => "圆",
            ShapeKind::Line => "直线",
            ShapeKind::Polygon => "多边形",
            ShapeKind::Rect => "矩形",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum ShapeGeom {
    Circle { c: Pt, r: f64 },
    Line { a: Pt, b: Pt },
    Polygon { c: Pt, r: f64, sides: u32, rot_deg: f64 },
    Rect { c: Pt, w: f64, h: f64, rot_deg: f64 },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Shape {
    pub id: ShapeId,
    pub geom: ShapeGeom,
    /// 隐藏后既不参与细分也不绘制，但仍保留在文档中。
    pub visible: bool,
}

impl Shape {
    pub fn new(id: ShapeId, geom: ShapeGeom) -> Self {
        Self {
            id,
            geom,
            visible: true,
        }
    }
}

impl ShapeGeom {
    pub fn circle(c: Pt, r: f64) -> Self {
        ShapeGeom::Circle { c, r }
    }

    pub fn line(a: Pt, b: Pt) -> Self {
        ShapeGeom::Line { a, b }
    }

    pub fn polygon(c: Pt, r: f64, sides: u32, rot_deg: f64) -> Self {
        ShapeGeom::Polygon {
            c,
            r,
            sides: sides.max(3),
            rot_deg,
        }
    }

    pub fn rect(c: Pt, w: f64, h: f64, rot_deg: f64) -> Self {
        ShapeGeom::Rect { c, w, h, rot_deg }
    }

    pub fn kind(&self) -> ShapeKind {
        match self {
            ShapeGeom::Circle { .. } => ShapeKind::Circle,
            ShapeGeom::Line { .. } => ShapeKind::Line,
            ShapeGeom::Polygon { .. } => ShapeKind::Polygon,
            ShapeGeom::Rect { .. } => ShapeKind::Rect,
        }
    }

    pub fn center(&self) -> Pt {
        match *self {
            ShapeGeom::Circle { c, .. }
            | ShapeGeom::Polygon { c, .. }
            | ShapeGeom::Rect { c, .. } => c,
            ShapeGeom::Line { a, b } => Pt::new((a.x + b.x) / 2.0, (a.y + b.y) / 2.0),
        }
    }

    /// 闭合多边形类图形的顶点（代数逆时针）。
    pub fn vertices(&self) -> Vec<Pt> {
        match *self {
            ShapeGeom::Circle { .. } | ShapeGeom::Line { .. } => vec![],
            ShapeGeom::Polygon { c, r, sides, rot_deg } => (0..sides)
                .map(|i| {
                    let th = rot_deg.to_radians() + TAU * i as f64 / sides as f64;
                    Pt::new(c.x + r * th.cos(), c.y + r * th.sin())
                })
                .collect(),
            ShapeGeom::Rect { c, w, h, rot_deg } => {
                let (hx, hy) = (w / 2.0, h / 2.0);
                let th = rot_deg.to_radians();
                let (cs, sn) = (th.cos(), th.sin());
                [(-hx, -hy), (hx, -hy), (hx, hy), (-hx, hy)]
                    .iter()
                    .map(|&(x, y)| Pt::new(c.x + x * cs - y * sn, c.y + x * sn + y * cs))
                    .collect()
            }
        }
    }

    /// 参与细分的边界；直线裁剪到画板，完全不穿过画板时返回 None。
    pub fn boundary(&self, artboard: Rect) -> Option<Boundary> {
        match *self {
            ShapeGeom::Circle { c, r } => Some(Boundary::circle(c, r)),
            ShapeGeom::Line { a, b } => artboard
                .clip_segment(a, b)
                .map(|(a, b)| Boundary::open(vec![Curve::line(a, b)])),
            _ => Some(Boundary::polygon(&self.vertices())),
        }
    }

    /// 不裁剪的轮廓曲线（橡皮筋绘制用）。
    pub fn raw_outlines(&self) -> Vec<Curve> {
        match *self {
            ShapeGeom::Line { a, b } => vec![Curve::line(a, b)],
            _ => self.outlines(Rect::from_xywh(-1e9, -1e9, 2e9, 2e9)),
        }
    }

    /// 轮廓曲线（绘制辅助线、命中测试、导出辅助图层）。直线以画板裁剪后的两段端点表示。
    pub fn outlines(&self, artboard: Rect) -> Vec<Curve> {
        match *self {
            ShapeGeom::Circle { c, r } => vec![
                Curve::arc(c, r, 0.0, PI),
                Curve::arc(c, r, PI, PI),
            ],
            ShapeGeom::Line { a, b } => artboard
                .clip_segment(a, b)
                .map(|(a, b)| vec![Curve::line(a, b)])
                .unwrap_or_default(),
            _ => {
                let v = self.vertices();
                (0..v.len())
                    .map(|i| Curve::line(v[i], v[(i + 1) % v.len()]))
                    .collect()
            }
        }
    }

    pub fn bbox(&self) -> Rect {
        match *self {
            ShapeGeom::Circle { c, r } => Rect::from_xywh(c.x - r, c.y - r, 2.0 * r, 2.0 * r),
            ShapeGeom::Line { a, b } => Rect::new(a, b),
            _ => {
                let v = self.vertices();
                let mut r = Rect::new(v[0], v[1]);
                for p in &v[2..] {
                    r.include(*p);
                }
                r
            }
        }
    }

    pub fn translate(&mut self, dx: f64, dy: f64) {
        let d = Vc::new(dx, dy);
        match self {
            ShapeGeom::Circle { c, .. } | ShapeGeom::Polygon { c, .. } | ShapeGeom::Rect { c, .. } => {
                *c = *c + d
            }
            ShapeGeom::Line { a, b } => {
                *a = *a + d;
                *b = *b + d;
            }
        }
    }

    /// 绕图形中心旋转（圆本身不变）。
    pub fn rotate_deg(&mut self, deg: f64) {
        let th = deg.to_radians();
        let rotate = |p: Pt, c: Pt| -> Pt {
            let v = p - c;
            Pt::new(
                c.x + v.x * th.cos() - v.y * th.sin(),
                c.y + v.x * th.sin() + v.y * th.cos(),
            )
        };
        match self {
            ShapeGeom::Circle { .. } => {}
            ShapeGeom::Polygon { rot_deg, .. } | ShapeGeom::Rect { rot_deg, .. } => {
                *rot_deg += deg
            }
            ShapeGeom::Line { a, b } => {
                let c = Pt::new((a.x + b.x) / 2.0, (a.y + b.y) / 2.0);
                *a = rotate(*a, c);
                *b = rotate(*b, c);
            }
        }
    }

    /// 绕图形中心等比缩放。
    pub fn scale(&mut self, s: f64) {
        let scale = |p: Pt, c: Pt| -> Pt { c + (p - c) * s };
        match self {
            ShapeGeom::Circle { r, .. } | ShapeGeom::Polygon { r, .. } => *r *= s,
            ShapeGeom::Rect { w, h, .. } => {
                *w *= s;
                *h *= s;
            }
            ShapeGeom::Line { a, b } => {
                let c = Pt::new((a.x + b.x) / 2.0, (a.y + b.y) / 2.0);
                *a = scale(*a, c);
                *b = scale(*b, c);
            }
        }
    }

    /// 关于竖直线 x = x0 镜像。
    pub fn mirror_x(&mut self, x0: f64) {
        let flip = |p: Pt| Pt::new(2.0 * x0 - p.x, p.y);
        match self {
            ShapeGeom::Circle { c, .. } | ShapeGeom::Polygon { c, .. } | ShapeGeom::Rect { c, .. } => {
                c.x = 2.0 * x0 - c.x
            }
            ShapeGeom::Line { a, b } => {
                *a = flip(*a);
                *b = flip(*b);
            }
        }
        match self {
            ShapeGeom::Polygon { rot_deg, .. } | ShapeGeom::Rect { rot_deg, .. } => {
                *rot_deg = 180.0 - *rot_deg
            }
            _ => {}
        }
    }

    /// 关于水平线 y = y0 镜像。
    pub fn mirror_y(&mut self, y0: f64) {
        let flip = |p: Pt| Pt::new(p.x, 2.0 * y0 - p.y);
        match self {
            ShapeGeom::Circle { c, .. } | ShapeGeom::Polygon { c, .. } | ShapeGeom::Rect { c, .. } => {
                c.y = 2.0 * y0 - c.y
            }
            ShapeGeom::Line { a, b } => {
                *a = flip(*a);
                *b = flip(*b);
            }
        }
        match self {
            ShapeGeom::Polygon { rot_deg, .. } | ShapeGeom::Rect { rot_deg, .. } => {
                *rot_deg = -*rot_deg
            }
            _ => {}
        }
    }

    /// 点是否位于闭合图形内部（直线恒为 false）。
    pub fn contains_p(&self, artboard: Rect, p: Pt) -> bool {
        match self {
            ShapeGeom::Circle { c, r } => p.dist2(*c) < r * r,
            ShapeGeom::Line { .. } => false,
            _ => crate::geometry::region::inside(self.outlines(artboard), p),
        }
    }

    /// 点到轮廓的距离（文档单位）。
    pub fn dist_to(&self, artboard: Rect, p: Pt) -> f64 {
        match self {
            ShapeGeom::Circle { c, r } => (p.dist(*c) - r).abs(),
            _ => self
                .outlines(artboard)
                .iter()
                .map(|cv| cv.dist(p))
                .fold(f64::INFINITY, f64::min),
        }
    }

    /// 面板与 Agent 用的简短描述。
    pub fn label(&self) -> String {
        match *self {
            ShapeGeom::Circle { c, r } => format!("圆 ({:.0}, {:.0}) r={:.0}", c.x, c.y, r),
            ShapeGeom::Line { a, b } => format!("直线 ({:.0}, {:.0})–({:.0}, {:.0})", a.x, a.y, b.x, b.y),
            ShapeGeom::Polygon { c, r, sides, rot_deg } => {
                format!("{}边形 ({:.0}, {:.0}) r={:.0} 旋转{:.0}°", sides, c.x, c.y, r, rot_deg)
            }
            ShapeGeom::Rect { c, w, h, rot_deg } => {
                format!("矩形 ({:.0}, {:.0}) {:.0}×{:.0} 旋转{:.0}°", c.x, c.y, w, h, rot_deg)
            }
        }
    }

    /// 序列化为 Agent 工具返回用的紧凑 JSON。
    pub fn to_json(&self) -> serde_json::Value {
        match *self {
            ShapeGeom::Circle { c, r } => serde_json::json!({
                "kind": "circle", "x": c.x, "y": c.y, "r": r,
            }),
            ShapeGeom::Line { a, b } => serde_json::json!({
                "kind": "line", "x1": a.x, "y1": a.y, "x2": b.x, "y2": b.y,
            }),
            ShapeGeom::Polygon { c, r, sides, rot_deg } => serde_json::json!({
                "kind": "polygon", "x": c.x, "y": c.y, "r": r, "sides": sides, "rotation_deg": rot_deg,
            }),
            ShapeGeom::Rect { c, w, h, rot_deg } => serde_json::json!({
                "kind": "rect", "x": c.x, "y": c.y, "w": w, "h": h, "rotation_deg": rot_deg,
            }),
        }
    }
}
