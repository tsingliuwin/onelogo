//! Agent 对话面板：消息流、工具活动、输入框与发送/停止。

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{InputGroup, InputGroupAddon, InputGroupAddonAlignment, InputGroupButton, Textarea};
use gpui_kit::component::text::TextView;
use gpui_kit::component::{h_flex, v_flex, ActiveTheme, FocusableExt, Icon, Selectable, Sizable, WindowExt};
use futures::StreamExt;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::agent::llm::Message;
use crate::agent::session::{self, AgentEvent, TurnInput};
use crate::ui::workspace::Workspace;

/// 面板里显示的一条消息。
#[derive(Clone, Debug, PartialEq)]
pub enum ChatItem {
    User(String),
    Assistant {
        text: String,
        streaming: bool,
    },
    Tool {
        name: String,
        args: String,
        /// None = 进行中。
        ok: Option<bool>,
        summary: String,
    },
    Error(String),
    /// 进度提示（限流重试等），灰字一行。
    Notice(String),
    /// 分隔线：其上的早期对话已被压缩为摘要（展示保留全部历史）。
    Compacted,
}

/// 对话记录滚动区的元素 id（滚动句柄按它保存）。
const CHAT_LOG_ID: &str = "chat-log";

/// 空状态展示的三个示例需求，点击即填入输入框。
const EXAMPLES: [&str; 3] = [
    "用重叠圆阵设计咖啡品牌的极简标志",
    "黄金圆螺线构图，蓝金配色",
    "为科技公司设计对称几何标志",
];

/// 把 JSON 参数压成一行短文本。
fn compact_args(args: &serde_json::Value) -> String {
    let s = args.to_string();
    if s.chars().count() > 90 {
        let cut: String = s.chars().take(87).collect();
        format!("{cut}…")
    } else {
        s
    }
}

/// 展示行重建器：把消息逐条转成 ChatItem，工具行按 assistant.tool_calls 与
/// 后续 tool 消息的先后顺序配对补上执行结果。
#[derive(Default)]
struct Rebuilder {
    items: Vec<ChatItem>,
    /// 已压入但还没等到 tool 结果的工具行下标。
    pending_tools: std::collections::VecDeque<usize>,
}

impl Rebuilder {
    fn feed(&mut self, m: &Message) {
        match m.role.as_str() {
            "user" => self.items.push(ChatItem::User(m.content.clone())),
            "assistant" => {
                if !m.content.is_empty() {
                    self.items.push(ChatItem::Assistant {
                        text: m.content.clone(),
                        streaming: false,
                    });
                }
                for tc in m.tool_calls.iter().flatten() {
                    self.pending_tools.push_back(self.items.len());
                    self.items.push(ChatItem::Tool {
                        name: tc.function.name.clone(),
                        args: compact_args(&tc.args().unwrap_or(serde_json::json!({}))),
                        ok: None,
                        summary: String::new(),
                    });
                }
            }
            "tool" => {
                let payload: serde_json::Value =
                    serde_json::from_str(&m.content).unwrap_or_default();
                let ok = !payload.get("error").filter(|e| !e.is_null()).is_some();
                let summary = session::summarize(&payload);
                if let Some(i) = self.pending_tools.pop_front() {
                    if let Some(ChatItem::Tool { ok: slot, summary: sum, .. }) =
                        self.items.get_mut(i)
                    {
                        *slot = Some(ok);
                        *sum = summary;
                    }
                }
            }
            // 系统提示词不展示
            _ => {}
        }
    }
}

/// 打开项目文件时，从会话文件的全部消息重建聊天面板的展示行（完整历史，不因压缩丢失）。
/// `dividers` 是插入「已压缩」分隔线的位置（压缩点）。
pub fn items_from_display(display: &[Message], dividers: &[usize]) -> Vec<ChatItem> {
    let mut r = Rebuilder::default();
    for (i, m) in display.iter().enumerate() {
        if dividers.contains(&i) {
            r.items.push(ChatItem::Compacted);
        }
        r.feed(m);
    }
    r.items
}

/// 从消息列表重建展示行（无压缩分隔线时的便捷入口）。
pub fn items_from_messages(messages: &[Message]) -> Vec<ChatItem> {
    let mut r = Rebuilder::default();
    for m in messages {
        r.feed(m);
    }
    r.items
}

impl Workspace {
    pub fn chat_send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.agent_busy {
            return;
        }
        let text = self.chat_input.read(cx).value().trim().to_string();
        if text.is_empty() {
            return;
        }
        if !self.cfg.is_configured() {
            let path = self.cfg_path.as_ref().map(|p| p.display().to_string()).unwrap_or_default();
            window.push_notification(
                gpui_kit::component::notification::Notification::error(format!(
                    "尚未配置模型接口：请在 {path} 中填写 api_key（或设置环境变量 ONELOGO_API_KEY）后重启应用。"
                )),
                cx,
            );
            return;
        }
        self.chat_input.update(cx, |s, cx| s.set_value("", window, cx));
        // 草稿画布在用户发出第一句话时落盘成文件（用消息内容起名）
        self.persist_draft(&text, window, cx);
        self.chat.push(ChatItem::User(text.clone()));
        self.chat.push(ChatItem::Assistant {
            text: String::new(),
            streaming: true,
        });
        self.scroll_chat_to_bottom();

        // 整个 Agent 回合作为一步撤销；若最终文档没变则撤回这条记录
        let before = self.doc.clone();
        self.history.record(before.clone());
        self.agent_before = Some(before);

        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.agent_cancel = Some(cancel.clone());
        let rx = session::spawn_turn(
            self.cfg.clone(),
            TurnInput {
                user_message: text,
                history: session::trim_history(&self.chat_messages),
                summary: self.chat_summary.clone(),
                doc_path: self.file_path.clone(),
                compact_after: None,
            },
            self.doc.clone(),
            cancel,
        );
        self.agent_busy = true;
        cx.spawn_in(window, async move |this, cx| {
            let mut rx = rx;
            while let Some(ev) = rx.next().await {
                if this.update_in(cx, |ws, window, cx| ws.on_agent_event(ev, window, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
    }

    /// 下一次布局时滚到对话记录底部（GPUI 内置：偏移为负值，由滚动容器在 prepaint 时钳位）。
    fn scroll_chat_to_bottom(&mut self) {
        self.chat_scroll.scroll_to_bottom();
    }

    fn on_agent_event(&mut self, ev: AgentEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            AgentEvent::TextDelta(s) => {
                // 工具调用之后模型会开始新一轮回复：此时最后一条是工具行，需要新开一条助手消息
                let streaming_last = matches!(self.chat.last(), Some(ChatItem::Assistant { streaming: true, .. }));
                if !streaming_last {
                    self.chat.push(ChatItem::Assistant {
                        text: String::new(),
                        streaming: true,
                    });
                }
                if let Some(ChatItem::Assistant { text, streaming }) = self.chat.last_mut() {
                    *streaming = true;
                    text.push_str(&s);
                }
            }
            AgentEvent::ToolStart { name, args } => {
                self.finish_streaming();
                self.chat.push(ChatItem::Tool {
                    name,
                    args: compact_args(&args),
                    ok: None,
                    summary: String::new(),
                });
            }
            AgentEvent::ToolEnd { ok, summary } => {
                if let Some(ChatItem::Tool { ok: slot, summary: sum, .. }) = self.chat.last_mut() {
                    *slot = Some(ok);
                    *sum = summary;
                }
            }
            AgentEvent::Notice(note) => {
                // 开场还没收到文字的空助手气泡先撤掉，避免留一条空消息
                if matches!(self.chat.last(), Some(ChatItem::Assistant { streaming: true, text }) if text.is_empty())
                {
                    self.chat.pop();
                }
                self.chat.push(ChatItem::Notice(note));
            }
            AgentEvent::Compacted(_) => {
                // 压缩发生在回合开始：分隔线要插在本回合用户消息之前（其上的历史已被压缩）
                if matches!(self.chat.last(), Some(ChatItem::Assistant { streaming: true, text }) if text.is_empty())
                {
                    self.chat.pop();
                }
                let last = self.chat.pop();
                self.chat.push(ChatItem::Compacted);
                if let Some(last) = last {
                    self.chat.push(last);
                }
            }
            AgentEvent::DocChanged(doc) => {
                self.doc = doc;
                self.dirty = true;
                self.hover_face = None;
                self.hover_shape = None;
                self.sync_selection();
            }
            AgentEvent::Done { messages, summary, .. } => {
                self.finish_streaming();
                // 去掉系统提示词（摘要单独保存，下一回合由 run_turn 并入提示词）
                self.chat_messages = messages.into_iter().filter(|m| m.role != "system").collect();
                self.chat_summary = summary;
                self.agent_finish(window, cx);
            }
            AgentEvent::Error(e) => {
                self.finish_streaming();
                self.chat.push(ChatItem::Error(e));
                self.agent_finish(window, cx);
            }
        }
        self.scroll_chat_to_bottom();
        cx.notify();
    }

    fn finish_streaming(&mut self) {
        if let Some(ChatItem::Assistant { streaming, text, .. }) = self.chat.last_mut() {
            if *streaming && text.is_empty() {
                *text = "（无文字说明）".to_string();
            }
            *streaming = false;
        }
    }

    fn agent_finish(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.agent_busy = false;
        self.agent_cancel = None;
        // 文档没变就不留撤销记录
        let mut changed = false;
        if let Some(before) = self.agent_before.take() {
            if self.doc == before {
                self.history.pop_last_record();
            } else {
                changed = true;
            }
        }
        // 从草稿落成的文件由应用代管：agent 改完就写回，画布和文件始终一致
        if changed && self.auto_save {
            if let Some(path) = self.file_path.clone() {
                self.write_project(&path, window, cx);
            }
        }
    }

    pub fn chat_stop(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if let Some(c) = &self.agent_cancel {
            c.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        self.agent_busy = false;
        self.finish_streaming();
        cx.notify();
    }

    pub fn chat_clear(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if self.agent_busy {
            self.chat_stop(_window, cx);
        }
        self.chat.clear();
        self.chat_messages.clear();
        self.chat_summary = None;
        // 会话文件一并清空（保留文件本身，等待新对话追加）
        if let Some(path) = self.file_path.clone() {
            let _ = crate::agent::session_store::rewrite(&path, &[]);
        }
        cx.notify();
    }

    pub fn render_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _ = window;
        let theme = cx.theme();
        // 对话面板和左侧文件面板一样用白底，与中间浅灰的画布区分；
        // 输入框用画布同款浅灰，与白底面板区分，所以不需要边框
        let (muted, bg, input_bg) = (theme.muted_foreground, theme.background, theme.sidebar);
        let busy = self.agent_busy;
        let configured = self.cfg.is_configured();

        let items: Vec<AnyElement> = self.chat.iter().enumerate().map(|(idx, item)| match item {
            ChatItem::User(text) => h_flex()
                .justify_end()
                .child(
                    div()
                        .max_w(px(520.0))
                        .px_3()
                        .py_1()
                        .rounded(px(10.0))
                        .bg(theme.primary)
                        .text_color(theme.primary_foreground)
                        .text_sm()
                        .child(text.clone()),
                )
                .into_any_element(),
            ChatItem::Assistant { text, streaming } => v_flex()
                .gap_1()
                .child(div().text_sm().child(TextView::markdown(
                    // 每条消息唯一 id（无障碍树要求节点路径唯一）
                    ElementId::NamedInteger("chat-md".into(), idx as u64),
                    text.clone(),
                )))
                .when(*streaming, |d| {
                    d.child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child("正在思考…"),
                    )
                })
                .into_any_element(),
            ChatItem::Tool { name, args, ok, summary } => {
                let (icon, color) = match ok {
                    Some(true) => (Lucide::Check, theme.success),
                    Some(false) => (Lucide::CircleX, theme.danger),
                    None => (Lucide::LoaderCircle, muted),
                };
                h_flex()
                    .items_start()
                    .gap_1()
                    .text_xs()
                    .text_color(muted)
                    .child(Icon::new(icon).xsmall().text_color(color))
                    .child(div().font_weight(FontWeight::SEMIBOLD).text_color(theme.foreground).child(name.clone()))
                    .child(div().min_w_0().text_ellipsis().child(args.clone()))
                    .when(!summary.is_empty(), |d| {
                        d.child(div().text_color(color).child(summary.clone()))
                    })
                    .into_any_element()
            }
            ChatItem::Error(e) => h_flex()
                .items_start()
                .gap_1()
                .text_xs()
                .text_color(theme.danger)
                .child(Icon::new(Lucide::CircleX).xsmall())
                .child(e.clone())
                .into_any_element(),
            ChatItem::Notice(note) => h_flex()
                .items_start()
                .gap_1()
                .text_xs()
                .text_color(muted)
                .child(Icon::new(Lucide::Hourglass).xsmall())
                .child(note.clone())
                .into_any_element(),
            ChatItem::Compacted => h_flex()
                .items_center()
                .gap_2()
                .py_1()
                .child(div().flex_1().h_px().bg(theme.border))
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child("以上早期对话已压缩为摘要"),
                )
                .child(div().flex_1().h_px().bg(theme.border))
                .into_any_element(),
        }).collect();

        let model = self.cfg.model.clone();
        // 消息流：有对话时是滚动日志；空时居中三个示例，点击即填入输入框
        let body = if items.is_empty() {
            v_flex()
                .flex_1()
                .min_h_0()
                .items_center()
                .justify_center()
                .gap_2()
                .p_3()
                .child(div().text_xs().text_color(muted).child("点一个试试："))
                .children(EXAMPLES.iter().enumerate().map(|(i, text)| {
                    let text = (*text).to_string();
                    Button::new(ElementId::NamedInteger("ex".into(), i as u64))
                        .outline()
                        .xsmall()
                        .label(text.clone())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.chat_input.update(cx, |s, cx| s.set_value(text.clone(), window, cx));
                            this.chat_input.update(cx, |s, cx| s.focus(window, cx));
                        }))
                }))
                .into_any_element()
        } else {
            v_flex()
                .id(CHAT_LOG_ID)
                .track_scroll(&self.chat_scroll)
                .overflow_y_scroll()
                .flex_1()
                .min_h_0()
                .p_3()
                .gap_2()
                .children(items)
                .into_any_element()
        };

        // 输入框：模型名 + 发送/停止按钮都在框内右下；焦点不加粗边框
        let entity = cx.entity();
        // 简易模式开关：发送按钮左边（完整面板里）
        let mode_entity = cx.entity();
        let chat_mode = InputGroupButton::new("chat-mode")
            .icon(Icon::new(Lucide::MessageSquare))
            .selected(self.chat_simple)
            .tooltip("对话简易模式：收起面板，画布底部胶囊输入")
            .on_click(move |_, window, cx| {
                mode_entity.update(cx, |ws, cx| ws.toggle_chat_mode(window, cx));
            });
        let send = if busy {
            InputGroupButton::new("chat-send")
                .icon(Icon::new(Lucide::Square))
                .tooltip("停止 (Esc)")
                .on_click(move |_, window, cx| {
                    entity.update(cx, |ws, cx| ws.chat_stop(window, cx));
                })
        } else {
            InputGroupButton::new("chat-send")
                .icon(Icon::new(Lucide::SendHorizontal))
                .tooltip("发送 (Enter)")
                .on_click(move |_, window, cx| {
                    entity.update(cx, |ws, cx| ws.chat_send(window, cx));
                })
        };
        // 完全用 InputGroup 自带的布局：多行文本在上，底部附加物行放模型名 + 模式开关 + 发送按钮。
        // 不手动叠浮层、不手动调内边距。
        let model_text = if configured { model } else { "未配置模型".to_string() };
        let input = div().p_2().child(
            InputGroup::new("chat-input")
                .w_full()
                .focus_ring(false)
                .border_0()
                .bg(input_bg)
                .input(Textarea::new(&self.chat_input).min_h(px(96.0)).max_h(px(200.0)))
                .addon(
                    InputGroupAddon::new("chat-send-row")
                        .align(InputGroupAddonAlignment::BlockEnd)
                        // 压缩底部行：去掉上下默认内边距，只留 4px 底距；发送按钮贴右（2px）
                        .py_0()
                        .pb(px(4.0))
                        .pr(px(2.0))
                        .child(div().text_xs().text_color(muted).child(model_text))
                        .child(div().flex_1())
                        .child(chat_mode)
                        .child(send),
                ),
        );

        v_flex()
            .size_full()
            .min_h_0()
            .bg(bg)
            .child(body)
            .child(input)
    }

    /// 简易模式：画布底部悬浮的胶囊输入框（单行外观，输入多行时自动加高），
    /// 上方一行实时显示流式输出 / 执行中的工具 / 错误。共享同一个输入框状态与发送逻辑。
    pub fn render_simple_chat(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (popover, muted, danger) = (theme.popover, theme.muted_foreground, theme.danger);
        let busy = self.agent_busy;

        // 上方一行：最近的活动。流式文字 > 执行中的工具 > 错误 > 思考中
        let status: Option<(String, bool)> = match self.chat.last() {
            Some(ChatItem::Assistant { text, streaming: true }) if !text.is_empty() => {
                Some((text.clone(), false))
            }
            Some(ChatItem::Tool { name, ok: None, .. }) => {
                Some((format!("正在执行 {name}…"), false))
            }
            Some(ChatItem::Error(e)) => Some((e.clone(), true)),
            _ if busy => Some(("正在思考…".to_string(), false)),
            _ => None,
        };

        let entity = cx.entity();
        // 简易模式开关：发送按钮左边（胶囊里）。不带选中态——胶囊本身就是简易模式的指示，
        // 常态透明、hover 才有背景，与旁边的发送按钮观感一致
        let mode_entity = cx.entity();
        let chat_mode = InputGroupButton::new("simple-chat-mode")
            .icon(Icon::new(Lucide::MessageSquare))
            .tooltip("切回完整对话面板")
            .on_click(move |_, window, cx| {
                mode_entity.update(cx, |ws, cx| ws.toggle_chat_mode(window, cx));
            });
        let send = if busy {
            InputGroupButton::new("simple-chat-send")
                .icon(Icon::new(Lucide::Square))
                .tooltip("停止 (Esc)")
                .on_click(move |_, window, cx| {
                    entity.update(cx, |ws, cx| ws.chat_stop(window, cx));
                })
        } else {
            InputGroupButton::new("simple-chat-send")
                .icon(Icon::new(Lucide::SendHorizontal))
                .tooltip("发送 (Enter)")
                .on_click(move |_, window, cx| {
                    entity.update(cx, |ws, cx| ws.chat_send(window, cx));
                })
        };

        // 胶囊输入框：白底无边框（聚焦也不会出现描边），阴影提供浮层层次；
        // 模式开关 + 发送按钮在框内右端
        let input = InputGroup::new("simple-chat-input")
            .w(px(520.0))
            .focus_ring(false)
            .border_0()
            .rounded_full()
            .bg(cx.theme().background)
            .shadow_md()
            .input(Textarea::new(&self.chat_input).min_h(px(22.0)).max_h(px(120.0)))
            .addon(
                InputGroupAddon::new("simple-send")
                    .align(InputGroupAddonAlignment::InlineEnd)
                    .child(chat_mode)
                    .child(send),
            );

        // 外层只负责居中定位，本身不注册任何鼠标事件（无 hitbox），
        // 不会挡住旁边的缩放条；事件拦截放在内层实际内容区域上。
        h_flex()
            .absolute()
            .left_0()
            .right_0()
            .bottom(px(12.0))
            .justify_center()
            .child(
                v_flex()
                    .items_center()
                    .gap_1()
                    .when_some(status, |d, (text, is_err)| {
                        d.child(
                            div()
                                .max_w(px(560.0))
                                .px_3()
                                .py(px(3.0))
                                .rounded(px(8.0))
                                .bg(popover.opacity(0.9))
                                .text_xs()
                                .text_color(if is_err { danger } else { muted })
                                .truncate()
                                .child(text),
                        )
                    })
                    .child(input)
                    // 事件不漏到画布（同顶部工具栏 / 缩放条），只覆盖胶囊实际区域
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                    .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation()),
            )
    }
}