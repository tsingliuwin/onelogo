//! Agent：内置对话面板背后的全部逻辑。配置、OpenAI 兼容的流式客户端、工具、提示词与对话循环。
//! 不依赖 UI 库，可用假请求函数做自动化测试。

pub mod config;
pub mod direction;
pub mod llm;
pub mod prompt;
pub mod session;
pub mod session_store;
pub mod tools;
