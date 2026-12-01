//! 相似区域：找出与给定面几何相似的其它面（构图图案中的对称副本）。

use super::arrange::{Arrangement, Face, Piece};

/// 面的几何指纹。
#[derive(Clone, Debug, PartialEq)]
pub struct Profile {
    pub edges: usize,
    pub arcs: usize,
    pub depth: usize,
    pub area: f64,
    /// 各边长度升序。
    pub lengths: Vec<f64>,
}

impl Profile {
    pub fn of(face: &Face, pieces: &[Piece]) -> Profile {
        let mut arcs = 0;
        let mut lengths = Vec::with_capacity(face.edge_count());
        for c in face.curves(pieces) {
            if c.is_arc() {
                arcs += 1;
            }
            lengths.push(c.length());
        }
        lengths.sort_by(|a, b| a.partial_cmp(b).unwrap());
        Profile {
            edges: face.edge_count(),
            arcs,
            depth: face.depth,
            area: face.area,
            lengths,
        }
    }

    /// 边数、弧边数、所在深度相同，面积相差 ≤ 1%，各边长度相差 ≤ 2%。
    pub fn matches(&self, o: &Profile) -> bool {
        if self.edges != o.edges || self.arcs != o.arcs || self.depth != o.depth {
            return false;
        }
        if (self.area - o.area).abs() > 0.01 * self.area.max(o.area) {
            return false;
        }
        self.lengths
            .iter()
            .zip(&o.lengths)
            .all(|(a, b)| (a - b).abs() <= 0.02 * a.max(*b))
    }
}

/// 与第 idx 个面相似（含对称副本）的其它面。
pub fn similar_faces(arr: &Arrangement, idx: usize) -> Vec<usize> {
    let target = Profile::of(&arr.faces[idx], &arr.pieces);
    (0..arr.faces.len())
        .filter(|&i| i != idx && target.matches(&Profile::of(&arr.faces[i], &arr.pieces)))
        .collect()
}
