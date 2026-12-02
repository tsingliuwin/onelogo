//! 设置弹窗：左侧导航（选中项灰底圆角，无分割线）+ 右侧设置页。
//! 三页：「通用」（外观、启动时显示文件面板）、「模型」（Agent 接口配置）、「关于」。

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{h_flex, v_flex, ActiveTheme, Icon, Selectable, Sizable, WindowExt};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::agent::config::LlmConfig;
use crate::settings::{Settings, ThemeSetting};
use crate::ui::workspace::Workspace;

#[derive(Clone, Copy, PartialEq)]
pub enum SettingsPage {
    General,
    Model,
    About,
}

/// 「模型」页的输入框状态。
pub struct SettingsForm {
    pub base_url: Entity<InputState>,
    pub model: Entity<InputState>,
    pub api_key: Entity<InputState>,
    pub max_rounds: Entity<InputState>,
    pub temperature: Entity<InputState>,
}

const DIALOG_W: f32 = 780.0;
const NAV_W: f32 = 176.0;
/// 内容区固定高度：切换页面时弹窗大小不变。
const BODY_H: f32 = 520.0;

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

/// 一行设置：左边标签和说明，右边控件；行与行之间只用留白，不画线。
fn row(label: &str, desc: &str, control: AnyElement, cx: &App) -> impl IntoElement {
    let muted = cx.theme().muted_foreground;
    h_flex()
        .w_full()
        .items_center()
        .justify_between()
        .gap_6()
        .py_3()
        .child(
            v_flex()
                .gap_1()
                .min_w_0()
                .child(div().text_sm().child(label.to_string()))
                .child(div().text_xs().text_color(muted).child(desc.to_string())),
        )
        .child(control)
}

/// 右侧的文字输入框，固定宽度。
fn input_box(state: &Entity<InputState>, width: f32) -> impl IntoElement {
    div().w(px(width)).child(Input::new(state).small())
}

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

/// 外观卡片：浅色 / 深色 / 跟随系统。点击立即生效并保存。
fn theme_card(
    id: &'static str,
    label: &'static str,
    icon: Lucide,
    setting: ThemeSetting,
    current: ThemeSetting,
    entity: Entity<Workspace>,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();
    let selected = current == setting;
    div()
        .id(id)
        .w(px(124.0))
        .flex_shrink_0()
        .py_4()
        .rounded(px(10.0))
        .border_1()
        .border_color(if selected { theme.foreground } else { theme.border })
        .when(selected, |d| d.bg(theme.list_active))
        .cursor_pointer()
        .on_click(move |_, window, cx| {
            entity.update(cx, |ws, cx| ws.set_theme_setting(setting, window, cx));
        })
        .child(
            v_flex()
                .items_center()
                .gap_2()
                .child(Icon::new(icon).large())
                .child(div().text_sm().child(label)),
        )
}

/// 右侧内容区：标题 + 可滚动的内容。
fn page(title: &str, body: Vec<AnyElement>) -> impl IntoElement {
    v_flex()
        .flex_1()
        .min_w_0()
        .h(px(BODY_H))
        .px_6()
        .py_2()
        .child(div().text_base().font_weight(FontWeight::SEMIBOLD).child(title.to_string()))
        .child(
            v_flex()
                .id("settings-body")
                .overflow_y_scroll()
                .flex_1()
                .min_h_0()
                .children(body),
        )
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
        self.settings_page = SettingsPage::General;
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
    fn save_model_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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

    /// 「打开配置文件」：用系统默认程序打开 settings.json。
    fn open_settings_file(&self, cx: &mut App) {
        let path = crate::settings::settings_path();
        cx.open_url(&path.display().to_string());
    }
}

fn render_settings(entity: Entity<Workspace>, cx: &App) -> impl IntoElement {
    let ws = entity.read(cx);
    let page_now = ws.settings_page;
    let theme_setting = Settings::load().theme;
    let muted = cx.theme().muted_foreground;
    let nav_bg = cx.theme().muted;
    let radius = cx.theme().radius_lg;

    let body: Vec<AnyElement> = match page_now {
        SettingsPage::General => {
            let show_files = ws.show_files;
            vec![
                row(
                    "外观",
                    "选择界面的明暗",
                    h_flex()
                        .gap_3()
                        .child(theme_card("theme-light", "浅色", Lucide::Sun, ThemeSetting::Light, theme_setting, entity.clone(), cx))
                        .child(theme_card("theme-dark", "深色", Lucide::Moon, ThemeSetting::Dark, theme_setting, entity.clone(), cx))
                        .child(theme_card("theme-system", "跟随系统", Lucide::Monitor, ThemeSetting::System, theme_setting, entity.clone(), cx))
                        .into_any_element(),
                    cx,
                )
                .into_any_element(),
                row(
                    "启动时显示文件面板",
                    "打开应用时是否显示左侧的 logo 目录",
                    Switch::new("settings-show-files")
                        .checked(show_files)
                        .on_click({
                            let entity = entity.clone();
                            move |_, window, cx| entity.update(cx, |ws, cx| ws.toggle_files(window, cx))
                        })
                        .into_any_element(),
                    cx,
                )
                .into_any_element(),
            ]
        }
        SettingsPage::Model => match &ws.settings_form {
            None => vec![div().into_any_element()],
            Some(form) => vec![
                row("接口地址", "OpenAI 兼容接口的根地址，不带 /chat/completions", input_box(&form.base_url, 320.0).into_any_element(), cx).into_any_element(),
                row("模型", "模型名称", input_box(&form.model, 320.0).into_any_element(), cx).into_any_element(),
                row("API Key", "智谱或其他兼容服务的密钥", input_box(&form.api_key, 320.0).into_any_element(), cx).into_any_element(),
                row("最大工具轮数", "一轮对话里最多执行多少次工具调用", input_box(&form.max_rounds, 120.0).into_any_element(), cx).into_any_element(),
                row("温度", "0 到 2，越高回答越发散", input_box(&form.temperature, 120.0).into_any_element(), cx).into_any_element(),
                h_flex()
                    .w_full()
                    .justify_end()
                    .gap_2()
                    .py_3()
                    .child(
                        Button::new("settings-cancel")
                            .label("取消")
                            .on_click({
                                let entity = entity.clone();
                                move |_, window, cx| entity.update(cx, |ws, cx| ws.close_settings(window, cx))
                            }),
                    )
                    .child(
                        Button::new("settings-save")
                            .primary()
                            .label("保存")
                            .on_click({
                                let entity = entity.clone();
                                move |_, window, cx| entity.update(cx, |ws, cx| ws.save_model_settings(window, cx))
                            }),
                    )
                    .into_any_element(),
            ],
        },
        SettingsPage::About => {
            let path = crate::settings::settings_path().display().to_string();
            vec![
                row("版本", "OneLogo", div().text_sm().child(env!("CARGO_PKG_VERSION").to_string()).into_any_element(), cx).into_any_element(),
                row(
                    "设置文件",
                    "模型接口、工作区等设置都保存在这个文件里",
                    Button::new("about-open-file")
                        .outline()
                        .small()
                        .icon(Icon::new(Lucide::FileCog))
                        .label("打开配置文件")
                        .on_click({
                            let entity = entity.clone();
                            move |_, _, cx| entity.update(cx, |ws, cx| ws.open_settings_file(cx))
                        })
                        .into_any_element(),
                    cx,
                )
                .into_any_element(),
                div()
                    .py_3()
                    .text_xs()
                    .text_color(muted)
                    .child(path)
                    .into_any_element(),
            ]
        }
    };

    // 左侧导航通顶：从弹窗顶边一直到底边；标题行只在右侧内容列内
    h_flex()
        .w_full()
        .items_start()
        .child(
            v_flex()
                .w(px(NAV_W))
                .h_full()
                .flex_shrink_0()
                .p_2()
                .pt(px(16.0))
                .gap_0p5()
                .bg(nav_bg)
                .rounded_tl(radius)
                .rounded_bl(radius)
                .child(nav_item("nav-general", "通用", Lucide::Settings, page_now == SettingsPage::General, entity.clone(), SettingsPage::General))
                .child(nav_item("nav-model", "模型", Lucide::Sparkles, page_now == SettingsPage::Model, entity.clone(), SettingsPage::Model))
                .child(nav_item("nav-about", "关于", Lucide::Info, page_now == SettingsPage::About, entity.clone(), SettingsPage::About)),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                // 标题行：左边标题，右边「打开配置文件」；再右边是弹窗自带的关闭按钮
                .child(
                    h_flex()
                        .items_center()
                        .justify_between()
                        .pl(px(24.0))
                        .pr(px(40.0))
                        .pt(px(16.0))
                        .pb(px(8.0))
                        .child(
                            div()
                                .text_base()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child("设置"),
                        )
                        .child(
                            Button::new("settings-open-file")
                                .outline()
                                .small()
                                .label("打开配置文件")
                                .on_click({
                                    let entity = entity.clone();
                                    move |_, _, cx| entity.update(cx, |ws, cx| ws.open_settings_file(cx))
                                }),
                        ),
                )
                .child(match page_now {
                    SettingsPage::General => page("通用", body),
                    SettingsPage::Model => page("模型", body),
                    SettingsPage::About => page("关于", body),
                }),
        )
}
