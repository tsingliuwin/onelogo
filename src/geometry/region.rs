//! 区域（面）的几何查询：点定位、内部代表点、边界距离。

use std::f64::consts::SQRT_2;

use super::arrange::{Arrangement, Face, HalfEdge, Piece};
use super::curve::Curve;
use super::{Pt, Rect, Vc, SNAP};

/// 射线法固定方向：斜率 √2−1 为无理数，几乎不会恰好穿过顶点。
fn ray_dir() -> Vc {
    Vc::new(1.0, SQRT_2 - 1.0).norm()
}

/// 从 p 出发、沿固定方向的射线与曲线的交点数（奇数表示 p 在这些曲线围成的区域内）。
pub fn crossings(curves: impl IntoIterator<Item = Curve>, p: Pt) -> usize {
    let d = ray_dir();
    let mut n = 0;
    for c in curves {
        match c {
            Curve::Line { a, b } => {
                // p + s·d = a + t·(b − a)
                let e = a.to(b);
                let den = d.cross(e);
                if den.abs() <= 1e-12 * e.len() {
                    continue;
                }
                let w = a - p;
                let s = w.cross(e) / den;
                let t = w.cross(d) / den;
                if s > 0.0 && t >= 0.0 && t < 1.0 {
                    n += 1;
                }
            }
            cv @ Curve::Arc { c, r, .. } => {
                let f = p - c;
                let b = 2.0 * f.dot(d);
                let cc = f.dot(f) - r * r;
                let disc = b * b - 4.0 * cc;
                if disc < 0.0 {
                    continue;
                }
                let h = disc.sqrt();
                for s in [(-b - h) / 2.0, (-b + h) / 2.0] {
                    if s > 0.0 {
                        let th = (p + d * s - c).angle();
                        if cv.angle_in_range(th) {
                            n += 1;
                        }
                    }
                }
            }
        }
    }
    n
}

pub fn inside(curves: impl IntoIterator<Item = Curve>, p: Pt) -> bool {
    crossings(curves, p) % 2 == 1
}

/// 在环的左侧区域找一个代表点：取最长边上的若干点，沿左法线以递减步长探测。
/// `want_inside` 为 true 时候选点须位于环围成的区域内（外环），为 false 时须位于其外
/// （内洞，其所属面紧贴环的左侧）。候选点还须在画板内，且从边到候选点的线段不穿过
/// 任何其它碎片——保证取到的点属于紧邻该边的那一面。
pub fn face_sample(
    curves: &[Curve],
    want_inside: bool,
    bounds: Rect,
    obstacles: &[Curve],
) -> Option<Pt> {
    let c = curves
        .iter()
        .max_by(|a, b| a.length().partial_cmp(&b.length()).unwrap())?;
    let mut eps = c.length() / if want_inside { 4.0 } else { 8.0 };
    while eps > SNAP * 4.0 {
        for frac in [0.5, 0.25, 0.75, 0.1, 0.9] {
            let m = c.point_at(frac);
            let p = m + c.tangent_at(frac).perp() * eps;
            if !bounds.contains(p) {
                continue;
            }
            let clear = curves
                .iter()
                .map(|k| k.dist(p))
                .fold(f64::INFINITY, f64::min);
            if clear <= SNAP * 2.0 || inside(curves.iter().copied(), p) != want_inside {
                continue;
            }
            if blocked(m, p, obstacles) {
                continue;
            }
            return Some(p);
        }
        eps *= 0.5;
    }
    None
}

/// 线段 m→p 是否在中间某处碰到 obstacles 里的曲线（起点处的接触不算）。
fn blocked(m: Pt, p: Pt, obstacles: &[Curve]) -> bool {
    let seg = Curve::line(m, p);
    let tol = SNAP / seg.length();
    obstacles.iter().any(|o| {
        super::intersect::intersect(&seg, o)
            .iter()
            .any(|&(s, _)| s > tol && s < 1.0 - tol)
    })
}

impl Face {
    /// 面的有向边界曲线（内部在代数左侧），外环在前、内洞在后。
    pub fn curves<'a>(&'a self, pieces: &'a [Piece]) -> impl Iterator<Item = Curve> + 'a {
        self.half_edges()
            .map(move |e| pieces[e.piece].curve(e.reversed))
    }

    pub fn half_edges(&self) -> impl Iterator<Item = HalfEdge> + '_ {
        self.loops.iter().flatten().copied()
    }

    /// 边界曲线段总数。
    pub fn edge_count(&self) -> usize {
        self.loops.iter().map(|l| l.len()).sum()
    }

    pub fn contains(&self, pieces: &[Piece], p: Pt) -> bool {
        self.bbox.contains(p) && inside(self.curves(pieces), p)
    }

    /// 点到面边界的最小距离（文档单位）。
    pub fn boundary_dist(&self, pieces: &[Piece], p: Pt) -> f64 {
        self.curves(pieces)
            .map(|c| c.dist(p))
            .fold(f64::INFINITY, f64::min)
    }
}

impl Arrangement {
    /// 点定位：包含 p 的面。
    pub fn face_at(&self, p: Pt) -> Option<usize> {
        if !self.bounds.contains(p) {
            return None;
        }
        self.faces
            .iter()
            .position(|f| f.bbox.contains(p) && f.contains(&self.pieces, p))
    }

    /// p 是否位于第 k 条闭合边界内部。
    pub fn inside_boundary(&self, k: usize, p: Pt) -> bool {
        inside(self.closed_paths[k].iter().copied(), p)
    }

    /// 所有面的面积之和（应等于画板面积）。
    pub fn total_area(&self) -> f64 {
        self.faces.iter().map(|f| f.area).sum()
    }
}
