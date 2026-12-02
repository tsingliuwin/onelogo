//! 对话循环：请求模型 → 执行工具 → 回传结果 → 再请求……直到模型不再调用工具。
//! 在独立线程上阻塞运行，通过通道把事件发给 UI；文档在回合结束后一次性生效。

use crate::agent::config::LlmConfig;
use crate::agent::llm::{AssistantTurn, LlmEvent, Message};
use crate::agent::{prompt, tools};
use crate::model::Document;
use futures::channel::mpsc::UnboundedSender;
use serde_json::Value;
use std::sync::atomic::{AtomicBool, Ordering};

/// 限制保留多少条历史消息（不含系统提示词），避免请求体无限增长。
pub const MAX_HISTORY_MESSAGES: usize = 24;

#[derive(Clone, Debug)]
pub enum AgentEvent {
    /// 助手文本增量。
    TextDelta(String),
    ToolStart {
        name: String,
        args: Value,
    },
    ToolEnd {
        ok: bool,
        summary: String,
    },
    /// 工具执行后的最新文档，UI 直接采用。
    DocChanged(Document),
    /// 进度提示（如限流重试），聊天面板显示为一行灰字。
    Notice(String),
    /// 回合结束，返回完整消息列表（含系统提示词），供下一轮作为历史。
    Done {
        messages: Vec<Message>,
        cancelled: bool,
    },
    Error(String),
}

pub struct TurnInput {
    pub user_message: String,
    /// 之前的对话历史（不含系统提示词）。
    pub history: Vec<Message>,
}

/// 发请求的函数：真实实现为 `llm::request_blocking`，测试可注入假实现。
pub type RequestFn<'a> = dyn Fn(&LlmConfig, &[Message], &Value) -> Result<Vec<LlmEvent>, String> + 'a;

/// 去掉系统提示词并截断历史。
pub fn trim_history(messages: &[Message]) -> Vec<Message> {
    let mut v: Vec<Message> = messages.iter().filter(|m| m.role != "system").cloned().collect();
    if v.len() > MAX_HISTORY_MESSAGES {
        let cut = v.len() - MAX_HISTORY_MESSAGES;
        // 不要以 tool 消息开头（接口要求 tool 消息必须紧跟 assistant 的 tool_calls）
        let mut start = cut;
        while start < v.len() && v[start].role == "tool" {
            start += 1;
        }
        v = v[start..].to_vec();
    }
    v
}

/// 把工具返回值压成一行摘要，供聊天面板显示。
pub fn summarize(payload: &Value) -> String {
    match payload {
        Value::Object(o) => {
            if let Some(err) = o.get("error").and_then(Value::as_str) {
                return format!("错误：{err}");
            }
            if let Some(ids) = o.get("ids").and_then(Value::as_array) {
                return format!("新增 {} 个图形", ids.len());
            }
            if let Some(n) = o.get("filled").and_then(Value::as_u64) {
                return format!("填充 {n} 块区域");
            }
            if let Some(r) = o.get("region").and_then(Value::as_u64) {
                return format!("区域 #{r}");
            }
            if let Some(t) = o.get("total").and_then(Value::as_u64) {
                return format!("{t} 个区域");
            }
            if let Some(s) = o.get("shapes").and_then(Value::as_u64) {
                return format!("{s} 个图形，{} 块已填色", o.get("filled_regions").and_then(Value::as_u64).unwrap_or(0));
            }
            if let Some(s) = o.get("shapes").and_then(Value::as_array) {
                return format!("{} 个图形", s.len());
            }
            "完成".to_string()
        }
        _ => "完成".to_string(),
    }
}

/// 运行一回合。阻塞直到回合结束；所有进度经 `tx` 发出。
pub fn run_turn(
    cfg: &LlmConfig,
    input: TurnInput,
    doc: Document,
    tx: &UnboundedSender<AgentEvent>,
    request: &RequestFn<'_>,
    cancel: &AtomicBool,
) {
    let send = |ev: AgentEvent| {
        let _ = tx.unbounded_send(ev);
    };
    let mut messages = vec![Message::system(prompt::SYSTEM_PROMPT)];
    messages.extend(input.history);
    messages.push(Message::user(&input.user_message));
    let schemas = tools::schemas();
    let mut doc = doc;

    for _ in 0..cfg.max_tool_rounds {
        let events = match request(cfg, &messages, &schemas) {
            Ok(e) => e,
            Err(e) => {
                send(AgentEvent::Error(e));
                return;
            }
        };
        let mut turn = AssistantTurn::default();
        for ev in events {
            match ev {
                LlmEvent::Delta(s) => {
                    turn.text.push_str(&s);
                    send(AgentEvent::TextDelta(s));
                }
                LlmEvent::Done(t) => turn = t,
                LlmEvent::Error(e) => {
                    send(AgentEvent::Error(e));
                    return;
                }
            }
        }
        messages.push(turn.to_message());
        if turn.tool_calls.is_empty() {
            send(AgentEvent::Done {
                messages,
                cancelled: false,
            });
            return;
        }
        for call in turn.tool_calls {
            if cancel.load(Ordering::Relaxed) {
                send(AgentEvent::Done {
                    messages,
                    cancelled: true,
                });
                return;
            }
            let args = call.args().unwrap_or(serde_json::json!({}));
            send(AgentEvent::ToolStart {
                name: call.function.name.clone(),
                args: args.clone(),
            });
            let before = doc.clone();
            let (ok, payload) = match tools::execute(&mut doc, &call) {
                Ok(v) => (true, v),
                Err(e) => (false, serde_json::json!({ "error": e })),
            };
            // 只读工具（list_*/preview）不产生文档变更事件
            if ok && doc != before {
                send(AgentEvent::DocChanged(doc.clone()));
            }
            send(AgentEvent::ToolEnd {
                ok,
                summary: summarize(&payload),
            });
            messages.push(Message::tool(&call.id, payload.to_string()));
        }
    }
    send(AgentEvent::Error(format!(
        "已达到单轮最大工具调用次数（{}），请继续描述下一步。",
        cfg.max_tool_rounds
    )));
}

/// 启动一回合到独立线程，返回事件接收端。
pub fn spawn_turn(
    cfg: LlmConfig,
    input: TurnInput,
    doc: Document,
    cancel: std::sync::Arc<AtomicBool>,
) -> futures::channel::mpsc::UnboundedReceiver<AgentEvent> {
    let (tx, rx) = futures::channel::mpsc::unbounded();
    std::thread::spawn(move || {
        let hook = |note: &str| {
            let _ = tx.unbounded_send(AgentEvent::Notice(note.to_string()));
        };
        run_turn(
            &cfg,
            input,
            doc,
            &tx,
            &|cfg, msgs, tools| crate::agent::llm::request_blocking_with_hook(cfg, msgs, tools, &hook),
            &cancel,
        );
    });
    rx
}

