//! 模型接口配置。与界面状态一起存放在 `~/.onelogo/settings.json`（见 [`crate::settings`]）；
//! 环境变量 `ONELOGO_API_KEY` / `ONELOGO_BASE_URL` / `ONELOGO_MODEL` 优先于文件。

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct LlmConfig {
    /// OpenAI 兼容接口的根地址（不带 /chat/completions）。
    pub base_url: String,
    pub model: String,
    pub api_key: String,
    /// 一轮对话里最多执行多少次工具调用循环。
    pub max_tool_rounds: u32,
    pub temperature: f32,
}

impl Default for LlmConfig {
    fn default() -> Self {
        LlmConfig {
            base_url: "https://open.bigmodel.cn/api/paas/v4".to_string(),
            model: "glm-5.3".to_string(),
            api_key: String::new(),
            max_tool_rounds: 200,
            temperature: 0.6,
        }
    }
}

impl LlmConfig {
    /// 从 `~/.onelogo/settings.json` 读取，并应用环境变量覆盖。
    /// 返回（配置，设置文件路径）。
    pub fn load() -> (LlmConfig, Option<std::path::PathBuf>) {
        let mut cfg = crate::settings::Settings::load().llm;
        if let Ok(k) = std::env::var("ONELOGO_API_KEY") {
            if !k.trim().is_empty() {
                cfg.api_key = k.trim().to_string();
            }
        }
        if let Ok(v) = std::env::var("ONELOGO_BASE_URL") {
            if !v.trim().is_empty() {
                cfg.base_url = v.trim().trim_end_matches('/').to_string();
            }
        }
        if let Ok(v) = std::env::var("ONELOGO_MODEL") {
            if !v.trim().is_empty() {
                cfg.model = v.trim().to_string();
            }
        }
        cfg.base_url = cfg.base_url.trim().trim_end_matches('/').to_string();
        (cfg, Some(crate::settings::settings_path()))
    }

    pub fn is_configured(&self) -> bool {
        !self.api_key.trim().is_empty()
    }

    /// 请求地址。
    pub fn chat_url(&self) -> String {
        format!("{}/chat/completions", self.base_url)
    }
}
