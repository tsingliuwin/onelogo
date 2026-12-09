//! 文档：画板、构建图形与区域填充；派生的平面细分（Arrangement）在图形变化时重算。

use crate::color::Rgb;
use crate::geometry::{similar, Arrangement, Boundary, Curve, Pt, Rect};
use crate::model::command::{Command, Outcome};
use crate::model::shapes::{Shape, ShapeId};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Artboard {
    pub w: f64,
    pub h: f64,
    /// None 表示透明背景。
    pub background: Option<Rgb>,
}

impl Default for Artboard {
    fn default() -> Self {
        Artboard {
            w: 1024.0,
            h: 1024.0,
            // logo 默认透明背景（导出无底色）；预览背景由画布控件负责
            background: None,
        }
    }
}

/// 一次填充：颜色与种子点。图形变化后按种子点重新落到新区域上。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Fill {
    pub color: Rgb,
    pub seed: Pt,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Document {
    pub artboard: Artboard,
    pub shapes: Vec<Shape>,
    #[serde(default)]
    pub fills: Vec<Fill>,
    /// 下一个图形 id；加载时由 `finalize` 重新计算，文件里可省略。
    #[serde(default)]
    next_id: u64,
    /// 派生：所有可见图形的平面细分。
    #[serde(skip, default = "empty_arrangement")]
    pub arrangement: Arc<Arrangement>,
    /// 派生：面 → 填充索引。
    #[serde(skip, default)]
    pub face_fill: Vec<Option<usize>>,
}

fn empty_arrangement() -> Arc<Arrangement> {
    Arc::new(Arrangement::build(Rect::default(), &[]))
}

impl Document {
    pub fn new(artboard: Artboard) -> Self {
        let mut doc = Document {
            artboard,
            shapes: Vec::new(),
            fills: Vec::new(),
            next_id: 1,
            arrangement: empty_arrangement(),
            face_fill: Vec::new(),
        };
        doc.recompute();
        doc
    }

    /// 反序列化之后调用，重建派生数据。
    pub fn finalize(&mut self) {
        self.next_id = self.shapes.iter().map(|s| s.id.0 + 1).max().unwrap_or(1);
        self.recompute();
    }

    pub fn bounds(&self) -> Rect {
        Rect::from_xywh(0.0, 0.0, self.artboard.w, self.artboard.h)
    }

    pub fn shape(&self, id: ShapeId) -> Option<&Shape> {
        self.shapes.iter().find(|s| s.id == id)
    }

    pub fn shape_mut(&mut self, id: ShapeId) -> Option<&mut Shape> {
        self.shapes.iter_mut().find(|s| s.id == id)
    }

    pub fn next_shape_id(&mut self) -> ShapeId {
        let id = ShapeId(self.next_id);
        self.next_id += 1;
        id
    }

    pub fn boundaries(&self) -> Vec<Boundary> {
        let b = self.bounds();
        self.shapes
            .iter()
            .filter(|s| s.visible)
            .filter_map(|s| s.geom.boundary(b))
            .collect()
    }

    /// 重算细分并让填充跟随区域：含种子点的新面继承颜色；被切开的新面
    /// 若代表点落在旧的已填充面内也继承。
    pub fn recompute(&mut self) {
        let bounds = self.bounds();
        let new_arr = Arc::new(Arrangement::build(bounds, &self.boundaries()));
        let old_arr = std::mem::replace(&mut self.arrangement, new_arr.clone());
        let old_face_fill = std::mem::take(&mut self.face_fill);

        let mut new_face_fill = vec![None; new_arr.faces.len()];
        for (fi, fill) in self.fills.iter().enumerate() {
            if let Some(face) = new_arr.face_at(fill.seed) {
                if new_face_fill[face].is_none() {
                    new_face_fill[face] = Some(fi);
                }
            }
        }
        for (face, f) in new_arr.faces.iter().enumerate() {
            if new_face_fill[face].is_some() {
                continue;
            }
            let inherited = old_arr
                .faces
                .iter()
                .enumerate()
                .find(|(_, of)| {
                    of.bbox.contains(f.sample) && of.contains(&old_arr.pieces, f.sample)
                })
                .and_then(|(oi, _)| old_face_fill.get(oi).copied().flatten())
                // 旧映射指向的填充必须还在（例如先清空填充再重算的场合就没有可继承的）
                .filter(|fi| *fi < self.fills.len());
            if let Some(fi) = inherited {
                let color = self.fills[fi].color;
                self.fills.push(Fill {
                    color,
                    seed: f.sample,
                });
                new_face_fill[face] = Some(self.fills.len() - 1);
            }
        }
        self.face_fill = new_face_fill;
    }

    /// 仅按种子点重建"面 → 填充"映射；多个填充落到同一面时只保留最早的一个。
    pub fn rebuild_face_fill(&mut self) {
        let mut map = vec![None; self.arrangement.faces.len()];
        let mut drop = Vec::new();
        for (fi, fill) in self.fills.iter().enumerate() {
            if let Some(face) = self.arrangement.face_at(fill.seed) {
                if map[face].is_some() {
                    drop.push(fi);
                } else {
                    map[face] = Some(fi);
                }
            }
        }
        for fi in drop.into_iter().rev() {
            self.fills.remove(fi);
            for slot in map.iter_mut().flatten() {
                if *slot > fi {
                    *slot -= 1;
                }
            }
        }
        self.face_fill = map;
    }

    /// 图形内部的填充种子点随图形一起变换（先变换种子，再改图形并重算）。
    fn transform_seeds_inside(&mut self, id: ShapeId, f: impl Fn(Pt) -> Pt) {
        let Some(s) = self.shape(id) else {
            return;
        };
        let b = self.bounds();
        let geom = s.geom;
        for fill in self.fills.iter_mut() {
            if geom.contains_p(b, fill.seed) {
                fill.seed = f(fill.seed);
            }
        }
    }

    pub fn face_at(&self, p: Pt) -> Option<usize> {
        self.arrangement.face_at(p)
    }

    pub fn fill_index_of_face(&self, face: usize) -> Option<usize> {
        self.face_fill.get(face).copied().flatten()
    }

    pub fn fill_color_of_face(&self, face: usize) -> Option<Rgb> {
        self.fill_index_of_face(face).map(|fi| self.fills[fi].color)
    }

    pub fn filled_face_count(&self) -> usize {
        self.face_fill.iter().filter(|f| f.is_some()).count()
    }

    fn remove_fill(&mut self, fi: usize) {
        self.fills.remove(fi);
        self.rebuild_face_fill();
    }

    /// 辅助线图层：每个可见图形的轮廓曲线。
    pub fn guide_paths(&self) -> Vec<Vec<Curve>> {
        let b = self.bounds();
        self.shapes
            .iter()
            .filter(|s| s.visible)
            .map(|s| s.geom.outlines(b))
            .filter(|v| !v.is_empty())
            .collect()
    }

    pub fn execute(&mut self, cmd: Command) -> Result<Outcome, String> {
        match cmd {
            Command::AddShape(g) => {
                let id = self.next_shape_id();
                self.shapes.push(Shape::new(id, g));
                self.recompute();
                Ok(Outcome::Shape(id))
            }
            Command::AddPattern(pat) => {
                let geoms = pat.generate(self.bounds());
                let mut ids = Vec::with_capacity(geoms.len());
                for g in geoms {
                    let id = self.next_shape_id();
                    self.shapes.push(Shape::new(id, g));
                    ids.push(id);
                }
                self.recompute();
                Ok(Outcome::Shapes(ids))
            }
            Command::Stamp(stamp) => {
                let mut ids = Vec::with_capacity(stamp.shapes.len());
                for g in stamp.shapes {
                    let id = self.next_shape_id();
                    self.shapes.push(Shape::new(id, g));
                    ids.push(id);
                }
                self.recompute();
                // 造型范围内的每个面都要处理：已有的构建线可能把造型切成几块，
                // 只认一个代表点会漏掉其中的某几块。按面的序号处理而不是按代表点定位：
                // 相切处会有面积为零的碎面，它的代表点落在边界上，按点定位会落到
                // 旁边的大面上（例如把整个背景填上色）。
                let targets: Vec<usize> = self
                    .arrangement
                    .faces
                    .iter()
                    .enumerate()
                    .filter(|(_, f)| f.area >= super::MIN_FACE_AREA && stamp.region.contains(f.sample))
                    .map(|(i, _)| i)
                    .collect();
                let mut filled = 0;
                for face in targets {
                    match stamp.color {
                        Some(color) => match self.face_fill[face] {
                            Some(fi) => {
                                if self.fills[fi].color != color {
                                    self.fills[fi].color = color;
                                    filled += 1;
                                }
                            }
                            None => {
                                self.fill_face(face, color);
                                filled += 1;
                            }
                        },
                        None => {
                            if let Some(fi) = self.face_fill[face] {
                                self.remove_fill(fi);
                                filled += 1;
                            }
                        }
                    }
                }
                if ids.is_empty() && filled == 0 {
                    Ok(Outcome::Noop)
                } else {
                    Ok(Outcome::Stamped { shapes: ids, filled })
                }
            }
            Command::RemoveShape(id) => {
                let n = self.shapes.len();
                self.shapes.retain(|s| s.id != id);
                if self.shapes.len() == n {
                    return Ok(Outcome::Noop);
                }
                self.recompute();
                Ok(Outcome::Changed)
            }
            Command::MoveShape(id, d) => {
                self.transform_seeds_inside(id, |p| p + d);
                self.edit_shape(id, |s| {
                    s.geom.translate(d.x, d.y);
                    true
                })
            }
            Command::RotateShape(id, deg) => {
                let center = self.shape(id).map(|s| s.geom.center());
                self.transform_seeds_inside(id, |p| rotate_about(p, center.unwrap_or(p), deg));
                self.edit_shape(id, |s| {
                    s.geom.rotate_deg(deg);
                    true
                })
            }
            Command::ScaleShape(id, k) => {
                let center = self.shape(id).map(|s| s.geom.center());
                self.transform_seeds_inside(id, |p| center.unwrap_or(p) + (p - center.unwrap_or(p)) * k);
                self.edit_shape(id, |s| {
                    s.geom.scale(k);
                    true
                })
            }
            Command::SetShapeVisible(id, visible) => self.edit_shape(id, |s| {
                if s.visible == visible {
                    false
                } else {
                    s.visible = visible;
                    true
                }
            }),
            Command::MirrorShapes { ids, horizontal } => {
                let c = self.bounds().center();
                let mut changed = false;
                for id in ids {
                    let Some(s) = self.shape(id) else {
                        return Err(format!("不存在 id={} 的图形", id.0));
                    };
                    let geom = s.geom;
                    let b = self.bounds();
                    for fill in self.fills.iter_mut() {
                        if geom.contains_p(b, fill.seed) {
                            fill.seed = if horizontal {
                                Pt::new(2.0 * c.x - fill.seed.x, fill.seed.y)
                            } else {
                                Pt::new(fill.seed.x, 2.0 * c.y - fill.seed.y)
                            };
                        }
                    }
                    changed |= self.edit_shape(id, |s| {
                        if horizontal {
                            s.geom.mirror_x(c.x);
                        } else {
                            s.geom.mirror_y(c.y);
                        }
                        true
                    })?
                    .changed();
                }
                if changed {
                    Ok(Outcome::Changed)
                } else {
                    Ok(Outcome::Noop)
                }
            }
            Command::TransformAll { factor, about, center } => {
                if !factor.is_finite() || factor <= 0.0 {
                    return Err("缩放系数必须是正数".into());
                }
                if factor == 1.0 && about == center {
                    return Ok(Outcome::Noop);
                }
                for s in &mut self.shapes {
                    let c = s.geom.center();
                    s.geom.scale(factor);
                    let target = center + (c - about) * factor;
                    s.geom.translate(target.x - c.x, target.y - c.y);
                }
                for fill in &mut self.fills {
                    fill.seed = center + (fill.seed - about) * factor;
                }
                // 整体相似变换后新旧面一一对应，填充只按种子点重新落位。不走 recompute 的
                // "继承"：那是为局部改动设计的，在这里会把颜色漏到碰巧落在旧填充上的区域。
                let arr = Arc::new(Arrangement::build(self.bounds(), &self.boundaries()));
                self.arrangement = arr;
                self.rebuild_face_fill();
                Ok(Outcome::Changed)
            }
            Command::ToggleFill { p, color } => {
                let face = self.face_or_err(p)?;
                if let Some(fi) = self.face_fill[face] {
                    self.remove_fill(fi);
                    return Ok(Outcome::Filled(false));
                }
                self.fill_face(face, color);
                Ok(Outcome::Filled(true))
            }
            Command::Unfill { p } => {
                let face = self.face_or_err(p)?;
                match self.face_fill[face] {
                    Some(fi) => {
                        self.remove_fill(fi);
                        Ok(Outcome::Changed)
                    }
                    None => Ok(Outcome::Noop),
                }
            }
            Command::SetFillColor { p, color } => {
                let face = self.face_or_err(p)?;
                match self.face_fill[face] {
                    Some(fi) => {
                        self.fills[fi].color = color;
                        Ok(Outcome::Changed)
                    }
                    None => {
                        self.fill_face(face, color);
                        Ok(Outcome::Filled(true))
                    }
                }
            }
            Command::FillSimilar { p, color } => {
                let face = self.face_or_err(p)?;
                let mut targets = similar::similar_faces(&self.arrangement, face);
                targets.push(face);
                let mut n = 0;
                for t in targets {
                    let current = self.face_fill[t].map(|fi| self.fills[fi].color);
                    match color {
                        // 已是目标色的面无需改动
                        Some(c) if current == Some(c) => {}
                        Some(c) => {
                            match self.face_fill[t] {
                                Some(fi) => self.fills[fi].color = c,
                                None => self.fill_face(t, c),
                            }
                            n += 1;
                        }
                        // color = None：取消填充；本来未填的面跳过
                        None => {
                            if let Some(fi) = self.face_fill[t] {
                                self.remove_fill(fi);
                                n += 1;
                            }
                        }
                    }
                }
                if n == 0 {
                    return Ok(Outcome::Noop);
                }
                Ok(Outcome::FilledFaces(n))
            }
            Command::SetBackground(bg) => {
                if self.artboard.background == bg {
                    return Ok(Outcome::Noop);
                }
                self.artboard.background = bg;
                Ok(Outcome::Changed)
            }
            Command::ClearFills => {
                if self.fills.is_empty() {
                    return Ok(Outcome::Noop);
                }
                self.fills.clear();
                self.rebuild_face_fill();
                Ok(Outcome::Changed)
            }
            Command::Clear => {
                if self.shapes.is_empty() && self.fills.is_empty() {
                    return Ok(Outcome::Noop);
                }
                self.shapes.clear();
                self.fills.clear();
                // 空画板只有一个区域，直接重建即可。不能走 recompute：它的"填充继承"
                // 会按清空之前的映射去取已经不存在的填充。
                let arr = Arc::new(Arrangement::build(self.bounds(), &[]));
                self.arrangement = arr;
                self.face_fill = vec![None; self.arrangement.faces.len()];
                Ok(Outcome::Changed)
            }
        }
    }

    fn edit_shape(
        &mut self,
        id: ShapeId,
        edit: impl FnOnce(&mut Shape) -> bool,
    ) -> Result<Outcome, String> {
        let Some(s) = self.shape_mut(id) else {
            return Err(format!("不存在 id={} 的图形", id.0));
        };
        let changed = edit(s);
        if changed {
            self.recompute();
            Ok(Outcome::Changed)
        } else {
            Ok(Outcome::Noop)
        }
    }

    fn face_or_err(&self, p: Pt) -> Result<usize, String> {
        self.face_at(p)
            .ok_or_else(|| format!("({:.0}, {:.0}) 不在画板内的任何区域上", p.x, p.y))
    }

    fn fill_face(&mut self, face: usize, color: Rgb) {
        let seed = self.arrangement.faces[face].sample;
        self.fills.push(Fill { color, seed });
        self.face_fill[face] = Some(self.fills.len() - 1);
    }
}

fn rotate_about(p: Pt, c: Pt, deg: f64) -> Pt {
    let th = deg.to_radians();
    let v = p - c;
    Pt::new(c.x + v.x * th.cos() - v.y * th.sin(), c.y + v.x * th.sin() + v.y * th.cos())
}
