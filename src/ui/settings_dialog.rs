//! 设置弹窗：左侧导航（灰底通顶、组间细分隔线）+ 右侧设置页。
//! 右侧参考样式：分组小标题 + 圆角描边卡片，卡片内行与行之间用细线分隔。
//! 三页：「通用」（外观、文件面板）、「模型」（Agent 接口配置）、「关于」。

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{h_flex, v_flex, ActiveTheme, Icon, IndexPath, Sizable, WindowExt};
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

/// 「模型」页的输入框状态 + 「通用」页的主题下拉。
pub struct SettingsForm {
    pub base_url: Entity<InputState>,
    pub model: Entity<InputState>,
    pub api_key: Entity<InputState>,
    pub max_rounds: Entity<InputState>,
    pub temperature: Entity<InputState>,
    pub theme: Entity<SelectState<Vec<String>>>,
    /// 主题下拉的事件订阅；表单丢弃时随之取消。
    pub theme_sub: Subscription,
}

const DIALOG_W: f32 = 780.0;
const NAV_W: f32 = 176.0;
/// 弹窗内容固定总高度：切换页面时弹窗大小不变，超出部分页内滚动。
const BODY_H: f32 = 520.0;

const THEME_OPTIONS: [&str; 3] = ["浅色", "深色", "跟随系统"];

fn theme_index(setting: ThemeSetting) -> usize {
    match setting {
        ThemeSetting::Light => 0,
        ThemeSetting::Dark => 1,
        ThemeSetting::System => 2,
    }
}

fn theme_from_label(label: &str) -> ThemeSetting {
    match label {
        "深色" => ThemeSetting::Dark,
        "跟随系统" => ThemeSetting::System,
        _ => ThemeSetting::Light,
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

/// 卡片内的一行：左边标签和说明，右边控件。
fn row(label: &str, desc: &str, control: AnyElement, cx: &App) -> AnyElement {
    let muted = cx.theme().muted_foreground;
    h_flex()
        .w_full()
        .items_center()
        .justify_between()
        .gap_6()
        .px_4()
        .py_3()
        .child(
            v_flex()
                .gap_1()
                .min_w_0()
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .child(label.to_string()),
                )
                .child(div().text_xs().text_color(muted).child(desc.to_string())),
        )
        .child(control)
        .into_any_element()
}

/// 分组卡片：圆角描边，行与行之间细线分隔。
fn card(rows: Vec<AnyElement>, cx: &App) -> AnyElement {
    let border = cx.theme().border;
    let mut d = div()
        .w_full()
        .border_1()
        .border_color(border)
        .rounded(px(12.0))
        .overflow_hidden();
    for (i, r) in rows.into_iter().enumerate() {
        if i > 0 {
            d = d.child(div().h_px().w_full().bg(border));
        }
        d = d.child(r);
    }
    d.into_any_element()
}

/// 分组：小标题 + 卡片。
fn section(label: &str, content: AnyElement, cx: &App) -> AnyElement {
    v_flex()
        .gap_2()
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(label.to_string()),
        )
        .child(content)
        .into_any_element()
}

/// 右侧的文字输入框，固定宽度且不参与压缩（宽度让给输入框，说明文字在左侧换行）。
fn input_box(state: &Entity<InputState>, width: f32) -> impl IntoElement {
    div()
        .w(px(width))
        .flex_shrink_0()
        .child(Input::new(state).small())
}

/// 导航行：内容居左；选中项白底圆角、无边框。
fn nav_item(
    id: &'static str,
    label: &'static str,
    icon: Lucide,
    selected: bool,
    entity: Entity<Workspace>,
    page: SettingsPage,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    div()
        .id(id)
        .w_full()
        .h(px(36.0))
        .px_2()
        .flex()
        .items_center()
        .gap_2()
        .rounded(px(8.0))
        .cursor_pointer()
        .when(selected, |d| d.bg(theme.background))
        .on_click(move |_, _, cx| {
            entity.update(cx, |ws, cx| {
                ws.settings_page = page;
                cx.notify();
            })
        })
        .child(Icon::new(icon))
        .child(div().text_sm().child(label))
        .into_any_element()
}

/// 右侧内容区：标题 + 可滚动的内容。
fn page(title: &str, body: Vec<AnyElement>) -> impl IntoElement {
    v_flex()
        .flex_1()
        .min_h_0()
        .min_w_0()
        .px_6()
        .pt(px(16.0))
        .pb_4()
        .child(div().text_base().font_weight(FontWeight::SEMIBOLD).child(title.to_string()))
        .child(
            v_flex()
                .id("settings-body")
                .overflow_y_scroll()
                .flex_1()
                .min_h_0()
                .gap_4()
                .pt_2()
                .children(body),
        )
}

impl Workspace {
    /// 打开设置弹窗；输入框用当前配置填充。
    pub fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let cfg = self.cfg.clone();
        let api_key = new_input(window, cx, &cfg.api_key, true);
        let theme = cx.new(|cx| {
            SelectState::new(
                THEME_OPTIONS.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
                Some(IndexPath::new(theme_index(Settings::load().theme))),
                window,
                cx,
            )
        });
        let theme_sub = cx.subscribe_in(&theme, window, |ws, _, ev: &SelectEvent<Vec<String>>, window, cx| {
            if let SelectEvent::Confirm(Some(label)) = ev {
                ws.set_theme_setting(theme_from_label(label), window, cx);
            }
        });
        self.settings_form = Some(SettingsForm {
            base_url: new_input(window, cx, &cfg.base_url, false),
            model: new_input(window, cx, &cfg.model, false),
            api_key,
            max_rounds: new_input(window, cx, &cfg.max_tool_rounds.to_string(), false),
            temperature: new_input(window, cx, &format!("{:.2}", cfg.temperature), false),
            theme,
            theme_sub,
        });
        self.settings_page = SettingsPage::General;
        let entity = cx.entity();
        window.open_dialog(cx, move |dialog, _window, cx| {
            dialog
                .w(px(DIALOG_W))
                .centered()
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
            max_tool_rounds: text(&form.max_rounds).parse().unwrap_or(200),
            temperature: text(&form.temperature).parse().unwrap_or(0.6),
        };
        cfg.temperature = cfg.temperature.clamp(0.0, 2.0);
        if cfg.base_url.is_empty() || cfg.model.is_empty() {
            window.push_notification(
                gpui_kit::component::notification::Notification::error("模型地址和模型名不能为空"),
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

fn render_settings(entity: Entity<Workspace>, cx: &App) -> impl IntoElement {
    let ws = entity.read(cx);
    let page_now = ws.settings_page;
    let show_files = ws.show_files;
    let muted = cx.theme().muted_foreground;
    let nav_bg = cx.theme().muted;
    let border = cx.theme().border;
    let radius = cx.theme().radius_lg;

    let body: Vec<AnyElement> = match page_now {
        SettingsPage::General => match &ws.settings_form {
            None => vec![],
            Some(form) => vec![
                section(
                    "外观",
                    card(
                        vec![row(
                            "主题",
                            "浅色、深色，或与系统保持一致",
                            div()
                                .w(px(160.0))
                                .child(Select::new(&form.theme))
                                .into_any_element(),
                            cx,
                        )],
                        cx,
                    ),
                    cx,
                ),
                section(
                    "其他",
                    card(
                        vec![row(
                            "启动时显示文件面板",
                            "打开应用时是否显示左侧的 logo 目录",
                            Switch::new("settings-show-files")
                                .checked(show_files)
                                .on_click({
                                    let entity = entity.clone();
                                    move |_, window, cx| {
                                        entity.update(cx, |ws, cx| ws.toggle_files(window, cx))
                                    }
                                })
                                .into_any_element(),
                            cx,
                        )],
                        cx,
                    ),
                    cx,
                ),
            ],
        },
        SettingsPage::Model => match &ws.settings_form {
            None => vec![],
            Some(form) => vec![
                section(
                    "模型接口",
                    card(
                        vec![
                            row("模型地址", "OpenAI 兼容接口根地址", input_box(&form.base_url, 360.0).into_any_element(), cx),
                            row("模型", "模型名称", input_box(&form.model, 320.0).into_any_element(), cx),
                            row("API Key", "智谱或其他兼容服务的密钥", input_box(&form.api_key, 320.0).into_any_element(), cx),
                        ],
                        cx,
                    ),
                    cx,
                ),
                section(
                    "高级",
                    card(
                        vec![
                            row("最大工具轮数", "一轮对话里最多执行多少次工具调用", input_box(&form.max_rounds, 120.0).into_any_element(), cx),
                            row("温度", "0 到 2，越高回答越发散", input_box(&form.temperature, 120.0).into_any_element(), cx),
                        ],
                        cx,
                    ),
                    cx,
                ),
                h_flex()
                    .w_full()
                    .justify_end()
                    .gap_2()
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
            vec![section(
                "关于",
                card(
                    vec![
                        row(
                            "版本",
                            "OneLogo",
                            div().text_sm().child(env!("CARGO_PKG_VERSION").to_string()).into_any_element(),
                            cx,
                        ),
                        row(
                            "设置文件",
                            "模型接口、工作区等设置都保存在这个文件里",
                            div().text_xs().text_color(muted).child(path).into_any_element(),
                            cx,
                        ),
                    ],
                    cx,
                ),
                cx,
            )]
        }
    };

    // 左侧导航通顶：从弹窗顶边一直到底边，仅靠背景色区分；组间用短横线分隔。
    // 总高度固定，内容多的页面在页内滚动，弹窗不随之变高。
    h_flex()
        .w_full()
        .h(px(BODY_H))
        .items_stretch()
        .child(
            v_flex()
                .w(px(NAV_W))
                .h_full()
                .flex_shrink_0()
                .px_3()
                .pt(px(16.0))
                .pb_3()
                .gap_1()
                .bg(nav_bg)
                .rounded_tl(radius)
                .rounded_bl(radius)
                .child(nav_item("nav-general", "通用", Lucide::Settings, page_now == SettingsPage::General, entity.clone(), SettingsPage::General, cx))
                .child(nav_item("nav-model", "模型", Lucide::Sparkles, page_now == SettingsPage::Model, entity.clone(), SettingsPage::Model, cx))
                .child(div().h_px().w_full().bg(border).my_1())
                .child(nav_item("nav-about", "关于", Lucide::Info, page_now == SettingsPage::About, entity.clone(), SettingsPage::About, cx)),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .pt(px(8.0))
                .child(match page_now {
                    SettingsPage::General => page("通用", body),
                    SettingsPage::Model => page("模型", body),
                    SettingsPage::About => page("关于", body),
                }),
        )
}
