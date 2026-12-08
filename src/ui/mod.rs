//! 应用界面：工作区（画布、工具条、检查器、Agent 对话面板）。

pub mod actions;
pub mod chat;
pub mod files;
pub mod painter;
pub mod panels;
pub mod settings_dialog;
pub mod update;
pub mod view_transform;
pub mod workspace;

use gpui_kit::component::TitleBar;
use gpui_kit::*;

use crate::ui::workspace::Workspace;

/// 启动应用。
pub fn run() {
    // 全量 Lucide 图标（工具条用到 pentagon / mouse-pointer-2 等非默认图标）
    application()
        .with_assets(assets::AllAssets)
        .run(|cx: &mut App| {
            init(cx);
            cx.bind_keys(actions::key_bindings());

            let bounds = Bounds::centered(None, size(px(1360.0), px(860.0)), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(1024.0), px(680.0))),
                ..TitleBar::window_options()
            };
            // gpui-kit 0.13 起窗口异步打开：返回 Task，丢弃未完成的 Task 会取消开窗，
            // 所以不关心结果时也要 detach
            open_window(options, cx, |window, cx| cx.new(|cx| Workspace::new(window, cx)))
                .detach_and_log_err(cx);
        });
}
