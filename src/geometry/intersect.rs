//! 曲线两两求交（全部解析解）与"点落在曲线上"检测。
//!
//! 相交返回双方参数 (t_a, t_b)，含相切单点；重合曲线（同心同半径圆、共线线段）
//! 以对方端点作为切分点。参数越界与去重由调用方按各自曲线处理。

use super::curve::Curve;
use super::{Pt, Vc, SNAP};

/// 两个交点靠得比这还近（相对于涉及的半径之和）时按相切处理，只算一个切点。
/// 图形经过缩放、旋转之后坐标带着约 1e-13 的舍入误差，本来相切的两条曲线会"相交"出
/// 两个相距 1e-5 上下的点：照单全收会多出肉眼看不见的碎片，还会让同一个造型在整体
/// 变换前后的面数不一样（例如 fit_design 之后端头的半圆并进背景）。
const TANGENT: f64 = 1e-6;

pub fn intersect(a: &Curve, b: &Curve) -> Vec<(f64, f64)> {
    match (a, b) {
        (Curve::Line { .. }, Curve::Line { .. }) => line_line(a, b),
        (Curve::Line { .. }, Curve::Arc { .. }) => line_arc(a, b),
        (Curve::Arc { .. }, Curve::Line { .. }) => {
            line_arc(b, a).into_iter().map(|(t, u)| (u, t)).collect()
        }
        (Curve::Arc { .. }, Curve::Arc { .. }) => arc_arc(a, b),
    }
}

fn line_line(a: &Curve, b: &Curve) -> Vec<(f64, f64)> {
    let (Curve::Line { a: a0, b: a1 }, Curve::Line { a: b0, b: b1 }) = (*a, *b) else {
        unreachable!()
    };
    let d1 = a0.to(a1);
    let d2 = b0.to(b1);
    let l1 = d1.len();
    let l2 = d2.len();
    if l1 < SNAP || l2 < SNAP {
        return vec![];
    }
    let den = d1.cross(d2);
    if den.abs() > 1e-12 * l1 * l2 {
        // a0 + t·d1 = b0 + u·d2
        let w = b0 - a0;
        let t = w.cross(d2) / den;
        let u = w.cross(d1) / den;
        let (tt, ut) = (SNAP / l1, SNAP / l2);
        if t >= -tt && t <= 1.0 + tt && u >= -ut && u <= 1.0 + ut {
            vec![(t.clamp(0.0, 1.0), u.clamp(0.0, 1.0))]
        } else {
            vec![]
        }
    } else {
        // 平行：共线则互相以对方端点切分
        let off = (b0 - a0).cross(d1) / l1;
        if off.abs() > SNAP {
            return vec![];
        }
        let proj = |p: Pt, o: Pt, d: Vc| (p - o).dot(d) / d.len2();
        vec![
            (proj(b0, a0, d1), 0.0),
            (proj(b1, a0, d1), 1.0),
            (0.0, proj(a0, b0, d2)),
            (1.0, proj(a1, b0, d2)),
        ]
    }
}

fn line_arc(l: &Curve, s: &Curve) -> Vec<(f64, f64)> {
    let Curve::Line { a, b } = *l else {
        unreachable!()
    };
    let Curve::Arc { c, r, .. } = *s else {
        unreachable!()
    };
    let d = a.to(b);
    let len = d.len();
    if len < SNAP {
        return vec![];
    }
    let f = a - c;
    let qa = d.dot(d);
    let qb = 2.0 * f.dot(d);
    let qc = f.dot(f) - r * r;
    let disc = qb * qb - 4.0 * qa * qc;
    let tc = -qb / (2.0 * qa);
    let mut ts: Vec<f64> = Vec::new();
    if disc >= 0.0 {
        // 两个交点沿直线相距 2h·len
        let h = disc.sqrt() / (2.0 * qa);
        if h * len <= TANGENT * 2.0 * r {
            // 挨得极近：本来就是相切，只是坐标带着舍入误差，按一个切点处理
            ts.push(tc);
        } else {
            ts.push(tc - h);
            ts.push(tc + h);
        }
    } else {
        // 判别式略小于零：最近点贴着圆周则视为相切
        if tc > 0.0 && tc < 1.0 {
            let pc = a + d * tc;
            if (pc.dist(c) - r).abs() <= SNAP {
                ts.push(tc);
            }
        }
    }
    let tt = SNAP / len;
    ts.into_iter()
        .filter_map(|t| {
            if t < -tt || t > 1.0 + tt {
                return None;
            }
            let t = t.clamp(0.0, 1.0);
            let p = a.lerp(b, t);
            let th = (p - c).angle();
            if s.angle_in_range(th) {
                Some((t, s.arc_param(th)))
            } else {
                None
            }
        })
        .collect()
}

fn arc_arc(a: &Curve, b: &Curve) -> Vec<(f64, f64)> {
    let (Curve::Arc { c: c1, r: r1, .. }, Curve::Arc { c: c2, r: r2, .. }) = (*a, *b) else {
        unreachable!()
    };
    let dv = c1.to(c2);
    let d = dv.len();
    if d <= SNAP {
        if (r1 - r2).abs() > SNAP {
            return vec![];
        }
        // 同一个圆：互相以对方端点切分
        let mut v = Vec::new();
        for t in [0.0, 1.0] {
            let th = (b.point_at(t) - c1).angle();
            v.push((a.arc_param(th), t));
        }
        for t in [0.0, 1.0] {
            let th = (a.point_at(t) - c2).angle();
            v.push((t, b.arc_param(th)));
        }
        return v;
    }
    if d > r1 + r2 + SNAP || d < (r1 - r2).abs() - SNAP {
        return vec![];
    }
    let aa = (d * d + r1 * r1 - r2 * r2) / (2.0 * d);
    let h2 = r1 * r1 - aa * aa;
    let h = h2.max(0.0).sqrt();
    let u = dv * (1.0 / d);
    let mid = c1 + u * aa;
    let perp = u.perp();
    let mut out = Vec::new();
    // 两个交点挨得极近：本来就是相切，只是坐标带着舍入误差，按一个切点处理
    let signs: &[f64] = if h <= TANGENT * (r1 + r2) { &[0.0] } else { &[1.0, -1.0] };
    for sgn in signs {
        let p = mid + perp * (sgn * h);
        let th1 = (p - c1).angle();
        let th2 = (p - c2).angle();
        if a.angle_in_range(th1) && b.angle_in_range(th2) {
            out.push((a.arc_param(th1), b.arc_param(th2)));
        }
    }
    out
}

/// 点 p 是否落在曲线内部一段（距曲线 ≤ tol，且不在端点处），返回切分参数。
pub fn point_on_curve(p: Pt, c: &Curve, tol: f64) -> Option<f64> {
    let (t, d) = c.closest(p);
    if d <= tol && t > 1e-12 && t < 1.0 - 1e-12 {
        Some(t)
    } else {
        None
    }
}
