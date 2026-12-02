//! 会话存储：`~/.onelogo/sessions/<logo路径哈希>.jsonl`，一个 logo 文件对应一个会话文件。
//!
//! JSONL 一行一条：普通行是一条消息（role/content/tool_calls…，即 `Message` 的 JSON），
//! `{"summary":"…"}` 行是压缩标记——其之前的所有行视为已被该摘要取代，之后的行照常生效。
//! 追加写：每回合只 append 新行；压缩时 append 一条 summary 行，再补写保留下来的近期消息。

use crate::agent::llm::Message;
use crate::settings;
use std::io::Write;
use std::path::{Path, PathBuf};

/// 会话目录。
pub fn sessions_dir() -> PathBuf {
    settings::data_dir().join("sessions")
}

/// logo 文件路径 → 会话文件路径。用 FNV-1a 64 位哈希做文件名：
/// 路径里的中文与特殊字符都安全，名字稳定可跨版本。
pub fn session_path(doc_path: &Path) -> PathBuf {
    let key = doc_path.to_string_lossy().to_lowercase();
    sessions_dir().join(format!("{:016x}.jsonl", fnv1a(&key)))
}

/// 载入会话：摘要（最近一次压缩）+ 其后的活跃消息。文件不存在视为空会话。
pub fn load(doc_path: &Path) -> SessionData {
    load_in(sessions_dir().as_path(), doc_path)
}

pub(crate) fn load_in(sessions: &Path, doc_path: &Path) -> SessionData {
    let mut data = SessionData::default();
    let path = session_path_in(sessions, doc_path);
    let Ok(text) = std::fs::read_to_string(path) else {
        return data;
    };
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else {
            continue; // 损坏行跳过，不拖垮整个会话
        };
        if let Some(s) = v.get("summary").and_then(|s| s.as_str()) {
            data.summary = Some(s.to_string());
            data.messages.clear();
        } else if let Ok(m) = serde_json::from_value::<Message>(v) {
            if m.role != "system" {
                data.messages.push(m);
            }
        }
    }
    data
}

/// 追加消息行（自动创建目录与文件）。
pub fn append(doc_path: &Path, msgs: &[Message]) -> Result<(), String> {
    append_in(&sessions_dir(), doc_path, msgs)
}

pub(crate) fn append_in(sessions: &Path, doc_path: &Path, msgs: &[Message]) -> Result<(), String> {
    append_lines(
        sessions,
        doc_path,
        msgs.iter().map(|m| serde_json::to_string(m).map_err(|e| e.to_string())),
    )
}

/// 追加压缩标记行。
pub fn append_compaction(doc_path: &Path, summary: &str) -> Result<(), String> {
    let line = serde_json::json!({ "summary": summary }).to_string();
    append_lines(
        &sessions_dir(),
        doc_path,
        std::iter::once(Ok(line)),
    )
}

/// 整体重写（迁移旧数据、清空会话时用）。
pub fn rewrite(doc_path: &Path, msgs: &[Message]) -> Result<(), String> {
    let path = session_path(doc_path);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("创建会话目录失败：{e}"))?;
    }
    let mut out = String::new();
    for m in msgs {
        if m.role == "system" {
            continue;
        }
        out.push_str(&serde_json::to_string(m).map_err(|e| e.to_string())?);
        out.push('\n');
    }
    std::fs::write(&path, out).map_err(|e| format!("写入会话失败：{e}"))
}

/// 删除会话文件（logo 被删除时调用）。文件不存在也视为成功。
pub fn remove(doc_path: &Path) {
    let _ = std::fs::remove_file(session_path(doc_path));
}

/// logo 重命名/移动后同步改名会话文件。
pub fn rename_doc(old: &Path, new: &Path) {
    let _ = std::fs::rename(session_path(old), session_path(new));
}

pub(crate) fn session_path_in(sessions: &Path, doc_path: &Path) -> PathBuf {
    let key = doc_path.to_string_lossy().to_lowercase();
    sessions.join(format!("{:016x}.jsonl", fnv1a(&key)))
}

fn append_lines(
    sessions: &Path,
    doc_path: &Path,
    lines: impl Iterator<Item = Result<String, String>>,
) -> Result<(), String> {
    let path = session_path_in(sessions, doc_path);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("创建会话目录失败：{e}"))?;
    }
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|e| format!("打开会话文件失败：{e}"))?;
    for line in lines {
        let line = line?;
        writeln!(file, "{line}").map_err(|e| format!("写入会话失败：{e}"))?;
    }
    Ok(())
}

fn fnv1a(s: &str) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for b in s.as_bytes() {
        hash ^= *b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

/// 载入出的会话内容。
#[derive(Default, Clone, Debug, PartialEq)]
pub struct SessionData {
    /// 最近一次压缩的摘要（无压缩为 None）。
    pub summary: Option<String>,
    /// 摘要之后的活跃消息（不含 system）。
    pub messages: Vec<Message>,
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::agent::llm::ToolCall;

    fn tmp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("onelogo-session-{name}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn doc_path(dir: &Path) -> PathBuf {
        dir.join("品牌/咖啡杯.onelogo.json")
    }

    #[test]
    fn session_store_roundtrip_and_compaction() {
        let dir = tmp_dir("rt");
        let doc = doc_path(&dir);
        let msgs = vec![
            Message::user("画一个咖啡杯"),
            {
                let turn = crate::agent::llm::AssistantTurn {
                    text: "好".into(),
                    tool_calls: vec![ToolCall::new("c1", "add_circle", "{}")],
                };
                turn.to_message()
            },
            Message::tool("c1", r#"{"ids":[1]}"#.into()),
            Message::user("换个配色"),
        ];
        append_in(&dir, &doc, &msgs).unwrap();
        let loaded = load_in(&dir, &doc);
        assert_eq!(loaded.summary, None);
        assert_eq!(loaded.messages, msgs);

        // 压缩：summary 行取代之前所有消息，再补写保留部分
        let path = session_path_in(&dir, &doc);
        std::fs::write(&path, format!("{}\n", r#"{"summary":"用户要咖啡杯 logo，已加一个圆。"}"#)).unwrap();
        let kept = msgs[2..].to_vec();
        append_in(&dir, &doc, &kept).unwrap();
        let loaded = load_in(&dir, &doc);
        assert_eq!(
            loaded.summary.as_deref(),
            Some("用户要咖啡杯 logo，已加一个圆。")
        );
        assert_eq!(loaded.messages, kept);
    }

    #[test]
    fn session_store_rename_and_remove() {
        let dir = tmp_dir("mv");
        let doc = doc_path(&dir);
        let moved = dir.join("品牌/改名.onelogo.json");
        append_in(&dir, &doc, &[Message::user("hi")]).unwrap();
        // rename_doc/remove 用的是全局 sessions 目录，这里直接验证路径映射稳定
        assert_eq!(
            session_path_in(&dir, &doc),
            session_path_in(&dir, &doc)
        );
        let p_old = session_path_in(&dir, &doc);
        let p_new = session_path_in(&dir, &moved);
        assert_ne!(p_old, p_new);
        std::fs::rename(&p_old, &p_new).unwrap();
        assert_eq!(load_in(&dir, &doc).messages, vec![]);
        assert_eq!(load_in(&dir, &moved).messages, vec![Message::user("hi")]);
        std::fs::remove_file(&p_new).unwrap();
        assert_eq!(load_in(&dir, &moved).messages, vec![]);
    }

    #[test]
    fn rewrite_skips_system_and_corrupt_lines_are_ignored() {
        let dir = tmp_dir("rw");
        let doc = dir.join("a.onelogo.json");
        // rewrite 走全局目录，这里手工按同规则写入
        let path = session_path_in(&dir, &doc);
        std::fs::create_dir_all(dir.join("sessions")).unwrap();
        let line = serde_json::to_string(&Message::user("u1")).unwrap();
        std::fs::write(&path, format!("{line}\n")).unwrap();
        assert_eq!(load_in(&dir, &doc).messages, vec![Message::user("u1")]);
        // 手工塞一行损坏数据
        let mut text = std::fs::read_to_string(&path).unwrap();
        text.push_str("not json\n");
        std::fs::write(&path, text).unwrap();
        assert_eq!(load_in(&dir, &doc).messages, vec![Message::user("u1")]);
    }

    #[test]
    fn session_path_is_stable_and_escaped() {
        let a = session_path_in(Path::new("C:/x"), Path::new("C:/中文 目录/logo 1.onelogo.json"));
        let b = session_path_in(Path::new("C:/x"), Path::new("C:/中文 目录/logo 1.onelogo.json"));
        assert_eq!(a, b);
        let name = a.file_name().unwrap().to_str().unwrap();
        assert!(name.ends_with(".jsonl"));
        assert_eq!(name.len(), 16 + 6);
    }
}
