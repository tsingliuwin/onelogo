//! 纯几何核心：构建图形的边界 → 平面细分（arrangement）→ 可点选的区域（面）。
//!
//! 不依赖任何 UI 库。坐标为文档坐标：原点在画板左上，x 向右，y 向下。
//! 文中"左侧 / 逆时针"均指代数意义（叉积符号），与屏幕上的视觉方向相反不影响算法。

pub mod arrange;
pub mod curve;
pub mod intersect;
pub mod region;
pub mod similar;

pub use arrange::{Arrangement, Boundary, Face, HalfEdge, Piece};
pub use curve::Curve;

use serde::{Deserialize, Serialize};
use std::ops::{Add, Mul, Neg, Sub};

/// 距离容差（文档单位；画板约 1000 单位，远小于任何可见细节）。
pub const SNAP: f64 = 1e-7;
/// 方向角并列判定容差（弧度）。相切处两个交点已由求交合并成一个切点，两条出边的方向
/// 在数值上完全相同，这里只需要很小的容差。
pub const ANG_EPS: f64 = 1e-9;

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Pt {
    pub x: f64,
    pub y: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Vc {
    pub x: f64,
    pub y: f64,
}

impl Pt {
    pub const fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }

    pub fn to(self, o: Pt) -> Vc {
        Vc {
            x: o.x - self.x,
            y: o.y - self.y,
        }
    }

    pub fn dist(self, o: Pt) -> f64 {
        self.to(o).len()
    }

    pub fn dist2(self, o: Pt) -> f64 {
        self.to(o).len2()
    }

    pub fn lerp(self, o: Pt, t: f64) -> Pt {
        Pt::new(self.x + (o.x - self.x) * t, self.y + (o.y - self.y) * t)
    }
}

impl Add<Vc> for Pt {
    type Output = Pt;
    fn add(self, v: Vc) -> Pt {
        Pt::new(self.x + v.x, self.y + v.y)
    }
}

impl Sub<Vc> for Pt {
    type Output = Pt;
    fn sub(self, v: Vc) -> Pt {
        Pt::new(self.x - v.x, self.y - v.y)
    }
}

impl Sub for Pt {
    type Output = Vc;
    fn sub(self, o: Pt) -> Vc {
        Vc::new(self.x - o.x, self.y - o.y)
    }
}

impl Vc {
    pub const fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }

    pub fn dot(self, o: Vc) -> f64 {
        self.x * o.x + self.y * o.y
    }

    /// 代数叉积：正表示 o 在 self 的逆时针方向。
    pub fn cross(self, o: Vc) -> f64 {
        self.x * o.y - self.y * o.x
    }

    pub fn len2(self) -> f64 {
        self.dot(self)
    }

    pub fn len(self) -> f64 {
        self.len2().sqrt()
    }

    pub fn norm(self) -> Vc {
        let l = self.len();
        if l == 0.0 {
            Vc::default()
        } else {
            Vc::new(self.x / l, self.y / l)
        }
    }

    /// 代数左侧法向（逆时针旋转 90°）。
    pub fn perp(self) -> Vc {
        Vc::new(-self.y, self.x)
    }

    /// 极角，范围 [0, 2π)。
    pub fn angle(self) -> f64 {
        curve::norm_angle(self.y.atan2(self.x))
    }
}

impl Mul<f64> for Vc {
    type Output = Vc;
    fn mul(self, s: f64) -> Vc {
        Vc::new(self.x * s, self.y * s)
    }
}

impl Neg for Vc {
    type Output = Vc;
    fn neg(self) -> Vc {
        Vc::new(-self.x, -self.y)
    }
}

impl Add for Vc {
    type Output = Vc;
    fn add(self, o: Vc) -> Vc {
        Vc::new(self.x + o.x, self.y + o.y)
    }
}

impl Sub for Vc {
    type Output = Vc;
    fn sub(self, o: Vc) -> Vc {
        Vc::new(self.x - o.x, self.y - o.y)
    }
}

/// 轴对齐包围盒，规范化后 x0 ≤ x1、y0 ≤ y1。
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Rect {
    pub x0: f64,
    pub y0: f64,
    pub x1: f64,
    pub y1: f64,
}

impl Rect {
    pub fn new(a: Pt, b: Pt) -> Rect {
        Rect {
            x0: a.x.min(b.x),
            y0: a.y.min(b.y),
            x1: a.x.max(b.x),
            y1: a.y.max(b.y),
        }
    }

    pub fn from_xywh(x: f64, y: f64, w: f64, h: f64) -> Rect {
        Rect {
            x0: x,
            y0: y,
            x1: x + w,
            y1: y + h,
        }
    }

    pub fn include(&mut self, p: Pt) {
        self.x0 = self.x0.min(p.x);
        self.y0 = self.y0.min(p.y);
        self.x1 = self.x1.max(p.x);
        self.y1 = self.y1.max(p.y);
    }

    pub fn union(&mut self, o: Rect) {
        self.include(Pt::new(o.x0, o.y0));
        self.include(Pt::new(o.x1, o.y1));
    }

    pub fn width(&self) -> f64 {
        self.x1 - self.x0
    }

    pub fn height(&self) -> f64 {
        self.y1 - self.y0
    }

    pub fn center(&self) -> Pt {
        Pt::new((self.x0 + self.x1) / 2.0, (self.y0 + self.y1) / 2.0)
    }

    pub fn contains(&self, p: Pt) -> bool {
        p.x >= self.x0 && p.x <= self.x1 && p.y >= self.y0 && p.y <= self.y1
    }

    /// 与另一包围盒是否有重叠面积（仅相接不算）。
    pub fn overlaps(&self, o: Rect) -> bool {
        self.x0 < o.x1 && o.x0 < self.x1 && self.y0 < o.y1 && o.y0 < self.y1
    }

    pub fn expanded(&self, m: f64) -> Rect {
        Rect {
            x0: self.x0 - m,
            y0: self.y0 - m,
            x1: self.x1 + m,
            y1: self.y1 + m,
        }
    }

    /// 用 Liang–Barsky 算法把线段裁剪到矩形内；完全在外返回 None。
    pub fn clip_segment(&self, a: Pt, b: Pt) -> Option<(Pt, Pt)> {
        let d = b - a;
        let mut t0 = 0.0f64;
        let mut t1 = 1.0f64;
        let mut clip = |p: f64, q: f64| -> bool {
            if p == 0.0 {
                q >= 0.0
            } else {
                let r = q / p;
                if p < 0.0 {
                    if r > t1 {
                        false
                    } else {
                        t0 = t0.max(r);
                        true
                    }
                } else if r < t0 {
                    false
                } else {
                    t1 = t1.min(r);
                    true
                }
            }
        };
        let inside = clip(-d.x, a.x - self.x0)
            && clip(d.x, self.x1 - a.x)
            && clip(-d.y, a.y - self.y0)
            && clip(d.y, self.y1 - a.y);
        if !inside {
            return None;
        }
        Some((a.lerp(b, t0), a.lerp(b, t1)))
    }
}
