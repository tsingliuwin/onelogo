//! 项目文件（.onelogo.json）读写：文档 + 会话历史（`chat` 键，旧文件没有该键时为空）。

use crate::agent::llm::Message;
use crate::model::Document;
use std::path::Path;

pub const PROJECT_EXT: &str = ".onelogo.json";

pub fn save(doc: &Document, path: &Path) -> Result<(), String> {
    save_with_chat(doc, &[], path)
}

/// 连同对话历史一起保存：Agent 上下文（`Vec<Message>`）写进根对象的 `chat` 键。
pub fn save_with_chat(doc: &Document, chat: &[Message], path: &Path) -> Result<(), String> {
    let mut value = serde_json::to_value(doc).map_err(|e| e.to_string())?;
    if !chat.is_empty() {
        if let Some(obj) = value.as_object_mut() {
            obj.insert(
                "chat".into(),
                serde_json::to_value(chat).map_err(|e| e.to_string())?,
            );
        }
    }
    let json = serde_json::to_string_pretty(&value).map_err(|e| e.to_string())?;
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
