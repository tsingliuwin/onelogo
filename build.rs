//! 构建脚本：Windows 平台把应用图标（assets/icon.ico）嵌入 exe，
//! 资源管理器与任务栏显示 OneLogo logo 而不是默认 Rust 图标。

fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icon.ico");
        res.compile().expect("嵌入 Windows 图标资源失败");
    }
}
