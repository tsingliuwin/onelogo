//! Agent 对话面板：消息流、工具活动、输入框与发送/停止。

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{InputGroup, InputGroupAddon, InputGroupAddonAlignment, InputGroupButton, Textarea};
use gpui_kit::component::label::Label;
use gpui_kit::component::text::TextView;
use gpui_kit::component::scroll::ScrollableElement;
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
    /// 模型动笔前的思考进度：到目前为止收到的推理字数。瞬态的一行——模型开始回答
    /// （文字或工具）或回合结束时去掉。
    Thinking(usize),
    /// 这一次选定的设计方向（模型按需求提出、应用选定），一张卡片。
    Direction(String),
    /// 分隔线：其上的早期对话已被压缩为摘要（展示保留全部历史）。
    Compacted,
}

/// 一次对话回合的运行状态，按文件路径归属。支持多对话并行：
/// 切到别的 logo 时状态留在后台继续接收事件（run_id 路由），回合结束自动写回文件；
/// 切回来时接管实时进度。
#[derive(Clone)]
pub struct ChatRun {
    pub id: u64,
    /// 对话归属的 logo 文件；未落盘的草稿画布为 None（不落盘、不后台保存）。
    pub path: Option<std::path::PathBuf>,
    pub cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// 回合线程修改中的最新文档（DocChanged 事件同步）。
    pub doc: crate::model::Document,
    pub chat: Vec<ChatItem>,
    pub chat_messages: Vec<Message>,
    pub chat_summary: Option<String>,
    pub agent_before: Option<crate::model::Document>,
    pub busy: bool,
    /// 上下文压缩进行中（显示「正在压缩」，压缩完由 Compacted 分隔线收尾）。
    pub compressing: bool,
}

/// 对话记录滚动区的元素 id（滚动句柄按它保存）。
const CHAT_LOG_ID: &str = "chat-log";

/// 空状态展示的三个示例需求，点击即填入输入框。
const EXAMPLES: [&str; 3] = [
    "为一家独立咖啡馆设计 logo",
    "给少儿编程品牌设计一个标志，活泼一点",
    "为户外运动品牌设计标志，要有动感",
];

/// 把 JSON 参数压成一行短文本。
/// 把一条回合事件应用到运行槽（后台副本）。与当前视图的行为一致：
/// 文字流式、工具行配对、通知/压缩分隔线、文档快照、回合结束落历史。
fn apply_event_to_run(run: &mut ChatRun, ev: &AgentEvent) {
    match ev {
        AgentEvent::TextDelta(s) => {
            drop_thinking(&mut run.chat);
            let streaming_last =
                matches!(run.chat.last(), Some(ChatItem::Assistant { streaming: true, .. }));
            if !streaming_last {
                run.chat.push(ChatItem::Assistant {
                    text: String::new(),
                    streaming: true,
                });
            }
            if let Some(ChatItem::Assistant { text, streaming }) = run.chat.last_mut() {
                *streaming = true;
                text.push_str(s);
            }
        }
        AgentEvent::Thinking(chars) => {
            // 思考进度出现时，末尾那个空白的助手气泡先让位（它只显示一行「正在思考…」）
            if matches!(run.chat.last(), Some(ChatItem::Assistant { streaming: true, text }) if text.is_empty())
            {
                run.chat.pop();
            }
            match run.chat.last_mut() {
                Some(ChatItem::Thinking(total)) => *total = *chars,
                _ => run.chat.push(ChatItem::Thinking(*chars)),
            }
        }
        AgentEvent::ToolStart { name, args } => {
            drop_thinking(&mut run.chat);
            finish_streaming_items(&mut run.chat);
            run.chat.push(ChatItem::Tool {
                name: name.clone(),
                args: compact_args(args),
                ok: None,
                summary: String::new(),
            });
        }
        AgentEvent::ToolEnd { ok, summary } => {
            if let Some(ChatItem::Tool { ok: slot, summary: sum, .. }) = run.chat.last_mut() {
                *slot = Some(*ok);
                *sum = summary.clone();
            }
        }
        AgentEvent::Compacting => {
            run.compressing = true;
        }
        AgentEvent::Direction(text) => {
            // 设计方向卡片排在用户消息之后、助手的说明之前
            drop_thinking(&mut run.chat);
            if matches!(run.chat.last(), Some(ChatItem::Assistant { streaming: true, text }) if text.is_empty())
            {
                run.chat.pop();
            }
            run.chat.push(ChatItem::Direction(text.clone()));
        }
        AgentEvent::Notice(note) => {
            drop_thinking(&mut run.chat);
            if matches!(run.chat.last(), Some(ChatItem::Assistant { streaming: true, text }) if text.is_empty())
            {
                run.chat.pop();
            }
            run.chat.push(ChatItem::Notice(note.clone()));
        }
        AgentEvent::Compacted(_) => {
            run.compressing = false;
            drop_thinking(&mut run.chat);
            if matches!(run.chat.last(), Some(ChatItem::Assistant { streaming: true, text }) if text.is_empty())
            {
                run.chat.pop();
            }
            let last = run.chat.pop();
            run.chat.push(ChatItem::Compacted);
            if let Some(last) = last {
                run.chat.push(last);
            }
        }
        AgentEvent::DocChanged(doc) => {
            run.doc = doc.clone();
        }
        AgentEvent::Done { messages, summary, .. } => {
            drop_thinking(&mut run.chat);
            finish_streaming_items(&mut run.chat);
            run.chat_messages = messages.iter().filter(|m| m.role != "system").cloned().collect();
            run.chat_summary = summary.clone();
            run.busy = false;
            run.compressing = false;
        }
        AgentEvent::Error(e) => {
            drop_thinking(&mut run.chat);
            finish_streaming_items(&mut run.chat);
            run.chat.push(ChatItem::Error(e.clone()));
            run.busy = false;
        }
    }
}

/// 去掉末尾的思考进度行（模型的回答开始了，或回合结束）。
fn drop_thinking(chat: &mut Vec<ChatItem>) {
    if matches!(chat.last(), Some(ChatItem::Thinking(_))) {
        chat.pop();
    }
}

/// 数字每三位加一个千分位逗号（12345 → 12,345）。
fn thousands(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// 结束末尾的流式助手气泡：空文本补「（无文字说明）」。
fn finish_streaming_items(chat: &mut Vec<ChatItem>) {
    drop_thinking(chat);
    if let Some(ChatItem::Assistant { streaming, text, .. }) = chat.last_mut() {
        if *streaming && text.is_empty() {
            *text = "（无文字说明）".to_string();
        }
        *streaming = false;
    }
}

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
            // 设计方向是应用写进对话的一条消息，面板里显示成卡片而不是用户的话
            "user" if m.content.starts_with(crate::agent::direction::MARK) => self.items.push(
                ChatItem::Direction(m.content[crate::agent::direction::MARK.len()..].trim().to_string()),
            ),
            // 应用写给模型的流程提醒，不是用户的话
            "user" if m.content.starts_with(session::NUDGE) => {}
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
        // 用户的话立刻进入对话历史（回合结束时再换成完整的一份）。回合如果意外中断，
        // 历史里至少还留着这句话，接着说"继续"时模型仍然知道用户要的是什么。
        self.chat_messages.push(crate::agent::llm::Message::user(&text));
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
        let run_id = self.next_run_id;
        self.next_run_id += 1;
        // 运行槽：多对话并行的载体——事件按 run_id 路由到这里，
        // 切走文件后它继续在后台更新，切回来时接管。
        self.runs.insert(
            run_id,
            ChatRun {
                id: run_id,
                path: self.file_path.clone(),
                cancel: cancel.clone(),
                doc: self.doc.clone(),
                chat: self.chat.clone(),
                chat_messages: self.chat_messages.clone(),
                chat_summary: self.chat_summary.clone(),
                agent_before: self.agent_before.clone(),
                busy: true,
                compressing: false,
            },
        );
        // 新的设计（用户要求换一个方案，或空画布上的第一句设计请求）：由模型根据需求提出设计方向；
        // 画一个指定的图形、或在现有方案上的修改不需要
        let fresh_design = crate::agent::direction::asks_for_new_design(&text)
            || (self.chat_messages.is_empty()
                && self.doc.shapes.is_empty()
                && crate::agent::direction::is_design_request(&text));
        let rx = session::spawn_turn(
            self.cfg.clone(),
            TurnInput {
                user_message: text,
                history: session::trim_history(&self.chat_messages),
                summary: self.chat_summary.clone(),
                doc_path: self.file_path.clone(),
                compact_after: None,
                fresh_design,
            },
            self.doc.clone(),
            cancel,
        );
        self.agent_busy = true;
        cx.spawn_in(window, async move |this, cx| {
            let mut rx = rx;
            while let Some(ev) = rx.next().await {
                if this
                    .update_in(cx, |ws, window, cx| ws.on_agent_event(run_id, ev, window, cx))
                    .is_err()
                {
                    break;
                }
            }
            // 通道关闭却没有等到结束事件：Agent 线程意外退出了。按出错收尾，
            // 不让界面一直停在"运行中"。
            let _ = this.update_in(cx, |ws, window, cx| {
                if ws.runs.get(&run_id).is_some_and(|r| r.busy) {
                    ws.on_agent_event(
                        run_id,
                        AgentEvent::Error("对话意外中断，请重新发送".into()),
                        window,
                        cx,
                    );
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// 下一次布局时滚到对话记录底部（GPUI 内置：偏移为负值，由滚动容器在 prepaint 时钳位）。
    fn scroll_chat_to_bottom(&mut self) {
        self.chat_scroll.scroll_to_bottom();
    }

    /// 事件按 run_id 路由：先更新运行槽（后台副本），若是当前文件的回合
    /// 再把槽状态同步到视图；后台回合结束时自动写回文件。
    fn on_agent_event(
        &mut self,
        run_id: u64,
        ev: AgentEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let finished = matches!(ev, AgentEvent::Done { .. } | AgentEvent::Error(_));
        let is_current = self
            .runs
            .get(&run_id)
            .is_some_and(|r| r.path == self.file_path);
        if let Some(run) = self.runs.get_mut(&run_id) {
            apply_event_to_run(run, &ev);
        }
        if is_current {
            // 槽是唯一数据源：同步到工作区视图（聊天面板、画布、忙碌标记）
            if let Some(run) = self.runs.get(&run_id) {
                self.chat = run.chat.clone();
                self.chat_messages = run.chat_messages.clone();
                self.chat_summary = run.chat_summary.clone();
                self.doc = run.doc.clone();
                self.agent_busy = run.busy;
                self.agent_cancel = if run.busy { Some(run.cancel.clone()) } else { None };
                self.compressing = run.compressing;
            }
            if matches!(ev, AgentEvent::DocChanged(_)) {
                self.dirty = true;
                self.hover_face = None;
                self.hover_shape = None;
                self.sync_selection();
                // 文件面板缩略图实时跟上（不等回合结束自动保存）
                self.refresh_current_thumb();
            }
            if finished {
                let errored = matches!(ev, AgentEvent::Error(_));
                self.agent_finish(run_id, errored, window, cx);
            }
            self.scroll_chat_to_bottom();
        } else if finished {
            let errored = matches!(ev, AgentEvent::Error(_));
            self.finish_background_run(run_id, errored, cx);
        }
        cx.notify();
    }

    fn finish_streaming(&mut self) {
        drop_thinking(&mut self.chat);
        if let Some(ChatItem::Assistant { streaming, text, .. }) = self.chat.last_mut() {
            if *streaming && text.is_empty() {
                *text = "（无文字说明）".to_string();
            }
            *streaming = false;
        }
    }

    /// 回合结束（当前文件）：收尾撤销记录与自动保存，清理运行槽，设置状态点。
    fn agent_finish(
        &mut self,
        run_id: u64,
        errored: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.agent_busy = false;
        self.agent_cancel = None;
        self.compressing = false;
        // 文档没变就不留撤销记录
        let mut changed = false;
        if let Some(before) = self.agent_before.take() {
            if self.doc == before {
                self.history.pop_last_record();
            } else {
                changed = true;
            }
        }
        // 状态点：出错=红；有修改=绿（对话结果未保存，保存时清除）
        if let Some(path) = self.file_path.clone() {
            if errored {
                self.chat_status
                    .insert(path, crate::ui::files::ChatStatus::Error);
            } else if changed {
                self.chat_status
                    .insert(path, crate::ui::files::ChatStatus::Done);
            }
        }
        // agent 改完就写回（无论文件是草稿聊出来的还是从磁盘打开的），
        // 画布、文件与会话三者始终一致；手动编辑仍由用户自己保存
        // （write_project 会清掉刚设的绿点——自动保存的场景不需要提示）
        if changed {
            if let Some(path) = self.file_path.clone() {
                self.write_project(&path, window, cx);
            }
        }
        self.runs.remove(&run_id);
    }

    /// 后台回合结束：文档有变化就写回文件（会话已由回合线程追加），刷新文件列表，
    /// 标绿点提示「有结果没看」。
    fn finish_background_run(&mut self, run_id: u64, errored: bool, cx: &mut Context<Self>) {
        let Some(run) = self.runs.remove(&run_id) else {
            return;
        };
        let changed = run.agent_before.map(|b| run.doc != b).unwrap_or(false);
        if changed {
            if let Some(path) = &run.path {
                let _ = crate::export::project::save(&run.doc, path);
            }
        }
        if let Some(path) = &run.path {
            let st = if errored {
                crate::ui::files::ChatStatus::Error
            } else {
                crate::ui::files::ChatStatus::Done
            };
            self.chat_status.insert(path.clone(), st);
        }
        if changed {
            self.reload_folders();
        }
        let _ = cx;
    }

    /// 切换当前文件前调用：把正在进行的回合转入后台（事件继续更新槽）。
    /// 撤销记录当时压在栈顶，切走时弹掉，避免跨文件撤销混乱；切回时会重新压。
    pub fn stash_active_run(&mut self) {
        if let Some(path) = self.file_path.clone() {
            let ids: Vec<u64> = self
                .runs
                .iter()
                .filter(|(_, r)| r.busy && r.path.as_deref() == Some(path.as_path()))
                .map(|(k, _)| *k)
                .collect();
            for id in ids {
                if let Some(run) = self.runs.get_mut(&id) {
                    run.doc = self.doc.clone();
                    run.chat = self.chat.clone();
                    run.chat_messages = self.chat_messages.clone();
                    run.chat_summary = self.chat_summary.clone();
                    run.agent_before = self.agent_before.clone();
                }
                self.history.pop_last_record();
            }
        }
        self.agent_busy = false;
        self.agent_cancel = None;
        self.agent_before = None;
        self.compressing = false;
    }

    /// 打开文件时若该文件的对话还在进行：接管实时状态（文档取槽里的最新值，
    /// 而不是磁盘上的旧版本），并恢复撤销上下文。
    pub fn take_over_active_run(&mut self, path: &std::path::Path) -> bool {
        let Some(run) = self
            .runs
            .values()
            .find(|r| r.busy && r.path.as_deref() == Some(path))
            .cloned()
        else {
            return false;
        };
        self.doc = run.doc.clone();
        self.chat = run.chat.clone();
        self.chat_messages = run.chat_messages.clone();
        self.chat_summary = run.chat_summary.clone();
        self.agent_busy = true;
        self.agent_cancel = Some(run.cancel.clone());
        self.agent_before = run.agent_before.clone();
        self.compressing = run.compressing;
        // 恢复回合的撤销记录（切走时弹掉了）
        if let Some(before) = &run.agent_before {
            self.history.record(before.clone());
        }
        true
    }

    /// 取消并丢弃指定文件的所有运行（删除文件时调用）。
    pub fn drop_runs_for(&mut self, path: &std::path::Path) {
        let ids: Vec<u64> = self
            .runs
            .iter()
            .filter(|(_, r)| r.path.as_deref() == Some(path))
            .map(|(k, _)| *k)
            .collect();
        for id in ids {
            if let Some(run) = self.runs.remove(&id) {
                run.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
            }
        }
    }

    /// 指定文件是否有进行中的对话（重命名前守卫）。
    pub fn has_active_run(&self, path: &std::path::Path) -> bool {
        self.runs
            .values()
            .any(|r| r.busy && r.path.as_deref() == Some(path))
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
        // 会话文件一并清空（保留文件本身，等待新对话追加）；运行槽同步清空
        if let Some(path) = self.file_path.clone() {
            let _ = crate::agent::session_store::rewrite(&path, &[]);
            self.drop_runs_for(&path);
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
                        // 宽度上限取面板可用宽度（相对宽度），长消息在面板内自动换行
                        .max_w_full()
                        .px_3()
                        .py_1()
                        .rounded(px(10.0))
                        // 主色降到 14% 透明度的浅色底，文字用常规前景色——比纯主色柔和
                        .bg(theme.primary.opacity(0.14))
                        .text_color(theme.foreground)
                        .text_sm()
                        // 用 TextView 使文字可选择/复制（每条唯一 id 防撞）
                        .child(TextView::markdown(
                            ElementId::NamedInteger("chat-user".into(), idx as u64),
                            text.clone(),
                        )),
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
                            .child(if text.is_empty() { "正在思考…" } else { "正在输出…" }),
                    )
                })
                .into_any_element(),
            ChatItem::Thinking(chars) => h_flex()
                // 登记到界面查询里并标成状态角色：脚本检查和读屏软件都能知道模型正在思考
                .id(ElementId::NamedInteger("chat-thinking".into(), idx as u64))
                .test_support()
                .role(Role::Status)
                .aria_label(format!("正在思考，已 {chars} 字符"))
                .items_center()
                .gap_1()
                .text_xs()
                .text_color(muted)
                .child(Icon::new(Lucide::LoaderCircle).xsmall())
                .child(format!("正在思考…（已 {} 字符）", thousands(*chars)))
                .into_any_element(),
            ChatItem::Tool { name, args, ok, summary } => {
                let (icon, color) = match ok {
                    Some(true) => (Lucide::Check, theme.success),
                    Some(false) => (Lucide::CircleX, theme.danger),
                    None => (Lucide::LoaderCircle, muted),
                };
                // 面板只有一栏宽：摘要比参数重要，排在参数前面；放不下时各自换到下一行，不在右侧被裁掉
                h_flex()
                    .flex_wrap()
                    .items_start()
                    .gap_1()
                    .text_xs()
                    .text_color(muted)
                    .child(Icon::new(icon).xsmall().text_color(color).flex_shrink_0())
                    // 名称、摘要、参数都能选中复制（和消息正文一样）；每项一个带序号的 id，同一条对话里才不会重名
                    .child(
                        Label::new(name.clone())
                            .id(ElementId::NamedInteger("chat-tool-name".into(), idx as u64))
                            .selectable(true)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.foreground),
                    )
                    .when(!summary.is_empty(), |d| {
                        d.child(
                            Label::new(summary.clone())
                                .id(ElementId::NamedInteger("chat-tool-summary".into(), idx as u64))
                                .selectable(true)
                                .min_w_0()
                                .text_color(color),
                        )
                    })
                    // 没有参数的调用不显示空的 {}
                    .when(args != "{}", |d| {
                        d.child(
                            Label::new(args.clone())
                                .id(ElementId::NamedInteger("chat-tool-args".into(), idx as u64))
                                .selectable(true)
                                .min_w_0()
                                .text_ellipsis(),
                        )
                    })
                    .into_any_element()
            }
            ChatItem::Error(e) => h_flex()
                .items_start()
                .gap_1()
                .text_xs()
                .text_color(theme.danger)
                .child(Icon::new(Lucide::CircleX).xsmall().flex_shrink_0())
                // 文字占剩余宽度并换行，不超出面板
                .child(div().min_w_0().flex_1().child(e.clone()))
                .into_any_element(),
            ChatItem::Direction(text) => div()
                .px_3()
                .py_2()
                .rounded(px(8.0))
                .border_1()
                .border_color(theme.border)
                .bg(theme.background)
                .text_xs()
                .text_color(theme.foreground)
                // 整段设计方向可以选中复制
                .child(
                    Label::new(text.clone())
                        .id(ElementId::NamedInteger("chat-direction".into(), idx as u64))
                        .selectable(true),
                )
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
                        .child("以上早期对话已压缩"),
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
            // 滚动区结构（与组件库 message_scroller/tree 一致）：
            // relative 外层容器 = 滚动条覆盖层的定位锚点；内部才是 track_scroll 的滚动元素
            let log = v_flex()
                .id(CHAT_LOG_ID)
                .track_scroll(&self.chat_scroll)
                .overflow_y_scroll()
                .size_full()
                .p_3()
                .gap_2()
                .children(items)
                // 压缩进行中的瞬时行：压缩完成由分隔线收尾，这里不留痕迹
                .when(self.compressing, |d| {
                    d.child(
                        h_flex()
                            .items_center()
                            .gap_1()
                            .text_xs()
                            .text_color(muted)
                            .child(Icon::new(Lucide::LoaderCircle).xsmall())
                            .child("上下文正在压缩…"),
                    )
                });
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .child(log)
                // 滚动条覆盖层：绝对定位叠在滚动区右侧（GPUI 内置 overflow_y_scroll 不画滚动条）
                .vertical_scrollbar(&self.chat_scroll)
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
                // 显式高度（约 4 行，超出在框内滚动）：gpui-kit 0.13 起，多行输入框内编辑区的
                // height:100% 不再按父元素的 min-height 解析，只给 min_h 会让编辑区塌成一行
                // 并被垂直居中。
                .input(Textarea::new(&self.chat_input).h(px(96.0)))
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

        // 上方一行：最近的活动。流式文字 > 执行中的工具 > 错误 > 思考进度 > 压缩
        let status: Option<(String, bool)> = match self.chat.last() {
            Some(ChatItem::Assistant { text, streaming: true }) if !text.is_empty() => {
                Some((text.clone(), false))
            }
            Some(ChatItem::Tool { name, ok: None, .. }) => {
                Some((format!("正在执行 {name}…"), false))
            }
            Some(ChatItem::Error(e)) => Some((e.clone(), true)),
            Some(ChatItem::Thinking(chars)) => {
                Some((format!("正在思考…（已 {} 字符）", thousands(*chars)), false))
            }
            _ if self.compressing => Some(("上下文正在压缩…".to_string(), false)),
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
                                .px_2()
                                .py(px(1.0))
                                .rounded(px(6.0))
                                .bg(popover.opacity(0.9))
                                .text_xs()
                                .line_height(px(14.0))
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

// 这里不 `use super::*`：上层整体引入了 gpui_kit，其中的 `test` 宏会盖住内建的 `#[test]`。
#[cfg(test)]
mod tests {
    use super::{apply_event_to_run, thousands, ChatItem, ChatRun};
    use crate::agent::session::AgentEvent;
    use crate::model::Document;

    /// 一个刚开始的回合：用户刚发出一句话，末尾是等待中的空白助手气泡。
    fn running() -> ChatRun {
        ChatRun {
            id: 0,
            path: None,
            cancel: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            doc: Document::new(Default::default()),
            chat: vec![
                ChatItem::User("画一个圆".into()),
                ChatItem::Assistant {
                    text: String::new(),
                    streaming: true,
                },
            ],
            chat_messages: Vec::new(),
            chat_summary: None,
            agent_before: None,
            busy: true,
            compressing: false,
        }
    }

    fn has_thinking(chat: &[ChatItem]) -> bool {
        chat.iter().any(|item| matches!(item, ChatItem::Thinking(_)))
    }

    #[test]
    fn thinking_progress_replaces_the_blank_bubble_until_the_answer_starts() {
        let mut run = running();
        apply_event_to_run(&mut run, &AgentEvent::Thinking(120));
        apply_event_to_run(&mut run, &AgentEvent::Thinking(340));
        assert_eq!(run.chat.last(), Some(&ChatItem::Thinking(340)), "同一行原地更新");
        assert_eq!(run.chat.len(), 2, "空白的助手气泡让位给思考进度");

        apply_event_to_run(&mut run, &AgentEvent::TextDelta("好了".into()));
        assert!(matches!(run.chat.last(), Some(ChatItem::Assistant { text, streaming: true }) if text == "好了"));
        assert!(!has_thinking(&run.chat), "回答开始后进度行去掉");

        let mut run = running();
        apply_event_to_run(&mut run, &AgentEvent::Thinking(9));
        apply_event_to_run(&mut run, &AgentEvent::ToolStart { name: "add_circle".into(), args: serde_json::json!({}) });
        assert!(matches!(run.chat.last(), Some(ChatItem::Tool { .. })));
        assert!(!has_thinking(&run.chat));
    }

    #[test]
    fn thinking_progress_does_not_outlive_the_turn() {
        // 模型只推理、什么都没给出：回合结束或被停止之后不留下「正在思考」
        let mut run = running();
        apply_event_to_run(&mut run, &AgentEvent::Thinking(5000));
        apply_event_to_run(
            &mut run,
            &AgentEvent::Done {
                messages: Vec::new(),
                cancelled: true,
                summary: None,
            },
        );
        assert!(matches!(run.chat.last(), Some(ChatItem::User(_))), "{:?}", run.chat);
        assert!(!has_thinking(&run.chat));
        assert!(!run.busy);

        let mut run = running();
        apply_event_to_run(&mut run, &AgentEvent::Thinking(7));
        apply_event_to_run(&mut run, &AgentEvent::Error("断了".into()));
        assert_eq!(run.chat.last(), Some(&ChatItem::Error("断了".into())));
        assert!(!has_thinking(&run.chat));

        // 空回复的提醒接在进度行的位置上，而不是留在它后面
        let mut run = running();
        apply_event_to_run(&mut run, &AgentEvent::Thinking(7));
        apply_event_to_run(&mut run, &AgentEvent::Notice("模型返回了空回复，请它继续".into()));
        assert!(matches!(run.chat.last(), Some(ChatItem::Notice(_))));
        assert!(!has_thinking(&run.chat));
    }

    #[test]
    fn thousands_are_grouped() {
        assert_eq!(thousands(0), "0");
        assert_eq!(thousands(999), "999");
        assert_eq!(thousands(1234), "1,234");
        assert_eq!(thousands(111989), "111,989");
    }
}