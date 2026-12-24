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

/// 这个进程正被 gpui-kit 的 driver 驱动（scripts/ui_check.py）：窗口不抢前台，也不建无障碍树。
///
/// driver 只在 macOS 上让应用留在后台，Windows 上没有这一步：窗口一弹出来就是前台窗口，
/// 正在这台机器上打字的人会被打断，他们的按键还会进到这个窗口里，把界面状态改掉。
/// 开窗口时不请求焦点就没有这些问题：点击、输入、截图都是 driver 直接送进窗口的，不经过系统。
///
/// 无障碍树关掉是因为界面检查找元素走的是 driver 的观察层，不靠它；而系统里有读屏软件在读它时，
/// 打开设置弹窗会撞上 GPUI 的一条调试断言（一帧里两次上报焦点），调试版直接退出。
///
/// 和 kit 自己的约定一致：设了 GPUI_KIT_DRIVER_FOREGROUND 就一切照常。
#[cfg(feature = "ui-driver")]
fn driven_in_background() -> bool {
    let set = |name: &str| {
        std::env::var(name)
            .ok()
            .is_some_and(|value| matches!(value.trim(), "1" | "true" | "yes" | "on"))
    };
    let driven = std::env::var_os("GPUI_KIT_DRIVER")
        .is_some_and(|value| !value.to_string_lossy().trim().is_empty());
    driven && !set("GPUI_KIT_DRIVER_FOREGROUND")
}

/// 启动应用。
pub fn run() {
    #[cfg(not(feature = "ui-driver"))]
    let app = application();
    #[cfg(feature = "ui-driver")]
    let app = if driven_in_background() {
        Application::new_inaccessible(gpui_kit::platform::current_platform(false))
    } else {
        application()
    };
    // 全量 Lucide 图标（工具条用到 pentagon / mouse-pointer-2 等非默认图标）
    app.with_assets(assets::AllAssets)
        .run(|cx: &mut App| {
            init(cx);
            cx.bind_keys(actions::key_bindings());

            let bounds = Bounds::centered(None, size(px(1360.0), px(860.0)), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(1024.0), px(680.0))),
                #[cfg(feature = "ui-driver")]
                focus: !driven_in_background(),
                ..TitleBar::window_options()
            };
            // gpui-kit 0.13 起窗口异步打开：返回 Task，丢弃未完成的 Task 会取消开窗，
            // 所以不关心结果时也要 detach
            open_window(options, cx, |window, cx| cx.new(|cx| Workspace::new(window, cx)))
                .detach_and_log_err(cx);
        });
}
