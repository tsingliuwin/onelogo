// GUI 模式不弹终端：windows 子系统不会分配控制台窗口。
// Rust 默认 console 子系统，双击 exe 时 Windows 会打开一个终端。
// 命令行模式（--svg/--png）在 main 里手动附加父进程的控制台。
#![cfg_attr(windows, windows_subsystem = "windows")]

//! 入口：无参数启动图形界面；带参数时以命令行导出项目文件（便于脚本与自动化验证）。
//!
//!   onelogo                       启动应用
//!   onelogo --svg <项目.json> <输出.svg>
//!   onelogo --png <项目.json> <输出.png> [宽度像素，默认 1024]

fn main() {
    // 命令行模式（有参数）：重新附加控制台以便 eprintln 输出
    #[cfg(windows)]
    if std::env::args().count() > 1 {
        win32_attach_console();
    }

    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--svg") if args.len() >= 3 => {
            let doc = load(&args[1]);
            if let Err(e) = std::fs::write(&args[2], onelogo::export::document_svg(&doc)) {
                eprintln!("写入失败：{e}");
                std::process::exit(2);
            }
        }
        Some("--png") if args.len() >= 3 => {
            let doc = load(&args[1]);
            let width = args.get(3).and_then(|w| w.parse::<u32>().ok()).unwrap_or(1024).clamp(16, 8192);
            match onelogo::export::document_png(&doc, width) {
                Ok(bytes) => {
                    if let Err(e) = std::fs::write(&args[2], bytes) {
                        eprintln!("写入失败：{e}");
                        std::process::exit(2);
                    }
                }
                Err(e) => {
                    eprintln!("渲染失败：{e}");
                    std::process::exit(2);
                }
            }
        }
        Some(other) => {
            eprintln!(
                "未知参数 `{other}`。\n用法：onelogo\n      onelogo --svg <项目.json> <输出.svg>\n      onelogo --png <项目.json> <输出.png> [宽度]"
            );
            std::process::exit(2);
        }
        None => onelogo::ui::run(),
    }
}

fn load(path: &str) -> onelogo::model::Document {
    match onelogo::export::project::load(std::path::Path::new(path)) {
        Ok(doc) => doc,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(2);
        }
    }
}

// 重新附加到调用者的控制台（cmd / PowerShell），使 eprintln 输出可见。
// 仅在 `windows_subsystem = "windows"` 的 GUI 模式下需要——命令行参数
// 不会出现在 GUI 子系统的 stdout/stderr 里，除非重新附加。
#[cfg(windows)]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn AttachConsole(pid: u32) -> i32;
}

#[cfg(windows)]
fn win32_attach_console() {
    // ATTACH_PARENT_PROCESS = -1：附加到父进程的控制台
    const ATTACH_PARENT_PROCESS: u32 = u32::MAX;
    unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
}
