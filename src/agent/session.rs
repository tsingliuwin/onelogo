//! 对话循环：请求模型 → 执行工具 → 回传结果 → 再请求……直到模型不再调用工具。
//! 在独立线程上阻塞运行，通过通道把事件发给 UI；工具参数一流完就执行
//! （不等整条 SSE 结束），文档变更实时发给画布。

use crate::agent::config::LlmConfig;
use crate::agent::llm::{AssistantTurn, LlmEvent, Message, ToolCall};
use crate::agent::session_store;
use crate::agent::direction::{self, CreativeDirection};
use crate::agent::{prompt, tools};
use crate::model::Document;
use futures::channel::mpsc::UnboundedSender;
use serde_json::{Value, json};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

/// 历史消息的硬上限（兜底；正常情况下压缩会先接管）。
pub const MAX_HISTORY_MESSAGES: usize = 64;
/// 活跃历史超过多少条时触发压缩。
pub const COMPACT_AFTER: usize = 40;
/// 压缩后保留的近期消息条数。
pub const COMPACT_KEEP: usize = 16;

#[derive(Clone, Debug)]
pub enum AgentEvent {
    // Clone：多对话并行时事件要同时更新后台运行槽与当前视图
    /// 助手文本增量。
    TextDelta(String),
    /// 模型在动笔前推理（思考）的进度：到目前为止收到的推理字数。聊天面板显示为一行
    /// 「正在思考…」——有的模型一轮要推理几万个 token，不显示的话界面看起来像卡死了。
    Thinking(usize),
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
    /// 这一次选定的设计方向（模型提出、应用选定），聊天面板显示为一张卡片。
    Direction(String),
    /// 上下文压缩进行中（回合开始时触发，压缩完由 [`Self::Compacted`] 收尾）。
    Compacting,
    /// 早期对话已压缩：上下文从摘要（或截断后的近期消息）重新开始，
    /// 展示不变，插一条分隔线。
    Compacted(usize),
    /// 回合结束，返回完整消息列表（含系统提示词），供下一轮作为历史；
    /// summary 为压缩后的早期对话摘要。
    Done {
        messages: Vec<Message>,
        cancelled: bool,
        summary: Option<String>,
    },
    Error(String),
}

#[derive(Default)]
pub struct TurnInput {
    pub user_message: String,
    /// 之前的对话历史（不含系统提示词）。
    pub history: Vec<Message>,
    /// 先前压缩出的早期对话摘要，会并入系统提示词。
    pub summary: Option<String>,
    /// 会话落盘的 logo 文件路径；None（草稿未落盘）时不写会话文件。
    pub doc_path: Option<std::path::PathBuf>,
    /// 活跃历史超过多少条触发压缩；None 用 [`COMPACT_AFTER`]（测试可注入小值）。
    pub compact_after: Option<usize>,
    /// 这是一次新的设计（空画布上的第一句话，或用户要求换一个方案）：
    /// 模型要先提出设计方向，系统选定后才开始作画。随后的修改不设。
    pub fresh_design: bool,
}

/// 回合进行中的状态：选定的设计方向，以及要写进对话的说明。
#[derive(Default)]
struct TurnState {
    direction: Option<CreativeDirection>,
    /// 选定方向的那次工具调用的 id 与要写进对话的消息。
    note: Option<(String, String)>,
    /// 初稿（第一次通过检查时的画面）之后做了几处造型修改。
    polish: Option<Polish>,
    /// 这一回合里是否改过画面（没动笔就结束，多半是在回答或提问，不提醒）。
    drew: bool,
}

/// 初稿之后至少要做几处造型修改（只改颜色、只调整整体位置不算）才能交付。
pub const POLISH_CHANGES: u32 = 2;

#[derive(Default)]
struct Polish {
    changes: u32,
}

/// 流程提示消息的前缀：应用写给模型、让它把流程走完的提醒，聊天面板不显示。
pub const NUDGE: &str = "【流程提示】";

/// 一轮回复既没有文字也没有工具调用时，提醒模型继续的次数（再空就明确报错，不再无声结束）。
pub const MAX_EMPTY_REPLIES: u32 = 1;

/// 思考进度向界面报告的最小间隔：推理增量很密，逐条发只会徒增重绘。
const THINKING_EVERY: std::time::Duration = std::time::Duration::from_millis(300);

/// 本轮的思考进度：累计推理字数，按时间节流。第一段立即报告（让用户知道模型在动）。
#[derive(Default)]
struct ThinkingProgress {
    chars: usize,
    last: Option<std::time::Instant>,
}

impl ThinkingProgress {
    /// 收到一段推理增量；需要更新界面时返回累计字数。
    fn push(&mut self, delta: &str, now: std::time::Instant) -> Option<usize> {
        self.chars += delta.chars().count();
        let due = self.last.is_none_or(|t| now.duration_since(t) >= THINKING_EVERY);
        due.then(|| {
            self.last = Some(now);
            self.chars
        })
    }
}

/// 模型连续返回空回复时的错误说明。
fn empty_reply_error() -> String {
    format!(
        "模型连续返回空回复（没有文字，也没有工具调用），已停止。可能是接口在模型输出前断开了连接，\
         或者模型把时间都花在了推理上：可以换一个模型再试，或在设置的「附加请求参数」里关闭模型推理。\
         请求日志：{}",
        crate::agent::llm::log_path().display()
    )
}

/// 用户停止后，没执行的工具调用补上的结果（历史里每次调用都要有对应的结果，
/// 严格的接口会拒绝没有结果的工具调用）。
fn stopped_result() -> Value {
    json!({
        "stopped": true,
        "error": "用户停止了这次执行，这个调用没有生效",
    })
}

const POLISH_FIRST: &str = "初稿通过了检查，但还不能交付：第一稿很少是最好的方案。按方法论的「打磨」一步，对照概念和预览找出至少 3 处可以更好的地方（主体形是否还是完整的基本形、三个层次是否齐全、比例与留白、巧思是否读得出来），再做至少 2 处造型上的修改，然后重新检查。只改颜色不算造型修改。";

/// 发请求的函数：真实实现为 `llm::request_blocking`，测试可注入假实现。
pub type RequestFn<'a> =
    dyn Fn(&LlmConfig, &[Message], &Value, &mut dyn FnMut(LlmEvent)) -> Result<(), String> + 'a;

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
            if o.get("stopped") == Some(&Value::Bool(true)) {
                return "已停止，没有执行".to_string();
            }
            if let Some(err) = o.get("error").and_then(Value::as_str) {
                return format!("错误：{err}");
            }
            if let (Some(count), Some(sel)) = (o.get("count").and_then(Value::as_u64), o.get("selected")) {
                return format!("提出 {count} 个设计方向，选定「{}」", sel["concept"].as_str().unwrap_or(""));
            }
            if let Some(keyline) = o.get("keyline").and_then(Value::as_str) {
                let label = match keyline {
                    "square" => "方形",
                    "circle" => "圆形",
                    "tall" => "竖长方形",
                    _ => "横长方形",
                };
                return format!("主体已对齐{label}关键线");
            }
            // 设计检查：没有需要修改的项时，显示打磨的进度
            let warns = o
                .get("issues")
                .and_then(Value::as_array)
                .map(|v| v.iter().filter(|i| i["level"] == "warn").count())
                .unwrap_or(0);
            if warns == 0
                && let Some(p) = o.get("polish")
            {
                return match (p["required"] == Value::Bool(false), p["changes"].as_u64()) {
                    (true, _) => "打磨完成，可以交付".to_string(),
                    (false, Some(0)) | (false, None) => "初稿通过检查，还需要打磨".to_string(),
                    (false, Some(n)) => format!("打磨中：已修改 {n}/{POLISH_CHANGES} 处"),
                };
            }
            if let Some(issues) = o.get("issues").and_then(Value::as_array) {
                let warnings = issues.iter().filter(|i| i["level"] == "warn").count();
                return if warnings > 0 {
                    format!("设计检查：{warnings} 项需要修改")
                } else {
                    format!("设计检查：{} 条建议", issues.len())
                };
            }
            if let Some(moved) = o.get("moved").and_then(Value::as_array) {
                return format!(
                    "整体平移 ({}, {})",
                    moved.first().and_then(Value::as_f64).unwrap_or(0.0).round(),
                    moved.get(1).and_then(Value::as_f64).unwrap_or(0.0).round()
                );
            }
            if let (Some(ids), Some(n)) = (o.get("ids").and_then(Value::as_array), o.get("filled").and_then(Value::as_u64)) {
                return if o.get("color").is_some_and(Value::is_null) {
                    format!("造型落笔：新增 {} 个图形，镂空 {n} 块区域", ids.len())
                } else {
                    format!("造型落笔：新增 {} 个图形，填充 {n} 块区域", ids.len())
                };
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
    let mut summary = input.summary;
    let mut history = input.history;
    // 上下文过长：把早期消息压缩成摘要（失败则回退截断，会话文件仍保留完整历史）
    let threshold = input.compact_after.unwrap_or(COMPACT_AFTER);
    if history.len() > threshold {
        compact(cfg, &mut history, &mut summary, input.doc_path.as_deref(), &send, request);
    }
    // 新的设计：画板上已有内容时这是一次重新设计；这段对话里用过的方向不要再提
    let has_art = !doc.shapes.is_empty() || doc.filled_face_count() > 0;
    let briefing = input.fresh_design.then(|| direction::briefing(&direction::used(&history), has_art));
    let base_system = prompt::system_prompt_with(summary.as_deref(), briefing.as_deref());
    let mut messages = vec![Message::system(&base_system)];
    messages.extend(history);
    // 本回合新增的消息（用户消息 + 助手/工具往返）从这里开始，追加进会话文件
    let persist_from = messages.len();
    messages.push(Message::user(&input.user_message));
    // 落盘本回合新增消息；失败只提醒，不影响对话
    let persist = |messages: &[Message], from: usize| {
        if let Some(path) = input.doc_path.as_deref() {
            if let Err(e) = session_store::append(path, &messages[from..]) {
                send(AgentEvent::Notice(format!("会话保存失败：{e}")));
            }
        }
    };
    // 用户的话先落盘：回合中途意外中断时，会话里至少还留着这句话，
    // 接着说"继续"时模型仍然知道用户要的是什么
    persist(&messages, persist_from);
    let schemas = tools::schemas();
    let mut doc = doc;
    // 本回合已执行的工具次数：随每个工具结果返回给模型，让它知道何时该收手
    let calls = std::cell::Cell::new(0usize);
    let state = std::cell::RefCell::new(TurnState::default());
    let fresh = input.fresh_design;
    // 流程提示各至多一次：没做检查就想结束、打磨没做完就想结束
    let mut nudges = (false, false);
    // 空回复提醒过一次之后仍为空，才明确报错
    let mut empties = 0u32;
    // 被用户停止时的收尾：落盘已完成的对话，按「已停止」结束（不是出错）
    let stopped = |messages: Vec<Message>, summary: Option<String>| {
        persist(&messages, persist_from + 1);
        send(AgentEvent::Done {
            messages,
            cancelled: true,
            summary,
        });
    };

    for _ in 0..cfg.max_tool_rounds {
        // 上一轮执行工具的途中被停止：不再请求模型
        if cancel.load(Ordering::Relaxed) {
            stopped(messages, summary);
            return;
        }
        // 设计方向选定后并入系统提示词：之后各轮都按选定的方向进行
        if let Some(d) = state.borrow().direction.clone() {
            messages[0] = Message::system(&format!("{base_system}{}", d.section()));
        }
        // 真流式 + 工具即到即执行：文字逐段发给 UI；工具参数一流完整（ToolReady）
        // 就立即执行并发出 DocChanged——画布随模型生成逐步更新，不等整条流结束。
        // doc 与已执行工具的结果消息放进 RefCell 供 sink 共享，流结束后取回。
        // （结果消息须排在 assistant 消息之后，所以先收集、Done 后统一按序并入。）
        let mut collected: Vec<LlmEvent> = Vec::new();
        // 思考进度按轮计：每轮请求从 0 重新数
        let mut thinking = ThinkingProgress::default();
        let exec = std::cell::RefCell::new(EagerExec {
            doc,
            tool_msgs: Vec::new(),
        });
        {
            let mut sink = |ev: LlmEvent| match ev {
                LlmEvent::Delta(s) => {
                    send(AgentEvent::TextDelta(s.clone()));
                    collected.push(LlmEvent::Delta(s));
                }
                // 推理只用来显示进度，不进对话历史
                LlmEvent::Reasoning(s) => {
                    if let Some(chars) = thinking.push(&s, std::time::Instant::now()) {
                        send(AgentEvent::Thinking(chars));
                    }
                }
                LlmEvent::ToolReady(call) => {
                    // 流中被取消：跳过执行，流结束后统一收尾
                    if !cancel.load(Ordering::Relaxed) {
                        let e = &mut *exec.borrow_mut();
                        let payload = execute_tool(&mut e.doc, &call, &send, &calls, &state, fresh);
                        e.tool_msgs.push(Message::tool(&call.id, payload.to_string()));
                    }
                }
                ev => collected.push(ev),
            };
            if let Err(e) = request(cfg, &messages, &schemas, &mut sink) {
                if cancel.load(Ordering::Relaxed) {
                    stopped(messages, summary);
                    return;
                }
                // 请求失败也要把已进行的对话落盘（至少保留用户消息与已完成的工具往返）
                persist(&messages, persist_from + 1);
                send(AgentEvent::Error(e));
                return;
            }
        }
        let EagerExec { doc: doc_now, tool_msgs } = exec.into_inner();
        doc = doc_now;
        let mut turn = AssistantTurn::default();
        for ev in collected {
            match ev {
                LlmEvent::Delta(s) => {
                    turn.text.push_str(&s);
                }
                LlmEvent::Done(t) => turn = t,
                LlmEvent::Error(e) => {
                    persist(&messages, persist_from + 1);
                    send(AgentEvent::Error(e));
                    return;
                }
                // ToolReady 与思考进度已在 sink 里处理，不会进 collected
                LlmEvent::ToolReady(_) => {}
                LlmEvent::Reasoning(_) => {}
            }
        }
        if turn.text.trim().is_empty() && turn.tool_calls.is_empty() {
            // 空回复：既没有文字也没有工具调用。多半是接口在模型给出内容前断开了流，
            // 或者模型把这一轮的输出都花在了推理上。以前这里按正常结束收尾，界面上
            // 什么都不提示——现在提醒模型接着做，提醒过仍为空才明确报错
            if cancel.load(Ordering::Relaxed) {
                stopped(messages, summary);
                return;
            }
            empties += 1;
            if empties > MAX_EMPTY_REPLIES {
                persist(&messages, persist_from + 1);
                send(AgentEvent::Error(empty_reply_error()));
                return;
            }
            send(AgentEvent::Notice("模型返回了空回复，请它继续".into()));
            messages.push(Message::user(&format!(
                "{NUDGE}你上一条回复是空的：既没有文字，也没有工具调用。请从中断的地方接着做：直接给出具体内容或调用工具，不要重复已经完成的步骤。"
            )));
            continue;
        }
        empties = 0;
        messages.push(turn.to_message());
        if turn.tool_calls.is_empty() {
            // 新的设计：没做完整的设计检查、或者打磨还没做完，就想结束——提醒它继续
            if let Some(note) = polish_nudge(&state, &doc, fresh, &mut nudges) {
                send(AgentEvent::Notice("初稿还需要打磨，继续推敲".into()));
                messages.push(Message::user(&note));
                continue;
            }
            persist(&messages, persist_from + 1);
            send(AgentEvent::Done {
                messages,
                cancelled: false,
                summary,
            });
            return;
        }
        // 流中已执行的工具：结果消息按调用顺序并入（assistant 消息之后）。
        // ToolReady 与 take_turn 同序同名过滤，tool_msgs 恰是 tool_calls 的前缀。
        let executed = tool_msgs.len();
        messages.extend(tool_msgs);
        // 未在流中执行的工具（直接给 Done 的测试脚本）：照旧执行。
        // 流中被取消的那次请求里一个都不会在流中执行，余下的在下面统一补结果。
        let planned = turn.tool_calls;
        let mut stopped_from = None;
        for (i, call) in planned.iter().enumerate() {
            if cancel.load(Ordering::Relaxed) {
                stopped_from = Some(i);
                break;
            }
            if i >= executed {
                let payload = execute_tool(&mut doc, call, &send, &calls, &state, fresh);
                messages.push(Message::tool(&call.id, payload.to_string()));
            }
        }
        if let Some(from) = stopped_from {
            // 停止之后余下的调用都没有执行：逐个补上结果，历史里每次调用都有对应的结果
            // （流里已经执行过的那前 executed 个已有结果，不重复补）
            for call in &planned[from.max(executed)..] {
                messages.push(Message::tool(&call.id, stopped_result().to_string()));
            }
            stopped(messages, summary);
            return;
        }
        // 选定设计方向的那次调用之后，把方向写进对话：之后各轮都能看到，重新打开时也会显示
        if let Some((id, note)) = state.borrow_mut().note.take() {
            let at = messages
                .iter()
                .position(|m| m.role == "tool" && m.tool_call_id.as_deref() == Some(id.as_str()));
            if let Some(at) = at {
                messages.insert(at + 1, Message::user(&note));
            }
        }
    }
    persist(&messages, persist_from + 1);
    send(AgentEvent::Error(format!(
        "已达到单轮最大工具调用次数（{}），请继续描述下一步。",
        cfg.max_tool_rounds
    )));
}

/// 流式执行状态：回合线程的文档与已执行工具的结果消息（RefCell 供 sink 共享）。
struct EagerExec {
    doc: Document,
    tool_msgs: Vec<Message>,
}

/// 执行一次工具调用并发出对应事件（ToolStart/DocChanged/ToolEnd）；返回给模型的结果。
fn execute_tool(
    doc: &mut Document,
    call: &ToolCall,
    send: &dyn Fn(AgentEvent),
    calls: &std::cell::Cell<usize>,
    state: &std::cell::RefCell<TurnState>,
    fresh: bool,
) -> Value {
    let args = call.args().unwrap_or(serde_json::json!({}));
    send(AgentEvent::ToolStart {
        name: call.function.name.clone(),
        args: args.clone(),
    });
    // 新的设计：先提出并选定设计方向，再开始作画（查询与预览不受限制）
    if fresh && state.borrow().direction.is_none()
        && !matches!(
            call.function.name.as_str(),
            "propose_design_directions" | "list_shapes" | "list_regions" | "preview" | "check_design"
        )
    {
        let payload = serde_json::json!({
            "error": "这是一次新的设计：请先调用 propose_design_directions 提出 3 个设计方向，系统选定后再开始作画。"
        });
        send(AgentEvent::ToolEnd { ok: false, summary: summarize(&payload) });
        return payload;
    }
    let before = doc.clone();
    let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| tools::execute(doc, call)));
    let (ok, mut payload) = match run {
        Ok(Ok(v)) => {
            let n = calls.get() + 1;
            calls.set(n);
            // 成功的结果带上本回合的调用次数（方法论的"适可而止"以此为准）
            let mut v = v;
            if let Some(o) = v.as_object_mut() {
                o.insert("tool_calls".into(), Value::from(n));
            }
            (true, v)
        }
        Ok(Err(e)) => (false, serde_json::json!({ "error": e })),
        // 工具内部出了程序缺陷：把文档恢复成调用前的样子，当作一次失败的调用，
        // 不让整个回合中断（中断后这一回合的对话也就丢了）
        Err(_) => {
            *doc = before.clone();
            (false, serde_json::json!({ "error": "这次调用执行时程序出错，没有生效；请换一种做法" }))
        }
    };
    // 只读工具（list_*/preview）不产生文档变更事件
    if ok && *doc != before {
        send(AgentEvent::DocChanged(doc.clone()));
    }
    // 新的设计：初稿通过检查之后，造型上的修改要累计到 POLISH_CHANGES 处
    if fresh && ok {
        let mut st = state.borrow_mut();
        let changed = *doc != before;
        if changed {
            st.drew = true;
        }
        let alignment = matches!(call.function.name.as_str(), "fit_design" | "move_design");
        if !alignment && drawing_changed(&before, doc) && let Some(p) = st.polish.as_mut() {
            p.changes += 1;
        }
        if call.function.name == "check_design" {
            polish_gate(&mut st, &mut payload);
        }
    }
    send(AgentEvent::ToolEnd {
        ok,
        summary: summarize(&payload),
    });
    // 设计方向选定：对话面板里显示成卡片（排在这次工具调用之后）
    if ok {
        if let Some(d) = payload.get("selected").and_then(CreativeDirection::from_value) {
            let mut st = state.borrow_mut();
            st.direction = Some(d.clone());
            st.note = Some((call.id.clone(), d.message()));
            send(AgentEvent::Direction(d.label()));
        }
    }
    payload
}

/// 造型是否有改动：构建图形变了，或者有区域被填上、被取消填色（只换颜色不算）。
fn drawing_changed(before: &Document, doc: &Document) -> bool {
    if before.shapes != doc.shapes {
        return true;
    }
    let filled = |d: &Document| {
        (0..d.arrangement.faces.len()).map(|i| d.fill_color_of_face(i).is_some()).collect::<Vec<_>>()
    };
    filled(before) != filled(doc)
}

/// 设计检查之后给出打磨的进度，写进检查结果：第一次通过时说明还要打磨，
/// 造型修改累计够了才变成可以交付。还有需要修改的项时不提打磨。
fn polish_gate(state: &mut TurnState, payload: &mut Value) {
    let clean = payload
        .get("issues")
        .and_then(Value::as_array)
        .is_none_or(|v| v.iter().all(|i| i["level"] != "warn"));
    let Some(o) = payload.as_object_mut() else {
        return;
    };
    let polish = match (&mut state.polish, clean) {
        (None, false) => return,
        (slot @ None, true) => {
            *slot = Some(Polish::default());
            json!({ "required": true, "changes": 0, "note": POLISH_FIRST })
        }
        (Some(p), true) if p.changes >= POLISH_CHANGES => json!({
            "required": false,
            "changes": p.changes,
            "note": "打磨完成，可以交付。交付时说明初稿之后改了哪些地方、为什么。",
        }),
        (Some(p), false) => json!({
            "required": true,
            "changes": p.changes,
            "note": "打磨之后出现了需要修改的问题：先按 issues 修正，再检查一次。",
        }),
        (Some(p), true) => json!({
            "required": true,
            "changes": p.changes,
            "note": format!(
                "自初稿以来做了 {} 处造型修改，还差 {} 处：只改颜色、只调整整体位置不算。对照概念和 structure 再推敲，然后重新检查。",
                p.changes,
                POLISH_CHANGES - p.changes
            ),
        }),
    };
    o.insert("polish".into(), polish);
}

/// 模型想结束回合时，新的设计还没走完流程：返回一条写给模型的提醒（每种至多一次）。
fn polish_nudge(
    state: &std::cell::RefCell<TurnState>,
    doc: &Document,
    fresh: bool,
    nudges: &mut (bool, bool),
) -> Option<String> {
    let st = state.borrow();
    if !fresh || !st.drew || doc.filled_face_count() == 0 {
        return None;
    }
    if st.polish.is_none() {
        if nudges.0 {
            return None;
        }
        nudges.0 = true;
        return Some(format!(
            "{NUDGE}交付之前先调用 check_design 做一次完整的设计检查；通过之后按方法论的「打磨」一步推敲，再交付。"
        ));
    }
    let changes = st.polish.as_ref().map_or(0, |p| p.changes);
    if changes >= POLISH_CHANGES || nudges.1 {
        return None;
    }
    nudges.1 = true;
    Some(format!(
        "{NUDGE}还不能交付：初稿之后只做了 {changes} 处造型修改。请按「打磨」一步对照概念和预览找出可以更好的地方，至少再做 {} 处造型上的修改（只改颜色、只调整整体位置不算），然后调用 check_design。",
        POLISH_CHANGES - changes
    ))
}

/// 压缩：把旧消息请求模型总结为一条摘要（并入旧摘要），保留近期消息。
/// 摘要请求失败时回退为直接截断。会话文件里 append 一条 summary 行 + 保留消息。
fn compact(
    cfg: &LlmConfig,
    history: &mut Vec<Message>,
    summary: &mut Option<String>,
    doc_path: Option<&Path>,
    send: &dyn Fn(AgentEvent),
    request: &RequestFn<'_>,
) {
    // 至少压掉一半，避免反复触发
    let keep = COMPACT_KEEP.min(history.len() / 2).max(1);
    let split = history.len() - keep;
    let (old, recent) = history.split_at(split);
    // 摘要请求瘦身：工具输出是体积大头（ASCII 预览图、区域列表等），对总结没有全文价值，
    // 截到 300 字符；开头若是孤立的 tool 消息（接口要求 assistant 在前）则跳过
    let slim = |m: &Message| {
        if m.role == "tool" && m.content.chars().count() > 300 {
            let cut: String = m.content.chars().take(300).collect();
            Message {
                role: m.role.clone(),
                content: format!("{cut}…（截断）"),
                tool_calls: m.tool_calls.clone(),
                tool_call_id: m.tool_call_id.clone(),
            }
        } else {
            m.clone()
        }
    };
    let old_slim: Vec<Message> = old.iter().map(slim).skip_while(|m| m.role == "tool").collect();
    let mut msgs = vec![Message::system(
        "把下面这段 logo 设计对话压缩成一段简洁的中文摘要：保留用户的核心需求、已经确定的构图与配色、尚未完成的调整。直接输出摘要正文。",
    )];
    msgs.extend(old_slim);
    if let Some(s) = summary.as_deref() {
        msgs.push(Message::user(&format!("（先前已有摘要，请合并）{s}")));
    }
    // 用户视角只有两个状态：正在压缩 → 已压缩（分隔线）。摘要成败的细节不展示。
    send(AgentEvent::Compacting);
    // 摘要请求的输出不进聊天面板，只在本地收集文字
    let mut text = String::new();
    let summarized = {
        let mut sink = |ev: LlmEvent| match ev {
            LlmEvent::Delta(s) => text.push_str(&s),
            LlmEvent::Done(t) => {
                if !t.text.is_empty() {
                    text = t.text;
                }
            }
            // 摘要请求不带工具，不会出现
            LlmEvent::ToolReady(_) => {}
            // 摘要请求只要文字，不显示思考进度
            LlmEvent::Reasoning(_) => {}
            LlmEvent::Error(_) => {}
        };
        request(cfg, &msgs, &Value::Null, &mut sink)
            .ok()
            .filter(|_| !text.trim().is_empty())
            .map(|_| text)
    };
    match summarized {
        Some(text) => {
            *summary = Some(text.trim().to_string());
            *history = recent.to_vec();
            if let Some(path) = doc_path {
                let _ = session_store::append_compaction(path, summary.as_deref().unwrap(), keep);
            }
            send(AgentEvent::Compacted(split));
        }
        None => {
            // 摘要失败退回截断：对用户同样是一条分隔线（完整历史仍在会话文件里）
            *history = recent.to_vec();
            send(AgentEvent::Compacted(split));
        }
    }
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
        // 请求日志放在数据目录下；停止时请求层立即断开，不等模型把这一轮生成完
        let log = crate::agent::llm::log_path();
        run_turn(
            &cfg,
            input,
            doc,
            &tx,
            &|cfg, msgs, tools, sink| {
                crate::agent::llm::request_blocking_with_hook(
                    cfg,
                    msgs,
                    tools,
                    sink,
                    &crate::agent::llm::RequestOptions {
                        hook: Some(&hook),
                        cancel: Some(&cancel),
                        log: Some(&log),
                    },
                )
            },
            &cancel,
        );
    });
    rx
}

