//! OpenAI 兼容的流式聊天客户端（ureq 阻塞式 HTTP + SSE 解析），不依赖任何异步运行时。

use crate::agent::config::LlmConfig;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::BufRead;

/// 一次工具调用（模型给出的名称与 JSON 参数字符串）。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ToolCall {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub function: FunctionCall,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FunctionCall {
    pub name: String,
    pub arguments: String,
}

impl ToolCall {
    pub fn new(id: impl Into<String>, name: impl Into<String>, arguments: impl Into<String>) -> Self {
        ToolCall {
            id: id.into(),
            kind: "function".into(),
            function: FunctionCall {
                name: name.into(),
                arguments: arguments.into(),
            },
        }
    }

    /// 解析参数 JSON；为空时视为 `{}`。
    pub fn args(&self) -> Result<Value, String> {
        if self.function.arguments.trim().is_empty() {
            return Ok(json!({}));
        }
        serde_json::from_str(&self.function.arguments).map_err(|e| format!("参数不是合法 JSON：{e}"))
    }
}

/// 对话消息（与接口格式一致，可直接序列化进请求体）。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Message {
    pub role: String,
    #[serde(default)]
    pub content: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<Vec<ToolCall>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
}

impl Message {
    pub fn system(text: &str) -> Message {
        Message {
            role: "system".into(),
            content: text.to_string(),
            tool_calls: None,
            tool_call_id: None,
        }
    }

    pub fn user(text: &str) -> Message {
        Message {
            role: "user".into(),
            content: text.to_string(),
            tool_calls: None,
            tool_call_id: None,
        }
    }

    pub fn tool(id: &str, content: String) -> Message {
        Message {
            role: "tool".into(),
            content,
            tool_calls: None,
            tool_call_id: Some(id.to_string()),
        }
    }
}

/// 模型一轮完整回复：文本 + 工具调用。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AssistantTurn {
    pub text: String,
    pub tool_calls: Vec<ToolCall>,
}

impl AssistantTurn {
    pub fn to_message(&self) -> Message {
        Message {
            role: "assistant".into(),
            content: self.text.clone(),
            tool_calls: if self.tool_calls.is_empty() {
                None
            } else {
                Some(self.tool_calls.clone())
            },
            tool_call_id: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum LlmEvent {
    /// 文本增量。
    Delta(String),
    /// 一个工具调用的参数已流完整（下一个调用的 index 前进或流结束判定），
    /// 可以立即执行，不必等整条流结束。
    ToolReady(ToolCall),
    /// 流结束，给出拼装好的整轮回复。
    Done(AssistantTurn),
    Error(String),
}

/// 构造 chat/completions 请求体。
pub fn build_request(cfg: &LlmConfig, messages: &[Message], tools: &Value) -> Value {
    let mut body = json!({
        "model": cfg.model,
        "messages": messages,
        "stream": true,
        "temperature": cfg.temperature,
        "tools": tools,
        "tool_choice": "auto",
    });
    if tools.as_array().is_none_or(|t| t.is_empty()) {
        if let Some(obj) = body.as_object_mut() {
            obj.remove("tools");
            obj.remove("tool_choice");
        }
    }
    body
}

/// SSE 流的增量拼装状态。
#[derive(Default)]
pub struct StreamState {
    text: String,
    tool_calls: Vec<ToolCall>,
    finished: bool,
    /// 正在接收参数的最后一个 tool_call 的 index。
    open_tool: Option<usize>,
}

impl StreamState {
    /// 处理一条 `data:` 负载（已去掉前缀）。返回产生的事件；`[DONE]` 时给出 `Done`。
    pub fn feed(&mut self, data: &str) -> Result<Vec<LlmEvent>, String> {
        let data = data.trim();
        if data.is_empty() {
            return Ok(Vec::new());
        }
        if data == "[DONE]" {
            let mut events = Vec::new();
            self.close_open_tool(&mut events);
            events.push(LlmEvent::Done(self.take_turn()));
            return Ok(events);
        }
        let v: Value = serde_json::from_str(data).map_err(|e| format!("响应不是合法 JSON：{e}"))?;
        if let Some(err) = v.get("error").filter(|e| !e.is_null()) {
            return Err(err.to_string());
        }
        let mut events = Vec::new();
        if let Some(choice) = v.pointer("/choices/0") {
            if let Some(delta) = choice.pointer("/delta/content").and_then(Value::as_str) {
                if !delta.is_empty() {
                    self.text.push_str(delta);
                    events.push(LlmEvent::Delta(delta.to_string()));
                }
            }
            if let Some(tcs) = choice.pointer("/delta/tool_calls").and_then(Value::as_array) {
                for tc in tcs {
                    let idx = tc.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
                    // index 前进：上一个调用的参数已经流完整，立即报 ToolReady
                    if self.open_tool.is_some_and(|prev| idx > prev) {
                        self.close_open_tool(&mut events);
                    }
                    while self.tool_calls.len() <= idx {
                        self.tool_calls.push(ToolCall::new("", "", ""));
                    }
                    let slot = &mut self.tool_calls[idx];
                    if let Some(id) = tc.get("id").and_then(Value::as_str) {
                        slot.id = id.to_string();
                    }
                    if let Some(name) = tc.pointer("/function/name").and_then(Value::as_str) {
                        slot.function.name = name.to_string();
                    }
                    if let Some(args) = tc.pointer("/function/arguments").and_then(Value::as_str) {
                        slot.function.arguments.push_str(args);
                    }
                    self.open_tool = Some(idx);
                }
            }
            match choice.get("finish_reason").and_then(Value::as_str) {
                Some("stop") | Some("tool_calls") | Some("length") | Some("end_turn") => {
                    self.finished = true;
                }
                _ => {}
            }
        }
        Ok(events)
    }

    /// 流结束（连接关闭）时也视为完成。
    pub fn finish(&mut self) -> Vec<LlmEvent> {
        if self.finished && self.text.is_empty() && self.tool_calls.is_empty() {
            return Vec::new();
        }
        let mut events = Vec::new();
        self.close_open_tool(&mut events);
        events.push(LlmEvent::Done(self.take_turn()));
        events
    }

    /// 把正在接收参数的最后一个工具调用标记为完成（名称非空才上报）。
    fn close_open_tool(&mut self, events: &mut Vec<LlmEvent>) {
        if let Some(idx) = self.open_tool.take() {
            if let Some(tc) = self.tool_calls.get(idx).filter(|tc| !tc.function.name.is_empty()) {
                events.push(LlmEvent::ToolReady(tc.clone()));
            }
        }
    }

    fn take_turn(&mut self) -> AssistantTurn {
        AssistantTurn {
            text: std::mem::take(&mut self.text),
            tool_calls: std::mem::take(&mut self.tool_calls)
                .into_iter()
                .filter(|tc| !tc.function.name.is_empty())
                .collect(),
        }
    }
}

/// 解析一段完整的 SSE 文本（按行），返回事件序列。供测试与真实请求共用。
pub fn parse_sse(text: &str) -> Result<Vec<LlmEvent>, String> {
    let mut state = StreamState::default();
    let mut events = Vec::new();
    for line in text.lines() {
        let line = line.trim_end_matches('\r');
        if let Some(data) = line.strip_prefix("data:") {
            events.extend(state.feed(data)?);
        }
    }
    events.extend(state.finish());
    Ok(events)
}

/// 429 限流后的最大重试次数（即最多请求 4 次）。
pub const MAX_RATE_LIMIT_RETRIES: u32 = 3;

/// 重试进度回调：UI 用它把「限流重试中」显示到聊天面板。
pub type RetryHook<'a> = dyn Fn(&str) + 'a;

/// 发起一次阻塞式流式请求，读完整条 SSE 后返回事件序列。429 自动重试。
/// 事件接收端：SSE 每解析出一条就实时回调（真正的流式，文字逐段到达）。
pub type LlmSink<'a> = dyn FnMut(LlmEvent) + 'a;

/// 收集全部事件（等流结束一次性返回）。测试与一次性消费用。
pub fn request_blocking(
    cfg: &LlmConfig,
    messages: &[Message],
    tools: &Value,
    sink: &mut LlmSink<'_>,
) -> Result<(), String> {
    request_blocking_with_hook(cfg, messages, tools, sink, &|_| {})
}

/// 每次限流重试前调用 `hook` 报告进度；事件实时经 `sink` 回调。
pub fn request_blocking_with_hook(
    cfg: &LlmConfig,
    messages: &[Message],
    tools: &Value,
    sink: &mut LlmSink<'_>,
    hook: &RetryHook<'_>,
) -> Result<(), String> {
    let body = build_request(cfg, messages, tools);
    // 4xx/5xx 也作为响应返回，才能读到 Retry-After 并决定是否重试
    let agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .build()
        .new_agent();
    let mut attempt = 0;
    loop {
        let mut resp = agent
            .post(cfg.chat_url())
            .header("Authorization", &format!("Bearer {}", cfg.api_key))
            .header("Content-Type", "application/json")
            .header("Accept", "text/event-stream")
            .send_json(&body)
            .map_err(|e| format!("请求失败：{e}"))?;
        let status = resp.status().as_u16();
        if status == 429 && attempt < MAX_RATE_LIMIT_RETRIES {
            let wait = retry_wait(&resp, attempt);
            attempt += 1;
            hook(&format!(
                "模型限流（429），{} 秒后重试（{attempt}/{MAX_RATE_LIMIT_RETRIES}）",
                wait.as_secs()
            ));
            std::thread::sleep(wait);
            continue;
        }
        if !(200..300).contains(&status) {
            let text = resp.body_mut().read_to_string().unwrap_or_default();
            let tried = if status == 429 {
                format!("（已重试 {MAX_RATE_LIMIT_RETRIES} 次）")
            } else {
                String::new()
            };
            return Err(format!(
                "接口返回 {status}{tried}：{}",
                text.chars().take(500).collect::<String>()
            ));
        }
        let mut state = StreamState::default();
        let reader = resp.body_mut().as_reader();
        for line in std::io::BufReader::new(reader).lines() {
            let line = line.map_err(|e| format!("读取响应失败：{e}"))?;
            if let Some(data) = line.strip_prefix("data:") {
                for ev in state.feed(data)? {
                    let is_done = matches!(ev, LlmEvent::Done(_));
                    sink(ev);
                    if is_done {
                        return Ok(());
                    }
                }
            }
        }
        for ev in state.finish() {
            sink(ev);
        }
        return Ok(());
    }
}

/// 重试等待：优先服务端 Retry-After（秒，上限 30），否则指数退避 1s/2s/4s。
fn retry_wait(resp: &ureq::http::Response<ureq::Body>, attempt: u32) -> std::time::Duration {
    let secs = resp
        .headers()
        .get("retry-after")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<u64>().ok())
        .map(|s| s.min(30))
        .unwrap_or(1 << attempt);
    std::time::Duration::from_secs(secs)
}
