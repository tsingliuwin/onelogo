//! 对文档的修改命令。手动操作与 Agent 工具都经由这里，保证撤销栈一致。

use crate::color::Rgb;
use crate::geometry::{Pt, Vc};
use crate::model::motifs::Stamp;
use crate::model::shapes::{ShapeGeom, ShapeId};
use crate::model::templates::Pattern;

#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    AddShape(ShapeGeom),
    AddPattern(Pattern),
    /// 用一组构建图形拼出造型，并给造型覆盖的区域填色（None 为清除填色，即镂空）。
    Stamp(Stamp),
    RemoveShape(ShapeId),
    MoveShape(ShapeId, Vc),
    RotateShape(ShapeId, f64),
    ScaleShape(ShapeId, f64),
    SetShapeVisible(ShapeId, bool),
    /// 关于画板中心线镜像一组图形（horizontal=true 为左右镜像）。
    MirrorShapes { ids: Vec<ShapeId>, horizontal: bool },
    /// 整体等比缩放并平移：每一点 p 变为 center + factor·(p − about)。
    /// 全部构建图形（含隐藏的）与填充种子点一起变换。
    TransformAll { factor: f64, about: Pt, center: Pt },
    /// 点击区域：未填充则填色，已填充则取消。
    ToggleFill { p: Pt, color: Rgb },
    Unfill { p: Pt },
    SetFillColor { p: Pt, color: Rgb },
    /// 给与 p 所在面几何相似的所有面（含自身）统一设置颜色：
    /// 未填充的填充、已填充的改色；None 表示取消这些面的填充。
    FillSimilar { p: Pt, color: Option<Rgb> },
    /// 沿闭合图形的轮廓裁剪填色：它的轮廓切开的已填色区域，轮廓之外的部分取消填色。
    TrimFills(ShapeId),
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
    /// 造型落笔：加入的图形与填色（或清除填色）的区域数。
    Stamped { shapes: Vec<ShapeId>, filled: usize },
    Changed,
    Noop,
}

impl Outcome {
    /// 是否改变了文档（决定是否进入撤销栈、是否重绘）。
    pub fn changed(&self) -> bool {
        !matches!(self, Outcome::Noop)
    }
}
