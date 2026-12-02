//! 项目文件（.onelogo.json）读写。项目文件只保存文档（几何数据）；
//! 会话历史在 `~/.onelogo/sessions/`（见 `agent::session_store`），旧版本写进文档的
//! `chat` 键由 [`load_with_chat`] 读出用于迁移。

use crate::agent::llm::Message;
use crate::model::Document;
use std::path::Path;

pub const PROJECT_EXT: &str = ".onelogo.json";

pub fn save(doc: &Document, path: &Path) -> Result<(), String> {
    let json = serde_json::to_string_pretty(doc).map_err(|e| e.to_string())?;
    std::fs::write(path, json).map_err(|e| format!("写入失败：{e}"))
}

pub fn load(path: &Path) -> Result<Document, String> {
    load_with_chat(path).map(|(doc, _)| doc)
}

/// 读取文档与其对话历史；旧文件或损坏的 `chat` 字段返回空历史，不报错。
pub fn load_with_chat(path: &Path) -> Result<(Document, Vec<Message>), String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("读取失败：{e}"))?;
    let value: serde_json::Value =
        serde_json::from_str(&text).map_err(|e| format!("文件格式不正确：{e}"))?;
    let chat = value
        .get("chat")
        .and_then(|c| serde_json::from_value(c.clone()).ok())
        .unwrap_or_default();
    let mut doc: Document =
        serde_json::from_value(value).map_err(|e| format!("文件格式不正确：{e}"))?;
    doc.finalize();
    Ok((doc, chat))
}
