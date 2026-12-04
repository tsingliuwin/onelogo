//! 对文档的修改命令。手动操作与 Agent 工具都经由这里，保证撤销栈一致。

use crate::color::Rgb;
use crate::geometry::{Pt, Vc};
use crate::model::shapes::{ShapeGeom, ShapeId};
use crate::model::templates::Pattern;

#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    AddShape(ShapeGeom),
    AddPattern(Pattern),
    RemoveShape(ShapeId),
    MoveShape(ShapeId, Vc),
    RotateShape(ShapeId, f64),
    ScaleShape(ShapeId, f64),
    SetShapeVisible(ShapeId, bool),
    /// 关于画板中心线镜像一组图形（horizontal=true 为左右镜像）。
    MirrorShapes { ids: Vec<ShapeId>, horizontal: bool },
    /// 点击区域：未填充则填色，已填充则取消。
    ToggleFill { p: Pt, color: Rgb },
    Unfill { p: Pt },
    SetFillColor { p: Pt, color: Rgb },
    /// 给与 p 所在面几何相似的所有面（含自身）统一设置颜色：
    /// 未填充的填充、已填充的改色；None 表示取消这些面的填充。
    FillSimilar { p: Pt, color: Option<Rgb> },
    SetBackground(Option<Rgb>),
    ClearFills,
    /// 清空全部构建图形与填充。
    Clear,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    Shape(ShapeId),
    Shapes(Vec<ShapeId>),
    /// ToggleFill 后该区域是否处于填充状态。
    Filled(bool),
    /// FillSimilar 受影响（填充 / 改色 / 取消）的面数。
    FilledFaces(usize),
    Changed,
    Noop,
}

impl Outcome {
    /// 是否改变了文档（决定是否进入撤销栈、是否重绘）。
    pub fn changed(&self) -> bool {
        !matches!(self, Outcome::Noop)
    }
}
