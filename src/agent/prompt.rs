//! 系统提示词：Agent 的设计方法——《商业级几何 Logo 设计方法论与规范指南》。
//!
//! 正文在 `docs/design-methodology.md`，这里直接引入：文档就是提示词，
//! 用 Markdown 编辑一处即可，人和模型读的是同一份内容。

/// 系统提示词正文（Markdown）。
pub const SYSTEM_PROMPT: &str = include_str!("../../docs/design-methodology.md");

/// 系统提示词：方法论文档，加上本次设计的说明（新的设计要先提出设计方向，见 `direction`）
/// 与压缩摘要（模型得以继续先前的话题）。
pub fn system_prompt_with(summary: Option<&str>, briefing: Option<&str>) -> String {
    let mut s = SYSTEM_PROMPT.to_string();
    if let Some(b) = briefing {
        s.push_str(b);
    }
    if let Some(s0) = summary {
        s.push_str(&format!(
            "\n\n# 先前对话摘要\n以下是与用户先前对话的压缩摘要，作为背景信息使用：\n{s0}"
        ));
    }
    s
}
