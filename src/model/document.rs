//! 文档：画板、构建图形与区域填充；派生的平面细分（Arrangement）在图形变化时重算。

use crate::color::Rgb;
use crate::geometry::{similar, Arrangement, Boundary, Curve, Pt, Rect, Vc};
use crate::model::command::{Command, Outcome};
use crate::model::shapes::{Shape, ShapeGeom, ShapeId};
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
    /// 当前这次图形变换（种子点被它带着移动）。重算时把面按它还原回去再比较，用来区分
    /// 「区域跟着图形变了」和「颜色漏到了别的区域」。只在紧随其后的重算里使用，不存盘。
    #[serde(skip)]
    seed_undo: Option<SeedMove>,
    /// 最近一次重算里取消掉的填色：它所在的区域并进了旁边原本不是这种颜色的区域。
    /// 工具执行后读走并写进结果，让模型当场知道。不存盘。
    #[serde(skip)]
    pub lost_fills: Vec<Fill>,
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
            seed_undo: None,
            lost_fills: Vec::new(),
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

    /// 重算细分并让填充跟随区域。种子点所在的面保留颜色，前提是这个面基本上还是原来的
    /// 那块颜色；图形被移动、缩放、旋转时，把面按相反的变换还原回去再比较。没有种子点
    /// 的新面，原来几乎整块都是同一种填色时才继承（见 [`inherited_color`]）。
    pub fn recompute(&mut self) {
        let bounds = self.bounds();
        let new_arr = Arc::new(Arrangement::build(bounds, &self.boundaries()));
        let old_arr = std::mem::replace(&mut self.arrangement, new_arr.clone());
        let old_face_fill = std::mem::take(&mut self.face_fill);
        let undo = self.seed_undo.take();

        let mut fills: Vec<Fill> = Vec::new();
        let mut lost: Vec<Fill> = Vec::new();
        let mut new_face_fill = vec![None; new_arr.faces.len()];
        for fill in self.fills.iter() {
            let Some(face) = new_arr.face_at(fill.seed) else { continue };
            if new_face_fill[face].is_some() {
                continue;
            }
            let f = &new_arr.faces[face];
            let before = old_arr.face_at(fill.seed);
            // 面没有变（面积和代表点都相同），而且原来就是这种颜色：不必取样。
            // 旧的细分里没有这个位置（例如刚读入的项目文件还没有细分）：无从比较，照常保留。
            let unchanged = before.is_none_or(|o| {
                let old = &old_arr.faces[o];
                let same_face =
                    (f.area - old.area).abs() <= 1e-6 * f.area.max(1.0) && f.sample == old.sample;
                let same_fill = old_face_fill
                    .get(o)
                    .copied()
                    .flatten()
                    .is_some_and(|fi| fi < self.fills.len() && self.fills[fi].color == fill.color);
                same_face && same_fill
            });
            if !unchanged && !seed_keeps_colour(&new_arr, face, &old_arr, &old_face_fill, &self.fills, fill.color, undo) {
                lost.push(fill.clone());
                continue;
            }
            new_face_fill[face] = Some(fills.len());
            fills.push(fill.clone());
        }
        for (face, f) in new_arr.faces.iter().enumerate() {
            if new_face_fill[face].is_some() {
                continue;
            }
            if let Some(color) = inherited_color(&new_arr, face, &old_arr, &old_face_fill, &self.fills) {
                new_face_fill[face] = Some(fills.len());
                fills.push(Fill { color, seed: f.sample });
            }
        }
        self.fills = fills;
        self.face_fill = new_face_fill;
        self.lost_fills = lost;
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
    fn transform_seeds_inside(&mut self, id: ShapeId, m: SeedMove) {
        let Some(s) = self.shape(id) else {
            return;
        };
        let b = self.bounds();
        let geom = s.geom;
        self.seed_undo = Some(m);
        for fill in self.fills.iter_mut() {
            if geom.contains_p(b, fill.seed) {
                fill.seed = m.apply(fill.seed);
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
                // 它两侧的区域会合并；合并出来的面只有基本上还是原来那块颜色时才保留填色
                self.recompute();
                Ok(Outcome::Changed)
            }
            Command::MoveShape(id, d) => {
                self.transform_seeds_inside(id, SeedMove::Shift(d));
                self.edit_shape(id, |s| {
                    s.geom.translate(d.x, d.y);
                    true
                })
            }
            Command::RotateShape(id, deg) => {
                if let Some(c) = self.shape(id).map(|s| s.geom.center()) {
                    self.transform_seeds_inside(id, SeedMove::Turn { c, deg });
                }
                self.edit_shape(id, |s| {
                    s.geom.rotate_deg(deg);
                    true
                })
            }
            Command::ScaleShape(id, k) => {
                if let Some(c) = self.shape(id).map(|s| s.geom.center()) {
                    self.transform_seeds_inside(id, SeedMove::Zoom { c, k });
                }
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
                    if self.shape(id).is_none() {
                        return Err(format!("不存在 id={} 的图形", id.0));
                    }
                    self.transform_seeds_inside(id, SeedMove::Flip { horizontal, axis: if horizontal { c.x } else { c.y } });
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
            Command::TrimFills(id) => {
                let n = self.trim_fills(id)?;
                Ok(if n == 0 { Outcome::Noop } else { Outcome::FilledFaces(n) })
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
            self.seed_undo = None;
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

    /// 沿闭合图形 `id` 的轮廓裁剪填色，返回取消的块数。
    ///
    /// 这个图形的轮廓把原来已填色的区域切成了几块：轮廓之外的块取消填色，轮廓之内的保持
    /// 不变。没有被它切到的区域（整个在轮廓外面、或者整个在里面）不受影响。
    /// 做法是和"去掉这个图形时的细分"比较：一块的面积比它所属的整个面小，就是被切出来的。
    fn trim_fills(&mut self, id: ShapeId) -> Result<usize, String> {
        let Some(shape) = self.shape(id).filter(|s| s.visible) else {
            return Err(format!("不存在 id={} 的图形", id.0));
        };
        if matches!(shape.geom, ShapeGeom::Line { .. }) {
            return Err("只能沿闭合图形（圆、多边形、矩形）的轮廓裁剪".into());
        }
        let geom = shape.geom;
        let b = self.bounds();
        let others: Vec<Boundary> = self
            .shapes
            .iter()
            .filter(|s| s.visible && s.id != id)
            .filter_map(|s| s.geom.boundary(b))
            .collect();
        let without = Arrangement::build(b, &others);
        let mut remove: Vec<usize> = Vec::new();
        for (face, f) in self.arrangement.faces.iter().enumerate() {
            let Some(fi) = self.face_fill[face] else { continue };
            // 轮廓之内的块保持不变
            if geom.contains_p(b, f.sample) {
                continue;
            }
            // 去掉这个图形时它属于一个更大的面：这一块是被轮廓切出来的
            let cut = without
                .face_at(f.sample)
                .is_some_and(|o| without.faces[o].area > f.area * (1.0 + 1e-6) + 1.0);
            if cut {
                remove.push(fi);
            }
        }
        let n = remove.len();
        // 填充的序号和面的序号并不是同序的（取消、补填过之后会交错），必须从大到小删
        remove.sort_unstable();
        for fi in remove.into_iter().rev() {
            self.fills.remove(fi);
        }
        self.rebuild_face_fill();
        Ok(n)
    }
}

/// 取样时最多看多少条边。
const SAMPLE_EDGES: usize = 16;

/// 一个点在旧的细分里的填色。
fn old_color(old_arr: &Arrangement, old_face_fill: &[Option<usize>], fills: &[Fill], p: Pt) -> Option<Rgb> {
    old_arr
        .face_at(p)
        // 旧映射指向的填充必须还在（例如先清空填充再重算的场合就没有可继承的）
        .and_then(|oi| old_face_fill.get(oi).copied().flatten())
        .filter(|fi| *fi < fills.len())
        .map(|fi| fills[fi].color)
}

/// 没有种子点的新面要继承的填色。
///
/// 只看代表点会把颜色漏出去：一大片背景的代表点碰巧落在旧的填色里，就会整块被填上。
/// 这里在面内部取一批点，看它们原来是什么颜色：一半以上原来是同一种颜色、并且没有
/// 别的颜色，才继承——被切开的两半各自整块都在旧的填色里，照常继承；合并进大片空白
/// 的区域、或几种颜色交汇处的碎面，保持不填。
fn inherited_color(
    new_arr: &Arrangement,
    face: usize,
    old_arr: &Arrangement,
    old_face_fill: &[Option<usize>],
    fills: &[Fill],
) -> Option<Rgb> {
    let f = &new_arr.faces[face];
    let mut counts: Vec<(Rgb, usize)> = Vec::new();
    let mut total = 0usize;
    for p in std::iter::once(f.sample).chain(interior_points(new_arr, face)) {
        total += 1;
        if let Some(c) = old_color(old_arr, old_face_fill, fills, p) {
            match counts.iter_mut().find(|(x, _)| *x == c) {
                Some((_, n)) => *n += 1,
                None => counts.push((c, 1)),
            }
        }
    }
    // 出现过别的颜色：不继承
    if counts.len() != 1 {
        return None;
    }
    let (color, same) = counts.pop()?;
    (same * 2 >= total).then_some(color)
}

/// 种子点所在的新面是否基本上还是原来那块颜色。
///
/// 面里的点在旧的细分里是这种颜色，或者把图形的变换撤销之后是这种颜色，都算对得上：
/// 区域跟着图形移动、伸缩时对得上；种子点跳进了别的区域（例如一小块碎片的种子点落进
/// 大片背景）时几乎全都对不上。还有一成以上的点是别的颜色，说明两种颜色合并了，
/// 这时也不保留，不让一种颜色吃掉另一种。
fn seed_keeps_colour(
    new_arr: &Arrangement,
    face: usize,
    old_arr: &Arrangement,
    old_face_fill: &[Option<usize>],
    fills: &[Fill],
    color: Rgb,
    undo: Option<SeedMove>,
) -> bool {
    let f = &new_arr.faces[face];
    let (mut total, mut same, mut other) = (0usize, 0usize, 0usize);
    for p in std::iter::once(f.sample).chain(interior_points(new_arr, face)) {
        total += 1;
        let raw = old_color(old_arr, old_face_fill, fills, p);
        let undone = undo.and_then(|u| old_color(old_arr, old_face_fill, fills, u.undo(p)));
        if raw == Some(color) || undone == Some(color) {
            same += 1;
        } else if raw.is_some() || undone.is_some() {
            other += 1;
        }
    }
    same * 2 >= total && other * 10 < total
}

/// 面内部的一组点：从每条边的几个位置朝代表点收进来一段，只保留确实落在这个面里的。
fn interior_points(arr: &Arrangement, face: usize) -> Vec<Pt> {
    let f = &arr.faces[face];
    let mut pts: Vec<Pt> = Vec::new();
    for c in f.curves(&arr.pieces).take(SAMPLE_EDGES) {
        for t in [0.25, 0.75] {
            let m = c.point_at(t);
            let p = m + (f.sample - m) * 0.15;
            if arr.face_at(p) == Some(face) && pts.iter().all(|q| q.dist(p) > 4.0) {
                pts.push(p);
            }
        }
    }
    pts
}

/// 带着种子点一起做的图形变换。重算时把面按它还原回去再比较，就能区分
/// 「区域跟着图形变了」（保留填色）和「颜色漏到了别的区域」（取消填色）。
#[derive(Clone, Copy, Debug, PartialEq)]
enum SeedMove {
    Shift(Vc),
    Turn { c: Pt, deg: f64 },
    Zoom { c: Pt, k: f64 },
    Flip { horizontal: bool, axis: f64 },
}

impl SeedMove {
    fn apply(self, p: Pt) -> Pt {
        match self {
            Self::Shift(v) => p + v,
            Self::Turn { c, deg } => rotate_about(p, c, deg),
            Self::Zoom { c, k } => c + (p - c) * k,
            Self::Flip { horizontal, axis } => {
                if horizontal {
                    Pt::new(2.0 * axis - p.x, p.y)
                } else {
                    Pt::new(p.x, 2.0 * axis - p.y)
                }
            }
        }
    }

    fn undo(self, p: Pt) -> Pt {
        match self {
            Self::Shift(v) => p - v,
            Self::Turn { c, deg } => rotate_about(p, c, -deg),
            Self::Zoom { c, k } if k.abs() > 1e-12 => c + (p - c) * (1.0 / k),
            // 镜像的逆变换是它自己
            Self::Flip { .. } => self.apply(p),
            _ => p,
        }
    }
}

fn rotate_about(p: Pt, c: Pt, deg: f64) -> Pt {
    let th = deg.to_radians();
    let v = p - c;
    Pt::new(c.x + v.x * th.cos() - v.y * th.sin(), c.y + v.x * th.sin() + v.y * th.cos())
}
