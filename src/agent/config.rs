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
    /// 附加请求参数：一个 JSON 对象的文本，原样并入每次请求体，用来传各接口特有的参数
    /// （例如关闭模型推理）。留空表示不附加。
    pub extra_body: String,
}

impl Default for LlmConfig {
    fn default() -> Self {
        LlmConfig {
            base_url: "https://open.bigmodel.cn/api/paas/v4".to_string(),
            model: "glm-5.3".to_string(),
            api_key: String::new(),
            max_tool_rounds: 200,
            temperature: 0.6,
            extra_body: String::new(),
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

    /// 附加请求参数：留空或不是 JSON 对象时返回 `None`（填写错误由设置弹窗提示）。
    pub fn extra_params(&self) -> Option<serde_json::Map<String, serde_json::Value>> {
        serde_json::from_str::<serde_json::Value>(self.extra_body.trim())
            .ok()
            .and_then(|v| v.as_object().cloned())
    }

    /// 校验设置弹窗里填写的模型地址、模型名、最大工具轮数、温度和附加请求参数
    /// （都是输入框里的原文）。哪一项有问题就给出对应的提示；密钥不校验，可以留空改由环境变量提供。
    pub fn validate(
        base_url: &str,
        model: &str,
        max_tool_rounds: &str,
        temperature: &str,
        extra_body: &str,
    ) -> ConfigErrors {
        let url = base_url.trim();
        let after_scheme = ["http://", "https://"].iter().find_map(|scheme| {
            url.to_ascii_lowercase()
                .starts_with(scheme)
                .then(|| &url[scheme.len()..])
        });
        // 协议头之后、第一个斜杠之前是主机名
        let host = after_scheme
            .map(|rest| rest.split('/').next().unwrap_or("").trim())
            .unwrap_or("");
        let base_url = if url.is_empty() {
            problem_if(true, "请填写模型地址")
        } else if after_scheme.is_none() {
            problem_if(true, "地址需要以 http:// 或 https:// 开头")
        } else {
            problem_if(host.is_empty(), "地址不完整，缺少主机名")
        };
        let rounds_ok = max_tool_rounds
            .trim()
            .parse::<u32>()
            .is_ok_and(|n| n >= 1);
        let temperature_ok = temperature
            .trim()
            .parse::<f32>()
            .is_ok_and(|t| (0.0..=2.0).contains(&t));
        let extra = extra_body.trim();
        let is_object = serde_json::from_str::<serde_json::Value>(extra).is_ok_and(|v| v.is_object());
        ConfigErrors {
            base_url,
            model: problem_if(model.trim().is_empty(), "请填写模型名称"),
            max_tool_rounds: problem_if(!rounds_ok, "请输入大于 0 的整数"),
            temperature: problem_if(!temperature_ok, "请输入 0 到 2 之间的数字"),
            extra_body: problem_if(
                !extra.is_empty() && !is_object,
                "需要是一个 JSON 对象，例如 {\"reasoning_effort\":\"none\"}；留空表示不附加",
            ),
        }
    }
}

/// 设置表单里各项的校验错误；`None` 表示这一项没有问题。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ConfigErrors {
    pub base_url: Option<String>,
    pub model: Option<String>,
    pub max_tool_rounds: Option<String>,
    pub temperature: Option<String>,
    pub extra_body: Option<String>,
}

impl ConfigErrors {
    pub fn is_empty(&self) -> bool {
        self.base_url.is_none()
            && self.model.is_none()
            && self.max_tool_rounds.is_none()
            && self.temperature.is_none()
            && self.extra_body.is_none()
    }
}

/// 这一项有问题时返回提示文字，没有问题时返回 `None`。
fn problem_if(invalid: bool, message: &str) -> Option<String> {
    invalid.then(|| message.to_string())
}
