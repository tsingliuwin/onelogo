use super::{Pt, Rect, Vc};
use std::f64::consts::{FRAC_PI_2, TAU};

/// 一段定向边界曲线。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Curve {
    Line { a: Pt, b: Pt },
    /// 圆弧：点(θ) = c + r·(cos θ, sin θ)，θ 从 start 起转过 sweep（可正可负，|sweep| ≤ 2π）。
    Arc { c: Pt, r: f64, start: f64, sweep: f64 },
}

/// 把任意角规约到 [0, 2π)。
#[inline]
pub fn norm_angle(a: f64) -> f64 {
    let r = a.rem_euclid(TAU);
    if r >= TAU {
        0.0
    } else {
        r
    }
}

impl Curve {
    pub fn line(a: Pt, b: Pt) -> Self {
        Curve::Line { a, b }
    }

    pub fn arc(c: Pt, r: f64, start: f64, sweep: f64) -> Self {
        Curve::Arc { c, r, start, sweep }
    }

    pub fn is_arc(&self) -> bool {
        matches!(self, Curve::Arc { .. })
    }

    /// 首尾重合的闭合单曲线（整圆）。
    pub fn is_closed(&self) -> bool {
        match *self {
            Curve::Line { a, b } => a == b,
            Curve::Arc { sweep, .. } => sweep.abs() >= TAU - 1e-12,
        }
    }

    pub fn start(&self) -> Pt {
        self.point_at(0.0)
    }

    pub fn end(&self) -> Pt {
        self.point_at(1.0)
    }

    pub fn point_at(&self, t: f64) -> Pt {
        match *self {
            Curve::Line { a, b } => a.lerp(b, t),
            Curve::Arc { c, r, start, sweep } => {
                let th = start + sweep * t;
                Pt::new(c.x + r * th.cos(), c.y + r * th.sin())
            }
        }
    }

    /// 起点处沿参数增大方向的单位切向量。
    pub fn tangent_at(&self, t: f64) -> Vc {
        match *self {
            Curve::Line { a, b } => a.to(b).norm(),
            Curve::Arc { sweep, start, .. } => {
                let th = start + sweep * t;
                let s = if sweep < 0.0 { -1.0 } else { 1.0 };
                Vc::new(-th.sin() * s, th.cos() * s)
            }
        }
    }

    /// 代数曲率：直线为 0；弧为 ±1/r（sweep > 0 为正，表示向代数左侧弯曲）。
    pub fn curvature(&self) -> f64 {
        match *self {
            Curve::Line { .. } => 0.0,
            Curve::Arc { r, sweep, .. } => {
                if sweep < 0.0 {
                    -1.0 / r
                } else {
                    1.0 / r
                }
            }
        }
    }

    pub fn length(&self) -> f64 {
        match *self {
            Curve::Line { a, b } => a.dist(b),
            Curve::Arc { r, sweep, .. } => r * sweep.abs(),
        }
    }

    pub fn reverse(&self) -> Curve {
        match *self {
            Curve::Line { a, b } => Curve::Line { a: b, b: a },
            Curve::Arc { c, r, start, sweep } => Curve::Arc {
                c,
                r,
                start: start + sweep,
                sweep: -sweep,
            },
        }
    }

    pub fn split_at(&self, t: f64) -> (Curve, Curve) {
        match *self {
            Curve::Line { a, b } => {
                let m = a.lerp(b, t);
                (Curve::line(a, m), Curve::line(m, b))
            }
            Curve::Arc { c, r, start, sweep } => {
                let s1 = sweep * t;
                (
                    Curve::arc(c, r, start, s1),
                    Curve::arc(c, r, start + s1, sweep - s1),
                )
            }
        }
    }

    pub fn bbox(&self) -> Rect {
        match *self {
            Curve::Line { a, b } => Rect::new(a, b),
            Curve::Arc { c, r, start, sweep } => {
                let mut rect = Rect::new(self.start(), self.end());
                let (lo, hi) = if sweep >= 0.0 {
                    (start, start + sweep)
                } else {
                    (start + sweep, start)
                };
                // 轴向极值只可能出现在 θ = k·π/2
                let k0 = (lo / FRAC_PI_2).floor() as i64;
                let k1 = (hi / FRAC_PI_2).ceil() as i64;
                for k in k0..=k1 {
                    let th = k as f64 * FRAC_PI_2;
                    if th >= lo && th <= hi {
                        rect.include(Pt::new(c.x + r * th.cos(), c.y + r * th.sin()));
                    }
                }
                rect
            }
        }
    }

    /// 圆弧角度 θ 是否落在区间内。
    pub fn angle_in_range(&self, th: f64) -> bool {
        match *self {
            Curve::Line { .. } => false,
            Curve::Arc { start, sweep, .. } => {
                let s = if sweep < 0.0 { -1.0 } else { 1.0 };
                let d = norm_angle((th - start) * s);
                d <= sweep.abs() + 1e-9 || d >= TAU - 1e-9
            }
        }
    }

    /// 圆弧上角度 θ 对应的参数 t ∈ [0, 1]。
    pub fn arc_param(&self, th: f64) -> f64 {
        match *self {
            Curve::Line { .. } => 0.0,
            Curve::Arc { start, sweep, .. } => {
                let s = if sweep < 0.0 { -1.0 } else { 1.0 };
                let total = sweep.abs();
                let mut d = norm_angle((th - start) * s);
                if d >= TAU - 1e-9 {
                    d = 0.0;
                }
                (d / total).clamp(0.0, 1.0)
            }
        }
    }

    /// 最近点参数及距离。
    pub fn closest(&self, p: Pt) -> (f64, f64) {
        match *self {
            Curve::Line { a, b } => {
                let d = a.to(b);
                let l2 = d.len2();
                let t = if l2 == 0.0 {
                    0.0
                } else {
                    ((p - a).dot(d) / l2).clamp(0.0, 1.0)
                };
                (t, p.dist(a.lerp(b, t)))
            }
            Curve::Arc { c, r, start, sweep } => {
                let v = p - c;
                let th = v.angle();
                let s = if sweep < 0.0 { -1.0 } else { 1.0 };
                let delta = norm_angle((th - start) * s);
                let total = sweep.abs();
                if delta <= total {
                    (delta / total, (v.len() - r).abs())
                } else {
                    let (t0, d0) = (0.0, p.dist(self.point_at(0.0)));
                    let (t1, d1) = (1.0, p.dist(self.point_at(1.0)));
                    if d0 <= d1 {
                        (t0, d0)
                    } else {
                        (t1, d1)
                    }
                }
            }
        }
    }

    pub fn dist(&self, p: Pt) -> f64 {
        self.closest(p).1
    }

    /// Green 公式项 x·dy − y·dx 沿曲线的积分（有向面积的 2 倍）。
    pub fn green(&self) -> f64 {
        match *self {
            Curve::Line { a, b } => a.x * b.y - a.y * b.x,
            Curve::Arc { c, r, start, sweep } => {
                let t1 = start + sweep;
                c.x * r * (t1.sin() - start.sin()) - c.y * r * (t1.cos() - start.cos()) + r * r * sweep
            }
        }
    }

    /// 弧的中点角度（去重键用；直线返回 None）。
    pub fn arc_mid_angle(&self) -> Option<f64> {
        match *self {
            Curve::Line { .. } => None,
            Curve::Arc { start, sweep, .. } => Some(norm_angle(start + sweep / 2.0)),
        }
    }
}

