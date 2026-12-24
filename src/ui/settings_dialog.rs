//! 设置弹窗：左侧导航（灰底通顶、组间细分隔线）+ 右侧设置页。
//! 右侧参考样式：分组小标题 + 圆角描边卡片，卡片内行与行之间用细线分隔。
//! 三页：「通用」（外观、文件面板）、「模型」（Agent 接口配置）、「关于」。

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{h_flex, v_flex, ActiveTheme, Icon, IndexPath, Sizable, WindowExt};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::agent::config::{ConfigErrors, LlmConfig};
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
    /// 附加请求参数（JSON 对象的文本）。
    pub extra_body: Entity<InputState>,
    pub theme: Entity<SelectState<Vec<String>>>,
    /// 主题下拉的事件订阅；表单丢弃时随之取消。
    pub theme_sub: Subscription,
    /// 输入框内容变化的订阅：保存时标出的错误，改对之后即时消失。
    pub change_subs: Vec<Subscription>,
    /// 点「保存」时校验出的错误，逐项显示在对应的输入框旁边。
    pub errors: ConfigErrors,
}

const DIALOG_W: f32 = 780.0;
const NAV_W: f32 = 176.0;
/// 弹窗内容的固定总高度：切换页面时弹窗大小不变，超出部分页内滚动。
/// 「模型」页的六个输入框（含附加请求参数）在这一高度下不用滚动就能看全；
/// 窗口比它矮时（窗口最小高度 680）弹窗跟着收矮。
const BODY_H: f32 = 640.0;
/// 弹窗上下至少各留的空白。
const BODY_MARGIN: f32 = 24.0;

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

/// 带占位文字的输入框：留空时显示的例子就是可以照着填的内容。
fn new_input_hinted(
    window: &mut Window,
    cx: &mut Context<Workspace>,
    value: &str,
    hint: &str,
) -> Entity<InputState> {
    let state = cx.new(|cx| InputState::new(window, cx).placeholder(hint.to_string()));
    state.update(cx, |s, cx| s.set_value(value.to_string(), window, cx));
    state
}

/// 卡片内的一行：左边标签和说明，右边控件。
fn row(label: &str, desc: &str, control: AnyElement, cx: &App) -> AnyElement {
    field_row(label, desc, None, control, cx)
}

/// 带校验状态的行：出错时说明文字换成红色的错误提示（前面带图标，不只靠颜色区分），
/// 和 gpui-component 表单字段（`Field::error`）的做法一致，只是保留这里的行内布局。
fn field_row(
    label: &str,
    desc: &str,
    error: Option<&str>,
    control: AnyElement,
    cx: &App,
) -> AnyElement {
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
                .child(match error {
                    Some(error) => h_flex()
                        .min_w_0()
                        .gap_1()
                        .text_xs()
                        .text_color(cx.theme().danger)
                        .child(Icon::new(Lucide::CircleX).xsmall())
                        .child(div().min_w_0().child(error.to_string()))
                        .into_any_element(),
                    None => div()
                        .text_xs()
                        .text_color(muted)
                        .child(desc.to_string())
                        .into_any_element(),
                }),
        )
        .child(control)
        .into_any_element()
}

/// 表单各项输入框里的原文（去掉首尾空白）：地址、模型、密钥、最大轮数、温度、附加请求参数。
fn form_values(form: &SettingsForm, cx: &App) -> [String; 6] {
    let text = |s: &Entity<InputState>| s.read(cx).value().trim().to_string();
    [
        text(&form.base_url),
        text(&form.model),
        text(&form.api_key),
        text(&form.max_rounds),
        text(&form.temperature),
        text(&form.extra_body),
    ]
}

/// 校验表单里的地址、模型、最大轮数、温度和附加请求参数（密钥不校验）。
fn form_errors(values: &[String; 6]) -> ConfigErrors {
    LlmConfig::validate(&values[0], &values[1], &values[3], &values[4], &values[5])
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
/// 外面的容器带 id 并登记到界面查询里，脚本检查才能按名称找到并点进每个输入框。
fn input_box(id: &'static str, state: &Entity<InputState>, width: f32) -> impl IntoElement {
    div()
        .id(id)
        .test_support()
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
        // 登记到界面查询里，脚本和读屏软件才能按名称找到它（它们不是 Button 组件）
        .test_support()
        .w_full()
        .h(px(36.0))
        .px_2()
        .flex()
        .items_center()
        .gap_2()
        .rounded(px(8.0))
        .cursor_pointer()
        // 读屏软件和脚本驱动靠角色与名称找到这些导航项（它们不是 Button 组件）
        .role(Role::Button)
        .aria_label(label)
        .aria_selected(selected)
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

/// 右侧内容区：标题 + 可滚动的内容 + 固定在底部的页脚（操作按钮不随内容滚动，
/// 内容再多也不会被挤到可视范围之外）。
fn page(title: &str, body: Vec<AnyElement>, footer: Option<AnyElement>) -> impl IntoElement {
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
        .children(footer)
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
        let base_url = new_input(window, cx, &cfg.base_url, false);
        let model = new_input(window, cx, &cfg.model, false);
        let max_rounds = new_input(window, cx, &cfg.max_tool_rounds.to_string(), false);
        let temperature = new_input(window, cx, &format!("{:.2}", cfg.temperature), false);
        let extra_body = new_input_hinted(
            window,
            cx,
            &cfg.extra_body,
            r#"例如 {"reasoning_effort":"none"}"#,
        );
        // 保存时标出的错误不会一直留着：用户改了任意一项就重新校验
        let change_subs = [&base_url, &model, &max_rounds, &temperature, &extra_body]
            .into_iter()
            .map(|state| {
                cx.subscribe_in(state, window, |ws, _, ev: &InputEvent, _, cx| {
                    if matches!(ev, InputEvent::Change) {
                        ws.revalidate_settings(cx);
                    }
                })
            })
            .collect();
        self.settings_form = Some(SettingsForm {
            base_url,
            model,
            api_key,
            max_rounds,
            temperature,
            extra_body,
            theme,
            theme_sub,
            change_subs,
            errors: ConfigErrors::default(),
        });
        self.settings_page = SettingsPage::General;
        let entity = cx.entity();
        window.open_dialog(cx, move |dialog, window, cx| {
            // 窗口不够高时弹窗跟着收矮，内容在页内滚动，不会探出窗口
            let body_h = (f32::from(window.viewport_size().height) - 2.0 * BODY_MARGIN)
                .min(BODY_H)
                .max(320.0);
            dialog
                .w(px(DIALOG_W))
                .centered()
                .p_0()
                .keyboard(true)
                .overlay_closable(true)
                .close_button(true)
                // 弹窗里的回车就是它的「确认」：模型页等同于点「保存」，其他页只是关窗
                .on_ok({
                    let entity = entity.clone();
                    move |_, window, cx| {
                        entity.update(cx, |ws, cx| ws.settings_confirm(window, cx));
                        false
                    }
                })
                .child(render_settings(entity.clone(), body_h, cx))
        });
        cx.notify();
    }

    /// 回车确认：模型页走「保存」（有填写错误就留在弹窗里逐项标出）；其他页没有要保存的内容，只是关窗。
    /// 关窗由这两个方法自己完成，所以告诉弹窗不必再关（见 `open_settings` 的 `on_ok`）。
    fn settings_confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings_page == SettingsPage::Model {
            self.save_model_settings(window, cx);
        } else {
            self.close_settings(window, cx);
        }
    }

    fn close_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings_form = None;
        window.close_dialog(cx);
        cx.notify();
    }

    /// 读取表单写入 settings.json，并立即应用到当前会话（无需重启）。
    /// 有填写错误时留在弹窗里，逐项标出错误，光标落到第一个出错的输入框。
    fn save_model_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &self.settings_form else { return };
        let values = form_values(form, cx);
        let errors = form_errors(&values);
        // 第一个出错的输入框（保存时把光标移过去）
        let first_invalid = [
            (&form.base_url, &errors.base_url),
            (&form.model, &errors.model),
            (&form.max_rounds, &errors.max_tool_rounds),
            (&form.temperature, &errors.temperature),
            (&form.extra_body, &errors.extra_body),
        ]
        .into_iter()
        .find_map(|(state, error)| error.as_ref().map(|_| state.clone()));
        let Some(form) = self.settings_form.as_mut() else { return };
        if !errors.is_empty() {
            form.errors = errors;
            cx.notify();
            if let Some(state) = first_invalid {
                state.update(cx, |s, cx| s.focus(window, cx));
            }
            return;
        }
        let [base_url, model, api_key, max_rounds, temperature, extra_body] = values;
        let cfg = LlmConfig {
            // 两项数值已通过校验，解析失败只会出现在被环境变量改写之后，那时沿用默认值
            max_tool_rounds: max_rounds.parse().unwrap_or(200),
            temperature: temperature.parse().unwrap_or(0.6),
            base_url: base_url.trim_end_matches('/').to_string(),
            model,
            api_key,
            extra_body,
        };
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

    /// 表单内容变化后重新校验。只在保存时已经标出错误的情况下进行：
    /// 改对的错误即时消失，还没点过保存时不主动报错。
    fn revalidate_settings(&mut self, cx: &mut Context<Self>) {
        let Some(form) = &self.settings_form else { return };
        if form.errors.is_empty() {
            return;
        }
        let errors = form_errors(&form_values(form, cx));
        if let Some(form) = self.settings_form.as_mut() {
            if form.errors != errors {
                form.errors = errors;
                cx.notify();
            }
        }
    }
}

fn render_settings(entity: Entity<Workspace>, body_h: f32, cx: &App) -> impl IntoElement {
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
            Some(form) => {
                let errors = &form.errors;
                let field = |label, desc, error: Option<&str>, id, state, width| {
                    field_row(
                        label,
                        desc,
                        error,
                        input_box(id, state, width).into_any_element(),
                        cx,
                    )
                };
                vec![
                section(
                    "模型接口",
                    card(
                        vec![
                            field("模型地址", "OpenAI 兼容接口根地址", errors.base_url.as_deref(), "settings-base-url", &form.base_url, 360.0),
                            field("模型", "模型名称", errors.model.as_deref(), "settings-model", &form.model, 320.0),
                            row("API Key", "智谱或其他兼容服务的密钥", input_box("settings-api-key", &form.api_key, 320.0).into_any_element(), cx),
                        ],
                        cx,
                    ),
                    cx,
                ),
                section(
                    "高级",
                    card(
                        vec![
                            field("最大工具轮数", "一轮对话里最多执行多少次工具调用", errors.max_tool_rounds.as_deref(), "settings-max-rounds", &form.max_rounds, 120.0),
                            field("温度", "0 到 2，越高回答越发散", errors.temperature.as_deref(), "settings-temperature", &form.temperature, 120.0),
                            field(
                                "附加请求参数",
                                "JSON 对象；留空表示不附加",
                                errors.extra_body.as_deref(),
                                "settings-extra-body",
                                &form.extra_body,
                                320.0,
                            ),
                        ],
                        cx,
                    ),
                    cx,
                ),
                ]
            }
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

    // 「模型」页的操作按钮固定在弹窗底部，不跟着内容滚动：内容再长也在可视范围内
    let footer = (page_now == SettingsPage::Model && ws.settings_form.is_some()).then(|| {
        h_flex()
            .w_full()
            .justify_end()
            .gap_2()
            .pt_3()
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
            .into_any_element()
    });

    // 左侧导航通顶：从弹窗顶边一直到底边，仅靠背景色区分；组间用短横线分隔。
    // 总高度固定，内容多的页面在页内滚动，弹窗不随之变高。
    h_flex()
        .w_full()
        .h(px(body_h))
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
                    SettingsPage::General => page("通用", body, footer),
                    SettingsPage::Model => page("模型", body, footer),
                    SettingsPage::About => page("关于", body, footer),
                }),
        )
}
