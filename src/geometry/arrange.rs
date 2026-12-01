//! 平面细分：把边界曲线切分成顶点与碎片，再沿"左侧最近出边"提取所有封闭区域（面）。
//!
//! 算法：
//! 1. 所有曲线两两求交（解析），并把其它曲线的端点投影到本曲线上作为切分点；
//! 2. 按参数切分，端点吸附进顶点表，几何相同的碎片去重；
//! 3. 每个碎片生成两条半边；每个顶点的出边按 (方向角, 曲率) 排序，
//!    面内一侧在半边的代数左侧，因此下一条半边 = 反向半边在排序中的前驱；
//! 4. 追踪得到所有面，丢弃画板外的面。

use std::collections::HashMap;
use std::f64::consts::{PI, TAU};

use super::curve::Curve;
use super::intersect::{intersect, point_on_curve};
use super::region;
use super::{Pt, Rect, SNAP, ANG_EPS};

/// 退化面的面积下限（文档单位²）。
const MIN_AREA: f64 = 1e-12;

/// 参与细分的一条边界路径：闭合（圆、多边形）或开放（辅助直线）。
#[derive(Clone, Debug)]
pub struct Boundary {
    pub curves: Vec<Curve>,
    pub closed: bool,
}

impl Boundary {
    pub fn closed(curves: Vec<Curve>) -> Self {
        Self {
            curves,
            closed: true,
        }
    }

    pub fn open(curves: Vec<Curve>) -> Self {
        Self {
            curves,
            closed: false,
        }
    }

    /// 整圆拆成两个半圆：单段闭合曲线既无法用 arc_to 绘制，也不利于半边结构。
    pub fn circle(c: Pt, r: f64) -> Self {
        Self::closed(vec![Curve::arc(c, r, 0.0, PI), Curve::arc(c, r, PI, PI)])
    }

    pub fn polygon(pts: &[Pt]) -> Self {
        let n = pts.len();
        Self::closed((0..n).map(|i| Curve::line(pts[i], pts[(i + 1) % n])).collect())
    }
}

/// 细分后的无向碎片，两端为顶点表索引。
#[derive(Clone, Debug, PartialEq)]
pub struct Piece {
    pub curve: Curve,
    pub v0: usize,
    pub v1: usize,
}

impl Piece {
    #[inline]
    fn start(&self, rev: bool) -> usize {
        if rev {
            self.v1
        } else {
            self.v0
        }
    }

    #[inline]
    fn end(&self, rev: bool) -> usize {
        if rev {
            self.v0
        } else {
            self.v1
        }
    }

    #[inline]
    pub fn curve(&self, rev: bool) -> Curve {
        if rev {
            self.curve.reverse()
        } else {
            self.curve
        }
    }
}

/// 半边：碎片的一个方向。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HalfEdge {
    pub piece: usize,
    pub reversed: bool,
}

/// 一个可选区域：边界半边序列（内部在代数左侧）及其派生属性。
#[derive(Clone, Debug, PartialEq)]
pub struct Face {
    /// 边界闭环：第一条是外边界（代数逆时针），其余是内洞（顺时针）。
    pub loops: Vec<Vec<HalfEdge>>,
    pub area: f64,
    pub bbox: Rect,
    /// 严格位于面内部的代表点。
    pub sample: Pt,
    /// 位图：第 k 位 = 位于第 k 条闭合边界内部。
    pub signature: Vec<u64>,
    /// 位图中 1 的个数。
    pub depth: usize,
}

/// 追踪得到的一个闭环：面的外边界或内洞。
#[derive(Default)]
struct Cycle {
    edges: Vec<HalfEdge>,
    curves: Vec<Curve>,
    /// 有向面积：外环为正，内洞为负。
    area: f64,
    bbox: Rect,
    sample: Option<Pt>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Arrangement {
    pub bounds: Rect,
    pub pieces: Vec<Piece>,
    pub faces: Vec<Face>,
    /// 闭合边界的原始曲线（签名判定用）。
    pub closed_paths: Vec<Vec<Curve>>,
}

impl Arrangement {
    pub fn build(bounds: Rect, boundaries: &[Boundary]) -> Arrangement {
        // 画板外框恒为第一条闭合边界（内部在左侧），保证所有面有界
        let mut paths: Vec<Boundary> = Vec::with_capacity(boundaries.len() + 1);
        paths.push(frame(bounds));
        paths.extend(boundaries.iter().cloned());
        let closed_paths: Vec<Vec<Curve>> = boundaries
            .iter()
            .filter(|b| b.closed)
            .map(|b| b.curves.clone())
            .collect();

        let curves: Vec<Curve> = paths.iter().flat_map(|b| b.curves.iter().copied()).collect();
        let n = curves.len();
        let mut splits: Vec<Vec<f64>> = vec![Vec::new(); n];

        for i in 0..n {
            for j in (i + 1)..n {
                for (ti, tj) in intersect(&curves[i], &curves[j]) {
                    push_interior(&mut splits[i], ti, &curves[i]);
                    push_interior(&mut splits[j], tj, &curves[j]);
                }
            }
            // 其它曲线的端点恰好落在本曲线上（如多边形顶点落在圆上）
            for j in 0..n {
                if i == j {
                    continue;
                }
                for p in [curves[j].start(), curves[j].end()] {
                    if let Some(t) = point_on_curve(p, &curves[i], SNAP) {
                        push_interior(&mut splits[i], t, &curves[i]);
                    }
                }
            }
        }

        // 切分 + 顶点吸附
        let mut verts: Vec<Pt> = Vec::new();
        let mut vmap = VertexMap::default();
        let mut pieces: Vec<Piece> = Vec::new();
        for (i, c) in curves.iter().enumerate() {
            let mut ts = std::mem::take(&mut splits[i]);
            ts.sort_by(|a, b| a.partial_cmp(b).unwrap());
            for part in split_curve(*c, &ts) {
                if part.length() < SNAP * 0.5 {
                    continue;
                }
                let v0 = vmap.get_or_insert(part.start(), &mut verts);
                let v1 = vmap.get_or_insert(part.end(), &mut verts);
                pieces.push(Piece {
                    curve: part,
                    v0,
                    v1,
                });
            }
        }

        // 几何相同的碎片只保留一份（重合的圆 / 共线线段）
        let mut seen: HashMap<(usize, usize, u8, i64, i64, i64), usize> = HashMap::new();
        let mut kept: Vec<Piece> = Vec::new();
        for p in pieces {
            if p.v0 == p.v1 {
                continue;
            }
            let mid = p.curve.point_at(0.5);
            let (kind, extra) = match p.curve {
                Curve::Line { .. } => (0u8, 0i64),
                Curve::Arc { r, .. } => (1u8, (r / SNAP).round() as i64),
            };
            let (lo, hi) = if p.v0 < p.v1 { (p.v0, p.v1) } else { (p.v1, p.v0) };
            let key = (
                lo,
                hi,
                kind,
                (mid.x / SNAP).round() as i64,
                (mid.y / SNAP).round() as i64,
                extra,
            );
            if seen.contains_key(&key) {
                continue;
            }
            seen.insert(key, kept.len());
            kept.push(p);
        }

        // 半边：id = piece·2 + reversed
        let np = kept.len();
        let mut outgoing: Vec<Vec<(AngOrd, usize)>> = vec![Vec::new(); verts.len()];
        for (pi, p) in kept.iter().enumerate() {
            for rev in [false, true] {
                let cv = p.curve(rev);
                let ord = AngOrd::new(cv.tangent_at(0.0).angle(), cv.curvature());
                outgoing[p.start(rev)].push((ord, pi * 2 + rev as usize));
            }
        }
        let mut pos = vec![0usize; np * 2];
        for list in outgoing.iter_mut() {
            sort_outgoing(list);
            for (k, &(_, he)) in list.iter().enumerate() {
                pos[he] = k;
            }
        }
        let mut next = vec![0usize; np * 2];
        for pi in 0..np {
            for rev in [false, true] {
                let he = pi * 2 + rev as usize;
                let twin = he ^ 1;
                let list = &outgoing[kept[pi].end(rev)];
                let k = pos[twin];
                next[he] = list[(k + list.len() - 1) % list.len()].1;
            }
        }

        // 追踪环：沿 next 走到闭合。每个环是一个面的外边界（有向面积为正）或内洞（为负）。
        let mut visited = vec![false; np * 2];
        let mut cycles: Vec<Cycle> = Vec::new();
        for he0 in 0..np * 2 {
            if visited[he0] {
                continue;
            }
            let mut cy = Cycle::default();
            let mut cur = he0;
            loop {
                visited[cur] = true;
                let e = HalfEdge {
                    piece: cur / 2,
                    reversed: cur % 2 == 1,
                };
                let cv = kept[e.piece].curve(e.reversed);
                cy.area += cv.green();
                let bb = cv.bbox();
                if cy.curves.is_empty() {
                    cy.bbox = bb;
                } else {
                    cy.bbox.union(bb);
                }
                cy.edges.push(e);
                cy.curves.push(cv);
                cur = next[cur];
                if cur == he0 || cy.edges.len() > np * 2 {
                    break;
                }
            }
            if cy.edges.len() > np * 2 {
                continue;
            }
            cy.area *= 0.5;
            if cy.area.abs() < MIN_AREA {
                continue;
            }
            cycles.push(cy);
        }

        // 代表点：外环在自身内部，内洞在自身外部（紧贴其左侧）；画板外的环一律丢弃
        let obstacles: Vec<Curve> = kept.iter().map(|p| p.curve).collect();
        let mut outers: Vec<Cycle> = Vec::new();
        let mut holes: Vec<Cycle> = Vec::new();
        for mut cy in cycles {
            let Some(sample) = region::face_sample(&cy.curves, cy.area > 0.0, bounds, &obstacles)
            else {
                continue;
            };
            cy.sample = Some(sample);
            if cy.area > 0.0 {
                outers.push(cy);
            } else {
                holes.push(cy);
            }
        }

        // 每个内洞挂到包含它的最小外环上；面 = 外环 − 内洞
        let mut face_of_outer: Vec<Option<usize>> = vec![None; outers.len()];
        for h in &holes {
            let hs = h.sample.unwrap();
            let parent = outers
                .iter()
                .enumerate()
                .filter(|(_, o)| o.bbox.contains(hs) && region::inside(o.curves.iter().copied(), hs))
                .min_by(|(_, a), (_, b)| a.area.total_cmp(&b.area))
                .map(|(oi, _)| oi);
            if let Some(oi) = parent {
                face_of_outer[oi].get_or_insert(oi);
            }
        }
        let mut faces: Vec<Face> = Vec::new();
        for (oi, outer) in outers.iter().enumerate() {
            let mut loops: Vec<Vec<HalfEdge>> = vec![outer.edges.clone()];
            let mut curves = outer.curves.clone();
            let mut bbox = outer.bbox;
            let mut area = outer.area;
            if face_of_outer[oi].is_some() {
                for h in holes.iter().filter(|h| {
                    let hs = h.sample.unwrap();
                    outers
                        .iter()
                        .enumerate()
                        .filter(|(_, o)| o.bbox.contains(hs) && region::inside(o.curves.iter().copied(), hs))
                        .min_by(|(_, a), (_, b)| a.area.total_cmp(&b.area))
                        .map(|(oj, _)| oj)
                        == Some(oi)
                }) {
                    loops.push(h.edges.clone());
                    curves.extend_from_slice(&h.curves);
                    bbox.union(h.bbox);
                    area -= h.area.abs();
                }
            }
            let Some(sample) =
                region::face_sample(&curves, true, bounds, &obstacles).or(outer.sample)
            else {
                continue;
            };
            let mut signature = vec![0u64; closed_paths.len().div_ceil(64)];
            let mut depth = 0usize;
            for (k, path) in closed_paths.iter().enumerate() {
                if region::inside(path.iter().copied(), sample) {
                    signature[k / 64] |= 1 << (k % 64);
                    depth += 1;
                }
            }
            faces.push(Face {
                loops,
                area,
                bbox,
                sample,
                signature,
                depth,
            });
        }

        Arrangement {
            bounds,
            pieces: kept,
            faces,
            closed_paths,
        }
    }
}

/// 画板外框，代数逆时针（内部在左侧）。
fn frame(b: Rect) -> Boundary {
    Boundary::polygon(&[
        Pt::new(b.x0, b.y0),
        Pt::new(b.x1, b.y0),
        Pt::new(b.x1, b.y1),
        Pt::new(b.x0, b.y1),
    ])
}

fn push_interior(list: &mut Vec<f64>, t: f64, c: &Curve) {
    let tol = SNAP / c.length();
    if t <= tol || t >= 1.0 - tol {
        return;
    }
    if list.iter().any(|&x| (x - t).abs() <= tol) {
        return;
    }
    list.push(t);
}

fn split_curve(c: Curve, ts: &[f64]) -> Vec<Curve> {
    let mut parts = Vec::new();
    if ts.is_empty() {
        parts.push(c);
    } else {
        let mut cur = c;
        let mut prev = 0.0;
        for &t in ts {
            let local = (t - prev) / (1.0 - prev);
            let (l, r) = cur.split_at(local);
            parts.push(l);
            cur = r;
            prev = t;
        }
        parts.push(cur);
    }
    let mut out = Vec::with_capacity(parts.len() + 1);
    for p in parts {
        if p.is_closed() {
            let (l, r) = p.split_at(0.5);
            out.push(l);
            out.push(r);
        } else {
            out.push(p);
        }
    }
    out
}

/// 顶点吸附：距离不超过 SNAP 的点视为同一顶点。
#[derive(Default)]
struct VertexMap {
    cells: HashMap<(i64, i64), Vec<usize>>,
}

impl VertexMap {
    fn get_or_insert(&mut self, p: Pt, verts: &mut Vec<Pt>) -> usize {
        let cell = |v: f64| (v / SNAP).floor() as i64;
        let (cx, cy) = (cell(p.x), cell(p.y));
        for dx in -1..=1 {
            for dy in -1..=1 {
                if let Some(list) = self.cells.get(&(cx + dx, cy + dy)) {
                    for &i in list {
                        if verts[i].dist(p) <= SNAP {
                            return i;
                        }
                    }
                }
            }
        }
        let id = verts.len();
        verts.push(p);
        self.cells.entry((cx, cy)).or_default().push(id);
        id
    }
}

/// 出边排序键：先按方向角，并列（相切）时按曲率——曲率大者实际方向更靠左，排在后面。
#[derive(Clone, Copy, Debug)]
pub(crate) struct AngOrd {
    angle: f64,
    curvature: f64,
}

impl AngOrd {
    fn new(angle: f64, curvature: f64) -> Self {
        Self { angle, curvature }
    }
}

/// 把某顶点的出边排成环形逆时针顺序。角度并列的相邻项按曲率升序；
/// 以最大角度间隙之后的位置作为起点，使跨 0/2π 的并列项也相邻。
fn sort_outgoing(list: &mut Vec<(AngOrd, usize)>) {
    if list.len() < 2 {
        return;
    }
    list.sort_by(|a, b| a.0.angle.partial_cmp(&b.0.angle).unwrap());
    let n = list.len();
    let mut best = 0;
    let mut best_gap = -1.0;
    for i in 0..n {
        let j = (i + 1) % n;
        let gap = if j == 0 {
            list[0].0.angle + TAU - list[i].0.angle
        } else {
            list[j].0.angle - list[i].0.angle
        };
        if gap > best_gap {
            best_gap = gap;
            best = j;
        }
    }
    list.rotate_left(best);
    // 旋转后角度只在回绕处跳变一次；用展开角做并列分组，避免把回绕处误判为并列
    let mut unwrapped = Vec::with_capacity(n);
    let mut base = 0.0;
    let mut prev = f64::NEG_INFINITY;
    for item in list.iter() {
        if item.0.angle < prev {
            base += TAU;
        }
        unwrapped.push(item.0.angle + base);
        prev = item.0.angle;
    }
    let mut i = 0;
    while i < n {
        let mut j = i + 1;
        while j < n && unwrapped[j] - unwrapped[i] < ANG_EPS {
            j += 1;
        }
        list[i..j].sort_by(|a, b| a.0.curvature.total_cmp(&b.0.curvature));
        i = j;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn board() -> Rect {
        Rect::from_xywh(0.0, 0.0, 1000.0, 1000.0)
    }

    fn c(x: f64, y: f64) -> Pt {
        Pt::new(x, y)
    }

    #[test]
    fn empty_board_has_one_face() {
        let a = Arrangement::build(board(), &[]);
        assert_eq!(a.faces.len(), 1);
        assert!((a.faces[0].area - 1e6).abs() < 1e-3);
        assert_eq!(a.pieces.len(), 4);
    }

    #[test]
    fn lone_circle_splits_board_in_two() {
        let a = Arrangement::build(board(), &[Boundary::circle(c(500.0, 500.0), 200.0)]);
        assert_eq!(a.faces.len(), 2, "inside + outside");
        let inside = a.faces.iter().find(|f| f.depth == 1).expect("inside face");
        assert!((inside.area - std::f64::consts::PI * 200.0 * 200.0).abs() < 1e-6 * 1e6);
        let total: f64 = a.faces.iter().map(|f| f.area).sum();
        assert!((total - 1e6).abs() < 1e-3, "faces tile the board: {total}");
    }

    #[test]
    fn two_overlapping_circles_yield_four_faces() {
        let bs = [
            Boundary::circle(c(400.0, 500.0), 200.0),
            Boundary::circle(c(600.0, 500.0), 200.0),
        ];
        let a = Arrangement::build(board(), &bs);
        assert_eq!(a.faces.len(), 4, "outside + left only + lens + right only");
        let total: f64 = a.faces.iter().map(|f| f.area).sum();
        assert!((total - 1e6).abs() < 1e-3, "faces tile the board: {total}");
        let lens: Vec<&Face> = a.faces.iter().filter(|f| f.depth == 2).collect();
        assert_eq!(lens.len(), 1);
        // 圆心距 200 = r，透镜面积 = 2r²·(θ − sinθcosθ)，θ = acos(d/2r) = 60°
        let th = (0.5_f64).acos();
        let expected = 2.0 * 200.0 * 200.0 * (th - th.sin() * th.cos());
        assert!((lens[0].area - expected).abs() < 1e-6 * expected, "{} vs {expected}", lens[0].area);
    }

    #[test]
    fn tangent_circles_do_not_merge() {
        let bs = [
            Boundary::circle(c(300.0, 500.0), 200.0),
            Boundary::circle(c(700.0, 500.0), 200.0),
        ];
        let a = Arrangement::build(board(), &bs);
        assert_eq!(a.faces.len(), 3, "outside + two discs");
        let total: f64 = a.faces.iter().map(|f| f.area).sum();
        assert!((total - 1e6).abs() < 1e-3, "faces tile the board: {total}");
    }

    #[test]
    fn circle_tangent_to_line_from_above() {
        // 直线 y=500，圆心 (500, 300) 半径 200：圆与直线相切于 (500, 500)。
        // 相切点并不把直线上方一分为二，上半区域减去圆盘仍是连通的（带一个洞的面）。
        let bs = [
            Boundary::open(vec![Curve::line(c(0.0, 500.0), c(1000.0, 500.0))]),
            Boundary::circle(c(500.0, 300.0), 200.0),
        ];
        let a = Arrangement::build(board(), &bs);
        assert_eq!(a.faces.len(), 3, "below + above-with-hole + inside");
        let total: f64 = a.faces.iter().map(|f| f.area).sum();
        assert!((total - 1e6).abs() < 1e-3, "faces tile the board: {total}");
        let inside = a.faces.iter().find(|f| f.depth == 1).unwrap();
        assert!((inside.area - PI * 200.0 * 200.0).abs() < 1e-3);
        let above = a.faces.iter().find(|f| f.sample.y < 500.0 && f.depth == 0).unwrap();
        assert!((above.area - (500_000.0 - PI * 200.0 * 200.0)).abs() < 1e-3);
    }

    #[test]
    fn line_through_circle_makes_four_pieces() {
        let bs = [
            Boundary::open(vec![Curve::line(c(0.0, 500.0), c(1000.0, 500.0))]),
            Boundary::circle(c(500.0, 500.0), 200.0),
        ];
        let a = Arrangement::build(board(), &bs);
        assert_eq!(a.faces.len(), 4, "top-out, top-in, bottom-in, bottom-out");
        let inside: Vec<&Face> = a.faces.iter().filter(|f| f.depth == 1).collect();
        assert_eq!(inside.len(), 2);
        for f in inside {
            assert!((f.area - std::f64::consts::PI * 200.0 * 200.0 / 2.0).abs() < 1e-3);
        }
    }

    #[test]
    fn duplicate_circle_is_deduplicated() {
        let bs = [
            Boundary::circle(c(500.0, 500.0), 200.0),
            Boundary::circle(c(500.0, 500.0), 200.0),
        ];
        let a = Arrangement::build(board(), &bs);
        assert_eq!(a.faces.len(), 2);
        let inside = a.faces.iter().find(|f| f.depth > 0).unwrap();
        assert_eq!(inside.depth, 2, "sample lies inside both copies");
    }

    #[test]
    fn polygon_vertex_on_circle_splits_it() {
        // 内接正方形：顶点恰在圆上
        let r = 200.0;
        let cx = 500.0;
        let cy = 500.0;
        let sq = Boundary::polygon(&[
            c(cx, cy - r),
            c(cx + r, cy),
            c(cx, cy + r),
            c(cx - r, cy),
        ]);
        let a = Arrangement::build(board(), &[Boundary::circle(c(cx, cy), r), sq]);
        // 外部、圆内方外（4 段弓形）、正方形内部
        assert_eq!(a.faces.len(), 6);
        let total: f64 = a.faces.iter().map(|f| f.area).sum();
        assert!((total - 1e6).abs() < 1e-3, "faces tile the board: {total}");
        let inner = a.faces.iter().find(|f| f.depth == 2).unwrap();
        assert!((inner.area - 2.0 * r * r).abs() < 1e-3, "square area");
    }

    #[test]
    fn pentagram_has_six_inner_faces() {
        // 五角星 {5/2}：自交多边形，内部被分成 6 块（5 个角 + 中心五边形），加外部共 7 个面
        let n = 5;
        let r = 400.0;
        let (cx, cy) = (500.0, 500.0);
        let pts: Vec<Pt> = (0..n)
            .map(|i| {
                let th = -PI / 2.0 + (2.0 * PI * 2.0 * i as f64) / n as f64;
                c(cx + r * th.cos(), cy + r * th.sin())
            })
            .collect();
        let a = Arrangement::build(board(), &[Boundary::polygon(&pts)]);
        assert_eq!(a.faces.len(), 7, "pentagram regions");
        let total: f64 = a.faces.iter().map(|f| f.area).sum();
        assert!((total - 1e6).abs() < 1e-3, "faces tile the board: {total}");
    }

    #[test]
    fn overlapping_circles_grid_tiles() {
        let bs = overlapping_circles(c(500.0, 500.0), 100.0, 3, 3);
        let a = Arrangement::build(board(), &bs);
        let total: f64 = a.faces.iter().map(|f| f.area).sum();
        assert!((total - 1e6).abs() < 1e-2, "faces tile the board: {total}");
        assert!(a.faces.len() > 20, "many faces, got {}", a.faces.len());
        // 每个面的代表点确实落在该面内
        for (i, f) in a.faces.iter().enumerate() {
            assert!(f.contains(&a.pieces, f.sample), "face {i} sample not inside");
            assert_eq!(a.face_at(f.sample), Some(i), "face {i} sample locates to itself");
        }
    }

    /// 重叠圆阵（生命之花式排布）：相邻圆心距 = 半径。
    pub fn overlapping_circles(center: Pt, r: f64, cols: usize, rows: usize) -> Vec<Boundary> {
        let mut bs = Vec::new();
        let dx = r;
        let dy = r * 3.0f64.sqrt() / 2.0;
        let x0 = center.x - (cols as f64 - 1.0) * dx / 2.0;
        let y0 = center.y - (rows as f64 - 1.0) * dy / 2.0;
        for row in 0..rows {
            for col in 0..cols {
                let x = x0 + col as f64 * dx + if row % 2 == 1 { dx / 2.0 } else { 0.0 };
                let y = y0 + row as f64 * dy;
                bs.push(Boundary::circle(c(x, y), r));
            }
        }
        bs
    }
}
