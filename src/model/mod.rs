//! 文档模型：构建图形、区域填充、命令、撤销与构图模板。不依赖 UI 库。

pub mod command;
pub mod document;
pub mod files;
pub mod history;
pub mod motifs;

/// 面积小于这个值的面是相切处的碎面，不能按代表点定位。
pub const MIN_FACE_AREA: f64 = 25.0;
pub mod samples;
pub mod shapes;
pub mod templates;

pub use command::{Command, Outcome};
pub use document::{Artboard, Document, Fill};
pub use history::History;
pub use motifs::{Motif, Stamp};
pub use shapes::{Shape, ShapeGeom, ShapeId, ShapeKind};
