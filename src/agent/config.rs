//! 模型接口配置：`<配置目录>/easylogo/config.toml`，首次运行自动生成模板；环境变量可覆盖。

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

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
            max_tool_rounds: 16,
            temperature: 0.6,
        }
    }
}

impl LlmConfig {
    pub fn config_dir() -> Option<PathBuf> {
        dirs::config_dir().map(|d| d.join("easylogo"))
    }

    pub fn config_path() -> Option<PathBuf> {
        Self::config_dir().map(|d| d.join("config.toml"))
    }

    /// 读取配置；文件不存在时写出模板。环境变量 `EASYLOGO_API_KEY` / `EASYLOGO_BASE_URL` /
    /// `EASYLOGO_MODEL` 优先于文件。
    pub fn load() -> (LlmConfig, Option<PathBuf>) {
        let path = Self::config_path();
        let mut cfg = match path.as_deref().map(|p| Self::read(p)) {
            Some(Ok(Some(cfg))) => cfg,
            Some(Ok(None)) | None => {
                if let Some(p) = path.as_deref() {
                    if let Err(e) = Self::write_template(p) {
                        eprintln!("easylogo: 写入配置模板失败：{e}");
                    }
                }
                LlmConfig::default()
            }
            Some(Err(e)) => {
                eprintln!("easylogo: 读取配置失败，使用默认值：{e}");
                LlmConfig::default()
            }
        };
        if let Ok(k) = std::env::var("EASYLOGO_API_KEY") {
            if !k.trim().is_empty() {
                cfg.api_key = k.trim().to_string();
            }
        }
        if let Ok(v) = std::env::var("EASYLOGO_BASE_URL") {
            if !v.trim().is_empty() {
                cfg.base_url = v.trim().trim_end_matches('/').to_string();
            }
        }
        if let Ok(v) = std::env::var("EASYLOGO_MODEL") {
            if !v.trim().is_empty() {
                cfg.model = v.trim().to_string();
            }
        }
        cfg.base_url = cfg.base_url.trim().trim_end_matches('/').to_string();
        (cfg, path)
    }

    /// 文件不存在返回 None（首次运行，由调用方写出模板）。
    fn read(path: &Path) -> Result<Option<LlmConfig>, String> {
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.to_string()),
        };
        Ok(Some(toml::from_str(&text).map_err(|e| e.to_string())?))
    }

    fn write_template(path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let template = "# EasyLogo Agent 配置（OpenAI 兼容接口）\n\
                        # 填好 api_key 后重启应用即可在对话面板中使用。\n\
                        # 智谱通用接口按量计费；Coding Plan 用户请改用套餐端点：\n\
                        #   base_url = \"https://open.bigmodel.cn/api/coding/paas/v4\"\n\
                        # 也可用环境变量覆盖：EASYLOGO_API_KEY / EASYLOGO_BASE_URL / EASYLOGO_MODEL\n\n";
        let body = toml::to_string_pretty(&LlmConfig::default())
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e.to_string()))?;
        std::fs::write(path, template.to_string() + &body)
    }

    pub fn is_configured(&self) -> bool {
        !self.api_key.trim().is_empty()
    }

    /// 请求地址。
    pub fn chat_url(&self) -> String {
        format!("{}/chat/completions", self.base_url)
    }
}
