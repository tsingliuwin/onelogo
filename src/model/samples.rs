//! 内置示例：首次打开时展示构图法的样子。

use crate::color::Rgb;
use crate::geometry::Pt;
use crate::model::document::{Artboard, Document, Fill};
use crate::model::shapes::{Shape, ShapeKind};
use crate::model::templates::overlapping_circles;

/// 重叠圆阵 + 按所在深度填色的曼陀罗式示例。
pub fn mandala() -> Document {
    let mut doc = Document::new(Artboard::default());
    let c = Pt::new(512.0, 512.0);
    let deep = Rgb::new(0x1F_6F_EB);
    let accent = Rgb::new(0xF2_BD_1B);
    let dark = Rgb::new(0x1E_2A_3A);

    let add = |doc: &mut Document, geoms: Vec<crate::model::shapes::ShapeGeom>| {
        for g in geoms {
            let id = doc.next_shape_id();
            doc.shapes.push(Shape::new(id, g));
        }
    };
    add(&mut doc, overlapping_circles(c, 150.0, 3, 3));
    add(&mut doc, vec![crate::model::shapes::ShapeGeom::circle(c, 450.0)]);
    doc.recompute();

    let fills: Vec<(usize, Rgb)> = doc
        .arrangement
        .faces
        .iter()
        .enumerate()
        .filter_map(|(i, f)| match f.depth {
            0 => None,
            1 => Some((i, dark)),
            2 => Some((i, deep)),
            _ => Some((i, accent)),
        })
        .collect();
    for (face, color) in fills {
        doc.fills.push(Fill {
            color,
            seed: doc.arrangement.faces[face].sample,
        });
    }
    doc.rebuild_face_fill();
    doc
}

pub fn describe(doc: &Document) -> String {
    let circles = doc
        .shapes
        .iter()
        .filter(|s| s.geom.kind() == ShapeKind::Circle)
        .count();
    format!("{} 个图形（{} 个圆），{} 块填充", doc.shapes.len(), circles, doc.filled_face_count())
}
