//! OpenAI 兼容的流式聊天客户端（ureq 阻塞式 HTTP + SSE 解析），不依赖任何异步运行时。

use crate::agent::config::LlmConfig;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::BufRead;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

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
    /// 推理（思考过程）增量。只用来向用户显示「模型在思考」的进度，不进入对话历史——
    /// 有的模型动笔前先推理几万个 token，不显示的话界面看起来像卡死了。
    Reasoning(String),
    /// 一个工具调用的参数已流完整（下一个调用的 index 前进或流结束判定），
    /// 可以立即执行，不必等整条流结束。
    ToolReady(ToolCall),
    /// 流结束，给出拼装好的整轮回复。
    Done(AssistantTurn),
    Error(String),
}

/// 构造 chat/completions 请求体。设置里的附加请求参数并入请求体；
/// `model`、`messages`、`stream` 由应用决定，附加参数不能改写它们。
pub fn build_request(cfg: &LlmConfig, messages: &[Message], tools: &Value) -> Value {
    let mut body = json!({
        "model": cfg.model,
        "messages": messages,
        "stream": true,
        "temperature": cfg.temperature,
        "tools": tools,
        "tool_choice": "auto",
    });
    if let Some(obj) = body.as_object_mut() {
        for (key, value) in cfg.extra_params().unwrap_or_default() {
            if !matches!(key.as_str(), "model" | "messages" | "stream") {
                obj.insert(key, value);
            }
        }
        if tools.as_array().is_none_or(|t| t.is_empty()) {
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
    /// 最后一次收到的用量统计与结束原因（多数接口在流的最后一帧给出），只用于请求日志。
    usage: Option<Value>,
    finish_reason: Option<String>,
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
        if let Some(usage) = v.get("usage").filter(|u| u.is_object()) {
            self.usage = Some(usage.clone());
        }
        let mut events = Vec::new();
        if let Some(choice) = v.pointer("/choices/0") {
            // 推理增量的字段名各接口不一：reasoning_content（智谱、通义、商汤等）或 reasoning
            let reasoning = ["reasoning_content", "reasoning"]
                .iter()
                .find_map(|key| choice.pointer(&format!("/delta/{key}")).and_then(Value::as_str));
            if let Some(delta) = reasoning.filter(|r| !r.is_empty()) {
                events.push(LlmEvent::Reasoning(delta.to_string()));
            }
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
            if let Some(reason) = choice.get("finish_reason").and_then(Value::as_str) {
                self.finish_reason = Some(reason.to_string());
            }
        }
        Ok(events)
    }

    /// 这一条流最后给出的结束原因与用量统计（接口没给时为 `None`）。
    pub fn outcome(&self) -> (Option<&str>, Option<&Value>) {
        (self.finish_reason.as_deref(), self.usage.as_ref())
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

/// 事件接收端：SSE 每解析出一条就实时回调（真正的流式，文字逐段到达）。
pub type LlmSink<'a> = dyn FnMut(LlmEvent) + 'a;

/// 发起一次阻塞式流式请求，不带重试提示、停止标志和请求日志。测试与一次性消费用。
pub fn request_blocking(
    cfg: &LlmConfig,
    messages: &[Message],
    tools: &Value,
    sink: &mut LlmSink<'_>,
) -> Result<(), String> {
    request_blocking_with_hook(cfg, messages, tools, sink, &RequestOptions::default())
}

/// 请求被停止（[`RequestOptions::cancel`] 置位）时返回的错误文本。
/// 调用方据此按「已停止」收尾，而不是当成接口出错。
pub const CANCELLED: &str = "已停止";

/// 一次请求的附加行为，全部可省略。
#[derive(Default)]
pub struct RequestOptions<'a> {
    /// 每次限流重试前调用，报告进度（聊天面板显示为一行灰字）。
    pub hook: Option<&'a RetryHook<'a>>,
    /// 停止标志：置位后，流里下一条数据一到就断开请求并返回 [`Err`]（文本为 [`CANCELLED`]），
    /// 不再等模型把剩下的内容生成完。
    pub cancel: Option<&'a AtomicBool>,
    /// 请求日志文件（JSON Lines，每次请求一行）；`None` 不记录。
    pub log: Option<&'a Path>,
}

static NOT_CANCELLED: AtomicBool = AtomicBool::new(false);

fn quiet(_: &str) {}

impl<'a> RequestOptions<'a> {
    fn hook(&self) -> &'a RetryHook<'a> {
        self.hook.unwrap_or(&quiet)
    }

    fn cancel(&self) -> &'a AtomicBool {
        self.cancel.unwrap_or(&NOT_CANCELLED)
    }
}

/// 发起一次阻塞式流式请求；事件实时经 `sink` 回调，429 自动重试。
pub fn request_blocking_with_hook(
    cfg: &LlmConfig,
    messages: &[Message],
    tools: &Value,
    sink: &mut LlmSink<'_>,
    opts: &RequestOptions<'_>,
) -> Result<(), String> {
    let body = build_request(cfg, messages, tools);
    // 4xx/5xx 也作为响应返回，才能读到 Retry-After 并决定是否重试
    let agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .build()
        .new_agent();
    let mut attempt = 0;
    loop {
        let started = Instant::now();
        let mut observed = Observed {
            attempt,
            ..Default::default()
        };
        let request = agent
            .post(cfg.chat_url())
            .header("Authorization", &format!("Bearer {}", cfg.api_key))
            .header("Content-Type", "application/json")
            .header("Accept", "text/event-stream")
            .send_json(&body);
        let mut resp = match request {
            Ok(resp) => {
                observed.status = Some(resp.status().as_u16());
                observed.at[0] = Some(started.elapsed().as_secs_f64());
                resp
            }
            Err(e) => {
                let error = redact(cfg, &format!("请求失败：{e}"));
                observed.total = started.elapsed().as_secs_f64();
                observed.error = Some(error.clone());
                write_log(opts.log, cfg, messages.len(), &observed, None);
                return Err(error);
            }
        };
        let status = resp.status().as_u16();
        if status == 429 && attempt < MAX_RATE_LIMIT_RETRIES {
            let wait = retry_wait(&resp, attempt);
            attempt += 1;
            opts.hook()(&format!(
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
            let error = redact(
                cfg,
                &format!(
                    "接口返回 {status}{tried}：{}",
                    text.chars().take(500).collect::<String>()
                ),
            );
            observed.total = started.elapsed().as_secs_f64();
            observed.error = Some(error.clone());
            write_log(opts.log, cfg, messages.len(), &observed, None);
            return Err(error);
        }
        let mut state = StreamState::default();
        let end = read_stream(&mut resp, &mut state, sink, opts.cancel(), &mut observed, started);
        if matches!(end, StreamEnd::Eof) {
            for ev in state.finish() {
                observed.note(&ev, started.elapsed().as_secs_f64());
                sink(ev);
            }
        }
        if let StreamEnd::Failed(e) = &end {
            observed.error = Some(redact(cfg, e));
        }
        observed.aborted = matches!(end, StreamEnd::Aborted);
        observed.total = started.elapsed().as_secs_f64();
        write_log(opts.log, cfg, messages.len(), &observed, Some(&state));
        match end {
            StreamEnd::Done | StreamEnd::Eof => return Ok(()),
            StreamEnd::Aborted => return Err(CANCELLED.to_string()),
            StreamEnd::Failed(e) => return Err(redact(cfg, &e)),
        }
    }
}

/// 流怎么结束的。
enum StreamEnd {
    /// 收到 `[DONE]`。
    Done,
    /// 连接关闭了，但没有收到 `[DONE]`。
    Eof,
    /// 停止标志置位，主动断开。
    Aborted,
    /// 读流出错。
    Failed(String),
}

/// 逐行读 SSE，事件实时交给 `sink`；每读到一行之前先看停止标志。
fn read_stream(
    resp: &mut ureq::http::Response<ureq::Body>,
    state: &mut StreamState,
    sink: &mut LlmSink<'_>,
    cancel: &AtomicBool,
    observed: &mut Observed,
    started: Instant,
) -> StreamEnd {
    let reader = resp.body_mut().as_reader();
    for line in std::io::BufReader::new(reader).lines() {
        if cancel.load(Ordering::Relaxed) {
            return StreamEnd::Aborted;
        }
        let line = match line {
            Ok(line) => line,
            Err(e) => return StreamEnd::Failed(format!("读取响应失败：{e}")),
        };
        let Some(data) = line.strip_prefix("data:") else {
            continue;
        };
        let events = match state.feed(data) {
            Ok(events) => events,
            Err(e) => return StreamEnd::Failed(e),
        };
        for ev in events {
            observed.note(&ev, started.elapsed().as_secs_f64());
            let is_done = matches!(ev, LlmEvent::Done(_));
            sink(ev);
            if is_done {
                return StreamEnd::Done;
            }
        }
    }
    StreamEnd::Eof
}

/// 一次请求的观测数据：各阶段的时刻、各类输出的量、结束方式。写进请求日志，不含对话内容。
#[derive(Default)]
struct Observed {
    /// 这是第几次尝试（限流重试从 1 数起）。
    attempt: u32,
    status: Option<u16>,
    /// 响应头到达、第一段推理、第一段正文、第一个工具调用各自的时刻（秒，自发出请求起）。
    at: [Option<f64>; 4],
    reasoning_chars: usize,
    text_chars: usize,
    tool_calls: usize,
    total: f64,
    aborted: bool,
    error: Option<String>,
}

impl Observed {
    fn note(&mut self, ev: &LlmEvent, secs: f64) {
        let first = |slot: &mut Option<f64>| *slot = Some(slot.unwrap_or(secs));
        match ev {
            LlmEvent::Reasoning(s) => {
                self.reasoning_chars += s.chars().count();
                first(&mut self.at[1]);
            }
            LlmEvent::Delta(s) => {
                self.text_chars += s.chars().count();
                first(&mut self.at[2]);
            }
            LlmEvent::ToolReady(_) => {
                self.tool_calls += 1;
                first(&mut self.at[3]);
            }
            _ => {}
        }
    }
}

/// 请求日志文件：数据目录下的 `logs/llm.log`，每次请求追加一行 JSON
/// （时间、模型、状态、各阶段耗时、推理/正文的字数、工具调用数、token 用量、错误）。
/// 模型「慢」或「中断」时先看这里。不记对话内容和密钥。
pub fn log_path() -> std::path::PathBuf {
    crate::settings::data_dir().join("logs").join("llm.log")
}

/// 把一次请求写进日志。`state` 为 `None` 表示没有读到流（连接没建立起来或状态码不是 2xx）。
/// 写失败不打扰任何人：日志只是诊断用。
fn write_log(
    path: Option<&Path>,
    cfg: &LlmConfig,
    messages: usize,
    observed: &Observed,
    state: Option<&StreamState>,
) {
    let Some(path) = path else { return };
    let usage = state.and_then(|s| s.outcome().1);
    let number = |pointer: &str| {
        usage
            .and_then(|u| u.pointer(pointer))
            .and_then(Value::as_u64)
    };
    let secs = |t: Option<f64>| {
        t.map(|v| json!((v * 100.0).round() / 100.0))
            .unwrap_or(Value::Null)
    };
    let record = json!({
        "time": local_time(),
        "model": cfg.model,
        "host": host_of(&cfg.base_url),
        "messages": messages,
        "attempt": observed.attempt,
        "status": observed.status,
        "aborted": observed.aborted,
        "error": observed.error.as_deref().map(|e| e.chars().take(300).collect::<String>()),
        "finish": state.and_then(|s| s.outcome().0),
        "headers_s": secs(observed.at[0]),
        "reasoning_s": secs(observed.at[1]),
        "text_s": secs(observed.at[2]),
        "tool_s": secs(observed.at[3]),
        "total_s": (observed.total * 100.0).round() / 100.0,
        "reasoning_chars": observed.reasoning_chars,
        "text_chars": observed.text_chars,
        "tool_calls": observed.tool_calls,
        "prompt_tokens": number("/prompt_tokens"),
        "completion_tokens": number("/completion_tokens"),
        "reasoning_tokens": number("/completion_tokens_details/reasoning_tokens"),
    });
    append_log(path, &record.to_string());
}

fn append_log(path: &Path, line: &str) {
    use std::io::Write;
    if std::fs::create_dir_all(path.parent().unwrap_or(Path::new("."))).is_err() {
        return;
    }
    if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = file.write_all(line.as_bytes());
        let _ = file.write_all(b"\n");
    }
}

/// 本地时间 `YYYY-MM-DD HH:MM:SS`（取不到本地时区时用 UTC）。
fn local_time() -> String {
    let now = time::OffsetDateTime::now_local().unwrap_or_else(|_| time::OffsetDateTime::now_utc());
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        now.year(),
        now.month() as u8,
        now.day(),
        now.hour(),
        now.minute(),
        now.second()
    )
}

/// 接口地址里的主机名（不带协议、路径和查询串）。
fn host_of(base_url: &str) -> &str {
    let rest = base_url.split_once("://").map_or(base_url, |(_, rest)| rest);
    rest.split(['/', '?', '#']).next().unwrap_or("")
}

/// 去掉文本里出现的密钥（有的接口会在报错里回显请求里的 key）。
fn redact(cfg: &LlmConfig, text: &str) -> String {
    if cfg.api_key.is_empty() {
        text.to_string()
    } else {
        text.replace(&cfg.api_key, "<key>")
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
