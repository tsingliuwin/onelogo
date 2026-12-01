//! 入口：无参数启动图形界面；带参数时以命令行导出项目文件（便于脚本与自动化验证）。
//!
//!   easylogo                       启动应用
//!   easylogo --svg <项目.json> <输出.svg>
//!   easylogo --png <项目.json> <输出.png> [宽度像素，默认 1024]

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--svg") if args.len() >= 3 => {
            let doc = load(&args[1]);
            if let Err(e) = std::fs::write(&args[2], easylogo::export::document_svg(&doc)) {
                eprintln!("写入失败：{e}");
                std::process::exit(2);
            }
        }
        Some("--png") if args.len() >= 3 => {
            let doc = load(&args[1]);
            let width = args.get(3).and_then(|w| w.parse::<u32>().ok()).unwrap_or(1024).clamp(16, 8192);
            match easylogo::export::document_png(&doc, width) {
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
                "未知参数 `{other}`。\n用法：easylogo\n      easylogo --svg <项目.json> <输出.svg>\n      easylogo --png <项目.json> <输出.png> [宽度]"
            );
            std::process::exit(2);
        }
        None => easylogo::ui::run(),
    }
}

fn load(path: &str) -> easylogo::model::Document {
    match easylogo::export::project::load(std::path::Path::new(path)) {
        Ok(doc) => doc,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(2);
        }
    }
}
