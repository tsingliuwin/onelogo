//! 全局设置：`~/.onelogo/settings.json`（模型接口 + 界面状态），首次运行自动生成模板。
//! 默认工作区在 `~/.onelogo/logos`（见 [`crate::model::files::default_dir`]）。
//! 数据目录可以用环境变量 `ONELOGO_DATA_DIR` 改到别处，见 [`data_dir`]。

use crate::agent::config::LlmConfig;
use crate::model::files;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// 应用数据目录：默认是用户主目录下的 `~/.onelogo`。
///
/// 设置了环境变量 `ONELOGO_DATA_DIR` 时改用该目录，设置、工作区记忆和会话历史都落在里面。
/// 脚本化界面检查（`scripts/ui_check.py`）靠它使用一个独立的空目录，不读写用户自己的数据。
pub fn data_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("ONELOGO_DATA_DIR") {
        if !dir.is_empty() {
            return PathBuf::from(dir);
        }
    }
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".onelogo")
}

/// 设置文件：`~/.onelogo/settings.json`。
pub fn settings_path() -> PathBuf {
    data_dir().join("settings.json")
}

/// 单一设置文件：模型接口（平铺）+ 文件面板的工作区列表。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Settings {
    #[serde(flatten)]
    pub llm: LlmConfig,
    /// 左侧文件面板的工作区列表。
    #[serde(default)]
    pub workspaces: Vec<PathBuf>,
    #[serde(default = "default_true")]
    pub show_files: bool,
    /// 对话面板简易模式：画布下方悬浮胶囊输入框，而不是右侧整栏。
    #[serde(default)]
    pub chat_simple: bool,
    /// 上次打开的 logo：启动时直接恢复它（含会话历史）。
    #[serde(default)]
    pub last_opened: Option<PathBuf>,
    /// 外观：浅色 / 深色 / 跟随系统。默认浅色，和之前的Behavior一致。
    #[serde(default)]
    pub theme: ThemeSetting,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemeSetting {
    #[default]
    Light,
    Dark,
    System,
}

fn default_true() -> bool {
    true
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            llm: LlmConfig::default(),
            workspaces: vec![files::default_dir()],
            show_files: true,
            chat_simple: false,
            last_opened: None,
            theme: ThemeSetting::Light,
        }
    }
}

impl Settings {
    /// 读取设置；文件不存在时写出模板；工作区为空时兜底成默认目录，失效目录过滤掉。
    pub fn load() -> Settings {
        let path = settings_path();
        let mut s = match read(&path) {
            Ok(Some(s)) => s,
            Ok(None) => {
                write_template(&path);
                Settings::default()
            }
            Err(e) => {
                eprintln!("onelogo: 读取设置失败，使用默认值：{e}");
                Settings::default()
            }
        };
        if s.workspaces.is_empty() {
            s.workspaces = vec![files::default_dir()];
        }
        s.workspaces.retain(|w| w.is_dir());
        s
    }

    pub fn save(&self) {
        let path = settings_path();
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(json) = serde_json::to_string_pretty(self) {
            if let Err(e) = std::fs::write(&path, json + "\n") {
                eprintln!("onelogo: 写入设置失败：{e}");
            }
        }
    }
}

/// 文件不存在返回 None（首次运行，由调用方写出模板）。
fn read(path: &Path) -> Result<Option<Settings>, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    Ok(Some(serde_json::from_str(&text).map_err(|e| e.to_string())?))
}

fn write_template(path: &Path) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let json = match serde_json::to_string_pretty(&Settings::default()) {
        Ok(j) => j + "\n",
        Err(e) => {
            eprintln!("onelogo: 生成设置模板失败：{e}");
            return;
        }
    };
    if let Err(e) = std::fs::write(path, json) {
        eprintln!("onelogo: 写入设置模板失败：{e}");
    }
}
