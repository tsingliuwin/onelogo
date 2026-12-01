//! 项目文件（.easylogo.json）读写。

use crate::model::Document;
use std::path::Path;

pub const PROJECT_EXT: &str = ".easylogo.json";

pub fn save(doc: &Document, path: &Path) -> Result<(), String> {
    let json = serde_json::to_string_pretty(doc).map_err(|e| e.to_string())?;
    std::fs::write(path, json).map_err(|e| format!("写入失败：{e}"))
}

pub fn load(path: &Path) -> Result<Document, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("读取失败：{e}"))?;
    let mut doc: Document = serde_json::from_str(&text).map_err(|e| format!("文件格式不正确：{e}"))?;
    doc.finalize();
    Ok(doc)
}
