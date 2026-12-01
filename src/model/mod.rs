//! 文档模型：构建图形、区域填充、命令、撤销与构图模板。不依赖 UI 库。

pub mod command;
pub mod document;
pub mod files;
pub mod history;
pub mod samples;
pub mod shapes;
pub mod templates;

pub use command::{Command, Outcome};
pub use document::{Artboard, Document, Fill};
pub use history::History;
pub use shapes::{Shape, ShapeGeom, ShapeId, ShapeKind};
