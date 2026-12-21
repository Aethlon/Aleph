//! The shared HARU agent loop.
//!
//! One task is: system prompt + user message -> model turn -> zero or more
//! tool calls -> tool results -> repeat until the model answers without a tool
//! call. The loop owns turn limits, the wall-clock deadline, cancellation,
//! repeated-call detection, the JSON action fallback and the transcript.
//!
//! The loop is deliberately transport- and host-agnostic:
//!
//! * [`Provider`] is one chat-completion call. The headless server implements
//!   it with `reqwest`; the desktop can implement it over its existing
//!   dialect-aware client.
//! * [`ToolExecutor`] runs one tool call. The headless server backs it with
//!   `haru_host::HaruHost`; the desktop backs it with its tool router.
//! * [`EventSink`] receives turn/tool progress for streaming to a client.
//!
//! Extracting this loop is what makes a harness fix land in every host at
//! once instead of being copied into the headless server.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub mod dispatch;
pub mod retry;
pub mod wake_gate;

/// Default model turns for one run.
pub const DEFAULT_MAX_TURNS: u32 = 16;
/// Default wall-clock budget for one run.
pub const DEFAULT_TIMEOUT_MS: u64 = 600_000;
/// Identical tool calls with identical arguments allowed before the run fails.
pub const MAX_IDENTICAL_CALLS: u32 = 5;
/// At this count the loop nudges the model to change approach.
pub const REPEAT_WARNING_AT: u32 = 3;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ChatMessage {
    pub role: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<Vec<ToolCall>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
}

impl ChatMessage {
    pub fn system(content: impl Into<String>) -> Self {
        Self {
            role: "system".into(),
            content: Some(content.into()),
            tool_calls: None,
            tool_call_id: None,
        }
    }

    pub fn user(content: impl Into<String>) -> Self {
        Self {
            role: "user".into(),
            content: Some(content.into()),
            tool_calls: None,
            tool_call_id: None,
        }
    }

    pub fn assistant_tool_calls(content: Option<String>, tool_calls: Vec<ToolCall>) -> Self {
        Self {
            role: "assistant".into(),
            content,
            tool_calls: Some(tool_calls),
            tool_call_id: None,
        }
    }

    pub fn tool(call_id: impl Into<String>, content: impl Into<String>) -> Self {
        Self {
            role: "tool".into(),
            content: Some(content.into()),
            tool_calls: None,
            tool_call_id: Some(call_id.into()),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ToolCall {
    #[serde(default)]
    pub id: String,
    #[serde(rename = "type", default = "function_type")]
    pub kind: String,
    pub function: FunctionCall,
}

fn function_type() -> String {
    "function".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FunctionCall {
    pub name: String,
    #[serde(default)]
    pub arguments: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Reply {
    pub content: Option<String>,
    pub tool_calls: Vec<ToolCall>,
}

impl Reply {
    pub fn text(content: impl Into<String>) -> Self {
        Self {
            content: Some(content.into()),
            tool_calls: Vec::new(),
        }
    }

    pub fn calls(content: Option<String>, tool_calls: Vec<ToolCall>) -> Self {
        Self {
            content,
            tool_calls,
        }
    }
}

/// One chat-completion call. Implementations translate their provider dialect
/// and return a normalized [`Reply`].
#[async_trait]
pub trait Provider: Send + Sync {
    async fn complete(&self, messages: &[ChatMessage], tools: &[Value]) -> Result<Reply, String>;
}

/// Progress a run reports after each tool call. The executor owns these
/// counters; the loop only forwards them so a host can update its own view.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ExecutorSnapshot {
    pub tool_calls: u32,
    pub writes: u32,
    pub checkpoint: Option<String>,
    pub checkpoint_short: Option<String>,
}

/// Runs one tool call. `execute` returns the text the model sees; a result that
/// starts with `error:` is reported as a failed tool call.
#[async_trait]
pub trait ToolExecutor: Send + Sync {
    async fn execute(&mut self, name: &str, args: &Value) -> Result<String, String>;

    /// Cooperative cancellation. Checked before every turn and every tool call.
    fn cancelled(&self) -> bool {
        false
    }

    /// Counters after the most recent tool call.
    fn snapshot(&self) -> ExecutorSnapshot {
        ExecutorSnapshot::default()
    }
}

/// One progress event. Borrowed strings keep the hot path allocation-free.
#[derive(Debug, Clone, PartialEq)]
pub enum RunEvent<'a> {
    Turn {
        turn: u32,
    },
    Tool {
        turn: u32,
        name: &'a str,
        ok: bool,
        json_fallback: bool,
        snapshot: ExecutorSnapshot,
    },
    EmptyReply {
        turn: u32,
    },
}

pub trait EventSink {
    fn event(&self, event: RunEvent<'_>);
}

/// Sink for callers that do not stream progress.
pub struct NoopSink;

impl EventSink for NoopSink {
    fn event(&self, _event: RunEvent<'_>) {}
}

/// Sink that records every event. Useful in tests and for a durable audit log.
#[derive(Debug, Default)]
pub struct RecordingSink {
    pub events: std::sync::Mutex<Vec<String>>,
}

impl EventSink for RecordingSink {
    fn event(&self, event: RunEvent<'_>) {
        let line = match event {
            RunEvent::Turn { turn } => format!("turn {turn}"),
            RunEvent::Tool {
                turn,
                name,
                ok,
                json_fallback,
                snapshot,
            } => format!(
                "turn {turn}: {name} {} (tools {}, writes {}, checkpoint {:?}){}",
                if ok { "ok" } else { "error" },
                snapshot.tool_calls,
                snapshot.writes,
                snapshot.checkpoint_short,
                if json_fallback { " [json]" } else { "" }
            ),
            RunEvent::EmptyReply { turn } => format!("turn {turn}: empty reply"),
        };
        if let Ok(mut events) = self.events.lock() {
            events.push(line);
        }
    }
}

#[derive(Debug, Clone)]
pub struct RunRequest {
    pub system: String,
    pub user: String,
    pub tools: Vec<Value>,
    pub max_turns: u32,
    pub timeout_ms: u64,
    /// Accept `{"tool": "...", "arguments": {...}}` answers from endpoints
    /// without native tool calling.
    pub json_fallback: bool,
}

impl RunRequest {
    pub fn new(system: impl Into<String>, user: impl Into<String>) -> Self {
        Self {
            system: system.into(),
            user: user.into(),
            tools: Vec::new(),
            max_turns: DEFAULT_MAX_TURNS,
            timeout_ms: DEFAULT_TIMEOUT_MS,
            json_fallback: true,
        }
    }

    pub fn with_tools(mut self, tools: Vec<Value>) -> Self {
        self.tools = tools;
        self
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct RunOutcome {
    pub answer: String,
    pub turns: u32,
    pub tool_calls: u32,
    pub transcript: Vec<String>,
    pub cancelled: bool,
}

/// Run one task to completion.
pub async fn run<P, E, S>(
    provider: &P,
    executor: &mut E,
    sink: &S,
    request: RunRequest,
) -> Result<RunOutcome, String>
where
    P: Provider + ?Sized,
    E: ToolExecutor + ?Sized,
    S: EventSink + ?Sized,
{
    let max_turns = request.max_turns.clamp(1, 60);
    let timeout_ms = request.timeout_ms.clamp(10_000, 3_600_000);
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);

    let mut messages = vec![
        ChatMessage::system(request.system),
        ChatMessage::user(request.user),
    ];
    let mut transcript: Vec<String> = Vec::new();
    let mut answer: Option<String> = None;
    let mut cancelled = false;
    let mut repeats: HashMap<String, u32> = HashMap::new();
    let mut empty_replies = 0u32;
    let mut turns_used = 0u32;
    let mut tool_calls = 0u32;

    for turn in 1..=max_turns {
        turns_used = turn;
        if executor.cancelled() {
            cancelled = true;
            break;
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "task timed out after {timeout_ms} ms (turn {turn}, {tool_calls} tool calls)"
            ));
        }
        sink.event(RunEvent::Turn { turn });

        let reply = provider.complete(&messages, &request.tools).await?;
        if !reply.tool_calls.is_empty() {
            let calls = reply.tool_calls;
            messages.push(ChatMessage::assistant_tool_calls(
                reply.content,
                calls.clone(),
            ));
            for call in calls {
                if executor.cancelled() {
                    cancelled = true;
                    break;
                }
                let args = parse_arguments(&call.function.arguments);
                let key = format!("{}:{}", call.function.name, call.function.arguments);
                let count = repeats.entry(key).or_insert(0);
                *count += 1;
                let result = match executor.execute(&call.function.name, &args).await {
                    Ok(text) => text,
                    Err(error) => format!("error: {error}"),
                };
                tool_calls += 1;
                let ok = !result.starts_with("error:");
                let snapshot = executor.snapshot();
                sink.event(RunEvent::Tool {
                    turn,
                    name: &call.function.name,
                    ok,
                    json_fallback: false,
                    snapshot,
                });
                transcript.push(format!(
                    "turn {turn}: {}({}) -> {}",
                    call.function.name,
                    summarize_args(&args),
                    first_line(&result)
                ));
                messages.push(ChatMessage::tool(call.id.clone(), result));
                if *count >= MAX_IDENTICAL_CALLS {
                    return Err(format!(
                        "no progress: {} was called {count} times with identical arguments",
                        call.function.name
                    ));
                }
                if *count == REPEAT_WARNING_AT {
                    messages.push(ChatMessage::user(
                        "You are repeating the same tool call with identical arguments. Change the approach, use a different tool, or finish with your answer.",
                    ));
                }
            }
            if cancelled {
                break;
            }
            continue;
        }

        let content = reply.content.unwrap_or_default();
        if request.json_fallback {
            if let Some((name, args)) = parse_envelope(&content) {
                let result = match executor.execute(&name, &args).await {
                    Ok(text) => text,
                    Err(error) => format!("error: {error}"),
                };
                tool_calls += 1;
                let snapshot = executor.snapshot();
                sink.event(RunEvent::Tool {
                    turn,
                    name: &name,
                    ok: !result.starts_with("error:"),
                    json_fallback: true,
                    snapshot,
                });
                transcript.push(format!(
                    "turn {turn}: {name}({}) [json] -> {}",
                    summarize_args(&args),
                    first_line(&result)
                ));
                messages.push(ChatMessage::user(format!(
                    "Tool result for {name}:\n{result}\n\nContinue, or answer without a tool call when done."
                )));
                continue;
            }
        }
        if content.trim().is_empty() {
            empty_replies += 1;
            sink.event(RunEvent::EmptyReply { turn });
            transcript.push(format!("turn {turn}: empty model reply"));
            if empty_replies >= 2 {
                return Err("model returned two empty replies".to_string());
            }
            messages.push(ChatMessage::user(
                "Your reply was empty. Either call a tool or write the final answer.",
            ));
            continue;
        }
        answer = Some(content);
        break;
    }

    if cancelled {
        return Ok(RunOutcome {
            answer: answer.unwrap_or_else(|| "Task cancelled.".to_string()),
            turns: turns_used,
            tool_calls,
            transcript,
            cancelled: true,
        });
    }

    let answer = answer.ok_or_else(|| {
        format!("turn limit reached ({max_turns}) without a final answer; {tool_calls} tool calls")
    })?;

    Ok(RunOutcome {
        answer,
        turns: turns_used,
        tool_calls,
        transcript,
        cancelled: false,
    })
}

pub fn parse_arguments(raw: &str) -> Value {
    if raw.trim().is_empty() {
        return json!({});
    }
    serde_json::from_str(raw).unwrap_or_else(|_| json!({ "raw": raw }))
}

/// A model that cannot call tools natively may answer with
/// `{"tool": "...", "arguments": {...}}`. Treat only that shape as an action.
pub fn parse_envelope(content: &str) -> Option<(String, Value)> {
    let text = content.trim();
    let text = text.strip_prefix("```json").unwrap_or(text);
    let text = text.strip_suffix("```").unwrap_or(text).trim();
    let value: Value = serde_json::from_str(text).ok()?;
    let object = value.as_object()?;
    let name = object
        .get("tool")
        .or_else(|| object.get("name"))
        .and_then(Value::as_str)?
        .trim();
    if name.is_empty() {
        return None;
    }
    let args = object
        .get("arguments")
        .or_else(|| object.get("input"))?
        .clone();
    Some((name.to_string(), args))
}

pub fn summarize_args(args: &Value) -> String {
    let text = args.to_string();
    if text.len() <= 120 {
        text
    } else {
        format!("{}...", &text.chars().take(117).collect::<String>())
    }
}

pub fn first_line(text: &str) -> String {
    text.lines()
        .next()
        .unwrap_or_default()
        .chars()
        .take(160)
        .collect()
}

pub fn cap(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut end = max;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    format!(
        "{}\n... (truncated, {} bytes total)",
        &text[..end],
        text.len()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use std::sync::Mutex;

    struct ScriptedProvider {
        replies: Mutex<Vec<Reply>>,
        calls: AtomicU32,
        last_messages: Mutex<Vec<ChatMessage>>,
    }

    impl ScriptedProvider {
        fn new(replies: Vec<Reply>) -> Self {
            Self {
                replies: Mutex::new(replies),
                calls: AtomicU32::new(0),
                last_messages: Mutex::new(Vec::new()),
            }
        }
    }

    #[async_trait]
    impl Provider for ScriptedProvider {
        async fn complete(
            &self,
            messages: &[ChatMessage],
            _tools: &[Value],
        ) -> Result<Reply, String> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            *self.last_messages.lock().unwrap() = messages.to_vec();
            let mut replies = self.replies.lock().unwrap();
            if replies.is_empty() {
                return Ok(Reply::text("done"));
            }
            Ok(replies.remove(0))
        }
    }

    struct RecordingExecutor {
        calls: Vec<(String, Value)>,
        cancelled: ArcFlag,
        checkpoint: Option<String>,
    }

    #[derive(Clone, Default)]
    struct ArcFlag(std::sync::Arc<AtomicBool>);

    impl ArcFlag {
        fn set(&self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    impl RecordingExecutor {
        fn new() -> Self {
            Self {
                calls: Vec::new(),
                cancelled: ArcFlag::default(),
                checkpoint: None,
            }
        }
    }

    #[async_trait]
    impl ToolExecutor for RecordingExecutor {
        async fn execute(&mut self, name: &str, args: &Value) -> Result<String, String> {
            self.calls.push((name.to_string(), args.clone()));
            if name == "write_file" {
                self.checkpoint = Some("cp-1".to_string());
            }
            Ok(format!("result of {name}"))
        }

        fn cancelled(&self) -> bool {
            self.cancelled.0.load(Ordering::SeqCst)
        }

        fn snapshot(&self) -> ExecutorSnapshot {
            ExecutorSnapshot {
                tool_calls: self.calls.len() as u32,
                writes: self
                    .calls
                    .iter()
                    .filter(|(name, _)| name == "write_file")
                    .count() as u32,
                checkpoint: self.checkpoint.clone(),
                checkpoint_short: self.checkpoint.as_ref().map(|_| "cp-1".to_string()),
            }
        }
    }

    fn call(id: &str, name: &str, arguments: &str) -> ToolCall {
        ToolCall {
            id: id.to_string(),
            kind: "function".to_string(),
            function: FunctionCall {
                name: name.to_string(),
                arguments: arguments.to_string(),
            },
        }
    }

    fn request() -> RunRequest {
        RunRequest::new("system", "goal")
    }

    #[tokio::test]
    async fn native_tool_call_then_answer() {
        let provider = ScriptedProvider::new(vec![
            Reply::calls(None, vec![call("c1", "read_file", r#"{"path":"a.rs"}"#)]),
            Reply::text("final answer"),
        ]);
        let mut executor = RecordingExecutor::new();
        let sink = RecordingSink::default();
        let outcome = run(&provider, &mut executor, &sink, request())
            .await
            .unwrap();
        assert_eq!(outcome.answer, "final answer");
        assert_eq!(outcome.turns, 2);
        assert_eq!(outcome.tool_calls, 1);
        assert_eq!(executor.calls[0].0, "read_file");
        assert!(outcome.transcript[0].contains("read_file"));
        let messages = provider.last_messages.lock().unwrap();
        assert!(
            messages
                .iter()
                .any(|message| message.role == "tool"
                    && message.tool_call_id.as_deref() == Some("c1"))
        );
        let events = sink.events.lock().unwrap();
        assert!(events.iter().any(|event| event.contains("read_file ok")));
    }

    #[tokio::test]
    async fn json_envelope_is_a_tool_call() {
        let provider = ScriptedProvider::new(vec![
            Reply::text(r#"{"tool":"grep","arguments":{"pattern":"fn main"}}"#),
            Reply::text("found it"),
        ]);
        let mut executor = RecordingExecutor::new();
        let outcome = run(&provider, &mut executor, &NoopSink, request())
            .await
            .unwrap();
        assert_eq!(outcome.answer, "found it");
        assert_eq!(executor.calls[0].0, "grep");
        assert_eq!(executor.calls[0].1["pattern"], "fn main");
    }

    #[tokio::test]
    async fn repeated_identical_calls_stop_the_run() {
        let provider = ScriptedProvider::new(vec![
            Reply::calls(None, vec![call("c1", "read_file", r#"{"path":"a.rs"}"#)]),
            Reply::calls(None, vec![call("c2", "read_file", r#"{"path":"a.rs"}"#)]),
            Reply::calls(None, vec![call("c3", "read_file", r#"{"path":"a.rs"}"#)]),
            Reply::calls(None, vec![call("c4", "read_file", r#"{"path":"a.rs"}"#)]),
            Reply::calls(None, vec![call("c5", "read_file", r#"{"path":"a.rs"}"#)]),
        ]);
        let mut executor = RecordingExecutor::new();
        let error = run(&provider, &mut executor, &NoopSink, request())
            .await
            .unwrap_err();
        assert!(error.contains("no progress"), "{error}");
        assert_eq!(executor.calls.len(), 5);
    }

    #[tokio::test]
    async fn cancellation_before_a_turn_does_not_call_the_provider() {
        let provider = ScriptedProvider::new(vec![Reply::text("never")]);
        let mut executor = RecordingExecutor::new();
        executor.cancelled.set();
        let outcome = run(&provider, &mut executor, &NoopSink, request())
            .await
            .unwrap();
        assert!(outcome.cancelled);
        assert_eq!(outcome.answer, "Task cancelled.");
        assert_eq!(provider.calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn two_empty_replies_are_an_error() {
        let provider = ScriptedProvider::new(vec![Reply::text(""), Reply::text("")]);
        let mut executor = RecordingExecutor::new();
        let error = run(&provider, &mut executor, &NoopSink, request())
            .await
            .unwrap_err();
        assert!(error.contains("two empty replies"), "{error}");
    }

    #[tokio::test]
    async fn turn_limit_is_reported() {
        struct CountingProvider(AtomicU32);
        #[async_trait]
        impl Provider for CountingProvider {
            async fn complete(
                &self,
                _messages: &[ChatMessage],
                _tools: &[Value],
            ) -> Result<Reply, String> {
                let n = self.0.fetch_add(1, Ordering::SeqCst);
                Ok(Reply::calls(
                    None,
                    vec![call(
                        &format!("c{n}"),
                        "read_file",
                        &format!(r#"{{"path":"file{n}.rs"}}"#),
                    )],
                ))
            }
        }
        let provider = CountingProvider(AtomicU32::new(0));
        let mut executor = RecordingExecutor::new();
        let mut request = request();
        request.max_turns = 2;
        let error = run(&provider, &mut executor, &NoopSink, request)
            .await
            .unwrap_err();
        assert!(error.contains("turn limit reached (2)"), "{error}");
    }

    #[tokio::test]
    async fn tools_are_forwarded_to_the_provider() {
        struct ToolAwareProvider(Mutex<Vec<Value>>);
        #[async_trait]
        impl Provider for ToolAwareProvider {
            async fn complete(
                &self,
                _messages: &[ChatMessage],
                tools: &[Value],
            ) -> Result<Reply, String> {
                *self.0.lock().unwrap() = tools.to_vec();
                Ok(Reply::text("done"))
            }
        }
        let provider = ToolAwareProvider(Mutex::new(Vec::new()));
        let mut executor = RecordingExecutor::new();
        let mut request = request();
        request.tools = vec![json!({
            "type": "function",
            "function": { "name": "read_file", "parameters": { "type": "object" } }
        })];
        run(&provider, &mut executor, &NoopSink, request)
            .await
            .unwrap();
        let seen = provider.0.lock().unwrap();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0]["function"]["name"], "read_file");
    }

    #[test]
    fn envelope_only_accepts_tool_shapes() {
        let action = parse_envelope(r#"{"tool":"read_file","arguments":{"path":"a.rs"}}"#).unwrap();
        assert_eq!(action.0, "read_file");
        assert_eq!(action.1["path"], "a.rs");
        assert!(parse_envelope(r#"{"summary":"done"}"#).is_none());
        assert!(parse_envelope("plain prose").is_none());
    }

    #[test]
    fn cap_respects_utf8_boundaries() {
        let text = "a".repeat(10) + &"é".repeat(10);
        let capped = cap(&text, 11);
        assert!(capped.starts_with('a'));
        assert!(capped.contains("truncated"));
    }
}
