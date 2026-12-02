//! 设置弹窗：左侧导航（靠背景色区分，无分割线）+ 右侧内容页。
//! 目前两页：「模型接口」编辑 Agent 的接口配置；「关于」显示版本与配置文件位置。

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{h_flex, v_flex, ActiveTheme, Icon, Selectable, Sizable, WindowExt};
use gpui_kit::*;

use crate::agent::config::LlmConfig;
use crate::settings::Settings;
use crate::ui::workspace::Workspace;

#[derive(Clone, Copy, PartialEq)]
pub enum SettingsPage {
    Model,
    About,
}

/// 「模型接口」页的输入框状态。
pub struct SettingsForm {
    pub base_url: Entity<InputState>,
    pub model: Entity<InputState>,
    pub api_key: Entity<InputState>,
    pub max_rounds: Entity<InputState>,
    pub temperature: Entity<InputState>,
}

/// 弹窗宽度与左侧导航宽度。
const DIALOG_W: f32 = 720.0;
const NAV_W: f32 = 176.0;
/// 内容区最小高度，保证两个页面切换时弹窗大小一致。
const BODY_H: f32 = 400.0;

fn field(label: &str, input: &Entity<InputState>) -> impl IntoElement {
    v_flex()
        .gap_1()
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::MEDIUM)
                .child(label.to_string()),
        )
        .child(Input::new(input).small())
}

impl Workspace {
    /// 打开设置弹窗；输入框用当前配置填充。
    pub fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let cfg = self.cfg.clone();
        let api_key = new_input(window, cx, &cfg.api_key, true);
        self.settings_form = Some(SettingsForm {
            base_url: new_input(window, cx, &cfg.base_url, false),
            model: new_input(window, cx, &cfg.model, false),
            api_key,
            max_rounds: new_input(window, cx, &cfg.max_tool_rounds.to_string(), false),
            temperature: new_input(window, cx, &format!("{:.2}", cfg.temperature), false),
        });
        self.settings_page = SettingsPage::Model;
        let entity = cx.entity();
        window.open_dialog(cx, move |dialog, _window, cx| {
            dialog
                .w(px(DIALOG_W))
                .p_0()
                .keyboard(true)
                .overlay_closable(true)
                .close_button(true)
                .child(render_settings(entity.clone(), cx))
        });
        cx.notify();
    }

    fn close_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings_form = None;
        window.close_dialog(cx);
        cx.notify();
    }

    /// 读取表单写入 settings.json，并立即应用到当前会话（无需重启）。
    fn save_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &self.settings_form else { return };
        let text = |s: &Entity<InputState>| s.read(cx).value().trim().to_string();
        let mut cfg = LlmConfig {
            base_url: text(&form.base_url).trim_end_matches('/').to_string(),
            model: text(&form.model),
            api_key: text(&form.api_key),
            max_tool_rounds: text(&form.max_rounds).parse().unwrap_or(16),
            temperature: text(&form.temperature).parse().unwrap_or(0.6),
        };
        cfg.temperature = cfg.temperature.clamp(0.0, 2.0);
        if cfg.base_url.is_empty() || cfg.model.is_empty() {
            window.push_notification(
                gpui_kit::component::notification::Notification::error("接口地址和模型名不能为空"),
                cx,
            );
            return;
        }
        let mut settings = Settings::load();
        settings.llm = cfg.clone();
        settings.save();
        self.cfg = cfg;
        self.close_settings(window, cx);
        window.push_notification(
            gpui_kit::component::notification::Notification::success("设置已保存"),
            cx,
        );
    }
}

fn new_input(
    window: &mut Window,
    cx: &mut Context<Workspace>,
    value: &str,
    masked: bool,
) -> Entity<InputState> {
    let state = cx.new(|cx| InputState::new(window, cx).masked(masked));
    state.update(cx, |s, cx| s.set_value(value.to_string(), window, cx));
    state
}

/// 导航项：整行可点，选中项用背景色标出。
fn nav_item(
    id: &'static str,
    label: &'static str,
    icon: Lucide,
    selected: bool,
    entity: Entity<Workspace>,
    page: SettingsPage,
) -> AnyElement {
    Button::new(id)
        .ghost()
        .small()
        .w_full()
        .justify_start()
        .icon(Icon::new(icon))
        .label(label)
        .selected(selected)
        .on_click(move |_, _, cx| {
            entity.update(cx, |ws, cx| {
                ws.settings_page = page;
                cx.notify();
            })
        })
        .into_any_element()
}

/// 页面右上角的标题行；右侧留出弹窗自带的关闭按钮位置。
fn page_header(title: &str) -> impl IntoElement {
    div()
        .pr(px(32.0))
        .child(
            div()
                .text_base()
                .font_weight(FontWeight::SEMIBOLD)
                .child(title.to_string()),
        )
}

fn render_settings(entity: Entity<Workspace>, cx: &App) -> impl IntoElement {
    let ws = entity.read(cx);
    let page = ws.settings_page;
    let theme = cx.theme();
    let radius = theme.radius_lg;
    let muted = theme.muted_foreground;
    let form = ws.settings_form.as_ref();

    let content: AnyElement = match page {
        SettingsPage::Model => match form {
            None => div().into_any_element(),
            Some(form) => {
            let entity_save = entity.clone();
            let entity_cancel = entity.clone();
            v_flex()
                .size_full()
                .child(page_header("模型接口"))
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child("任何 OpenAI 兼容的 function calling 接口都可以；保存后立即生效。"),
                )
                .child(field("接口地址（base_url）", &form.base_url))
                .child(field("模型", &form.model))
                .child(field("API Key", &form.api_key))
                .child(
                    h_flex()
                        .gap_4()
                        .child(div().flex_1().child(field("最大工具轮数", &form.max_rounds)))
                        .child(div().flex_1().child(field("温度（0–2）", &form.temperature))),
                )
                .child(div().flex_1())
                .child(
                    h_flex()
                        .justify_end()
                        .gap_2()
                        .child(
                            Button::new("settings-cancel")
                                .label("取消")
                                .on_click(move |_, window, cx| {
                                    entity_cancel.update(cx, |ws, cx| ws.close_settings(window, cx))
                                }),
                        )
                        .child(
                            Button::new("settings-save")
                                .primary()
                                .label("保存")
                                .on_click(move |_, window, cx| {
                                    entity_save.update(cx, |ws, cx| ws.save_settings(window, cx))
                                }),
                        ),
                )
                .into_any_element()
            }
        },
        SettingsPage::About => {
            let path = crate::settings::settings_path().display().to_string();
            v_flex()
                .size_full()
                .child(page_header("关于"))
                .child(div().text_sm().child(format!("OneLogo {}", env!("CARGO_PKG_VERSION"))))
                .child(div().text_sm().text_color(muted).child("用几何构图设计 logo：画构建图形，在交错出的区域里填色。"))
                .child(div().text_sm().text_color(muted).child("Agent 会根据你的描述直接在画布上构图。"))
                .child(
                    v_flex()
                        .gap_1()
                        .mt_2()
                        .child(div().text_sm().font_weight(FontWeight::MEDIUM).child("设置文件"))
                        .child(div().text_xs().text_color(muted).child(path)),
                )
                .into_any_element()
        }
    };

    h_flex()
        .w_full()
        // 固定内容区高度：切换页面时弹窗大小不变
        .min_h(px(BODY_H))
        // 左侧导航：用背景色和右侧区分，不加分割线；两个角跟随弹窗圆角
        .child(
            v_flex()
                .w(px(NAV_W))
                .h_full()
                .flex_shrink_0()
                .p_2()
                .gap_1()
                .bg(theme.sidebar)
                .rounded_tl(radius)
                .rounded_bl(radius)
                .child(nav_item("nav-model", "模型接口", Lucide::Sparkles, page == SettingsPage::Model, entity.clone(), SettingsPage::Model))
                .child(nav_item("nav-about", "关于", Lucide::Info, page == SettingsPage::About, entity.clone(), SettingsPage::About)),
        )
        .child(div().flex_1().min_w_0().p_5().child(content))
}
