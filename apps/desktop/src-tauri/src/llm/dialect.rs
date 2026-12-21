//! Wire formats.
//!
//! Three dialects cover every provider in [`crate::llm::catalog`]: Anthropic,
//! Gemini, and the OpenAI-compatible Chat Completions format that ~15 vendors
//! (OpenAI, OpenRouter, DeepSeek, Grok, Kimi, GLM, MiMo, Azure, Groq, Together,
//! Fireworks, NVIDIA, Mistral, …) all speak. A fourth, `LocalDialect`, wraps
//! the OpenAI shape with local-server semantics.
//!
//! Each dialect owns three jobs and nothing else:
//!   * [`Dialect::build`] - [`LlmRequest`] -> URL + headers + JSON body
//!   * [`Dialect::parse`] - one complete response body -> [`LlmResponse`]
//!   * [`Dialect::apply_stream_event`] - fold one SSE frame into a
//!     [`StreamState`]
//!
//! That split is what makes the module testable without a network: everything
//! except the actual `reqwest` send is a pure function over `serde_json`.
//!
//! Logic ported from `swarm/llm.rs`:
//!   * Anthropic `content_block_delta` / `input_json_delta` / `thinking_delta`,
//!     and the fact that Anthropic ships the *first* text/thinking fragment
//!     inside `content_block_start` rather than as a delta (llm.rs:1071-1094).
//!   * OpenAI tool-call fragment reassembly keyed by the API's `index`
//!     (llm.rs:1032-1051).
//!   * The `[DONE]` sentinel and bare-JSON-lines (Ollama) frames
//!     (llm.rs:981, :990-1002).
//!   * DeepSeek's `reasoning_content` must be echoed back on tool-call turns.
//!
//! Bugs fixed rather than ported:
//!   * Anthropic tool calls were accumulated into a single
//!     `Option<(id, name, args)>` (llm.rs:950), so a parallel tool call
//!     silently dropped all but the last. Fragments are keyed by content-block
//!     index here.
//!   * Consecutive same-role messages were emitted as separate entries, which
//!     Anthropic and Gemini reject outright once two tool calls land in one
//!     turn. They are merged.

use serde::Serialize;
use serde_json::{json, Map, Value};

use super::catalog::{self, AuthStyle, Pricing};
use super::error::{redact_url, LlmError};
use super::native_replay::ReasoningDetailsAccumulator;
use super::types::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub enum DialectId {
    OpenAi,
    /// OpenAI's Responses API (`POST /responses`). Same vendor as [`DialectId::OpenAi`],
    /// different wire shape; several models are served only over this route.
    Responses,
    Anthropic,
    Gemini,
    Local,
}

impl DialectId {
    pub fn as_str(&self) -> &'static str {
        match self {
            DialectId::OpenAi => "openai",
            DialectId::Responses => "responses",
            DialectId::Anthropic => "anthropic",
            DialectId::Gemini => "gemini",
            DialectId::Local => "local",
        }
    }

    /// The native-harness dialect for one provider route id, when HARU speaks
    /// that wire format.
    ///
    /// Route ids come from the provider catalog (`chat-completions`,
    /// `responses`, `messages`, `generate-content`, `interactions`, ...). A
    /// `None` means the model is still listed (so the picker can explain why)
    /// but cannot be run.
    pub fn from_route(api: &str) -> Option<DialectId> {
        match api.trim() {
            "chat-completions" => Some(DialectId::OpenAi),
            "responses" => Some(DialectId::Responses),
            "messages" => Some(DialectId::Anthropic),
            _ => None,
        }
    }
}

/// A fully-resolved HTTP request. Holding this separately from the transport
/// is what lets tests assert the URL, the auth header shape and the serialized
/// tool schemas without touching a socket.
#[derive(Clone, PartialEq, Serialize)]
pub struct PreparedRequest {
    pub url: String,
    pub method: Method,
    pub headers: Vec<(String, String)>,
    pub body: Value,
}

impl std::fmt::Debug for PreparedRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // edact_url covers QueryKey-style credentials that live in the URL.
        std::fmt::Debug::fmt(
            &super::error::PreparedRequestDebug {
                url: &redact_url(&self.url),
                method: self.method,
                headers: &self.headers,
                body: &self.body,
            },
            f,
        )
    }
}

// ---------------------------------------------------------------------------
// SSE framing (transport-level, wire-format independent)
// ---------------------------------------------------------------------------

/// One parsed SSE frame.
///
/// The variants beyond `Event` exist because `[DONE]` and `:` comment lines are
/// not data, and folding them into `Event` would force every dialect to
/// re-string-compare `"[DONE]"` (which is what `swarm/llm.rs:981` did).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SseEvent {
    Event {
        event: Option<String>,
        data: String,
    },
    /// The OpenAI-compatible end-of-stream sentinel.
    Done,
    /// `:` keep-alive.
    Comment(String),
}

impl SseEvent {
    pub fn is_done(&self) -> bool {
        matches!(self, SseEvent::Done)
    }
}

/// Incremental SSE frame decoder. Feed it bytes, get back frames.
///
/// Also tolerates the non-SSE shapes real servers emit:
///   * bare JSON lines with no `data:` prefix (Ollama's `/api/chat`)
///   * a single pretty-printed JSON body when the server ignored `stream: true`
///     (the caller detects this via [`StreamState::recognized`] and falls back
///     to [`Dialect::parse`])
#[derive(Debug, Default)]
pub struct SseDecoder {
    buf: String,
    event: Option<String>,
    data: Vec<String>,
    /// Set when the bytes fed to the current `push_with_activity` completed a
    /// non-comment line. The streaming transport uses this to keep its stall
    /// budget anchored to real payload activity: `:` keep-alive comments must
    /// not be able to hold a dead response open forever.
    saw_semantic: bool,
}

impl SseDecoder {
    pub fn new() -> Self {
        SseDecoder::default()
    }

    pub fn push(&mut self, chunk: &[u8]) -> Vec<SseEvent> {
        self.push_with_activity(chunk).0
    }

    /// As [`SseDecoder::push`], and report whether this chunk carried anything
    /// other than SSE keep-alive comments. A comment-only chunk deliberately
    /// returns `false`, and so does a partial comment line; a complete data
    /// line, a bare JSON line, or a buffered partial data line returns `true`.
    ///
    /// This is transport bookkeeping, not wire-format parsing, so it belongs
    /// next to the decoder rather than in every dialect.
    pub fn push_with_activity(&mut self, chunk: &[u8]) -> (Vec<SseEvent>, bool) {
        self.saw_semantic = false;
        self.buf.push_str(&String::from_utf8_lossy(chunk));
        let mut out = Vec::new();
        while let Some(pos) = self.buf.find('\n') {
            // Drain the terminator too - `drain(..pos)` with `pos == 0` would
            // remove nothing and spin forever on a blank line.
            let line: String = self.buf.drain(..=pos).collect();
            let line = line.trim_end_matches('\n').trim_end_matches('\r');
            self.consume_line(line, &mut out);
        }
        // A frame split across TCP chunks has not completed a line yet. Bytes
        // that are clearly not a comment are still payload activity, so a slow
        // drip of a large JSON frame does not look like a stall.
        let pending = self.buf.trim_start();
        let semantic = self.saw_semantic || (!pending.is_empty() && !pending.starts_with(':'));
        (out, semantic)
    }

    /// Flush a frame that was not terminated by a blank line.
    pub fn finish(&mut self) -> Vec<SseEvent> {
        let tail = std::mem::take(&mut self.buf);
        if !tail.trim().is_empty() {
            let mut out = Vec::new();
            self.consume_line(tail.trim_end_matches('\r'), &mut out);
            self.flush(&mut out);
            return out;
        }
        let mut out = Vec::new();
        self.flush(&mut out);
        out
    }

    fn consume_line(&mut self, line: &str, out: &mut Vec<SseEvent>) {
        if line.trim().is_empty() {
            self.flush(out);
            return;
        }
        if let Some(rest) = line.strip_prefix(':') {
            out.push(SseEvent::Comment(rest.to_string()));
            return;
        }
        // Everything below is payload or frame metadata, never a keep-alive.
        self.saw_semantic = true;
        if let Some(rest) = line.strip_prefix("event:") {
            self.event = Some(rest.trim().to_string());
            return;
        }
        if line.starts_with("id:") || line.starts_with("retry:") {
            return;
        }
        if let Some(rest) = line.strip_prefix("data:") {
            let payload = rest.strip_prefix(' ').unwrap_or(rest);
            self.data.push(payload.to_string());
            return;
        }
        // Bare line: Ollama native streaming, or a whole JSON body on one line.
        self.flush(out);
        self.data.push(line.to_string());
        self.flush(out);
    }

    fn flush(&mut self, out: &mut Vec<SseEvent>) {
        if self.data.is_empty() {
            self.event = None;
            return;
        }
        let joined = self.data.join("\n");
        let event = self.event.take();
        self.data.clear();
        if joined.trim() == "[DONE]" {
            out.push(SseEvent::Done);
        } else {
            out.push(SseEvent::Event {
                event,
                data: joined,
            });
        }
    }
}

// ---------------------------------------------------------------------------
// Streaming accumulator
// ---------------------------------------------------------------------------

/// A tool call being assembled from fragments. `index` is the provider's own
/// ordering key (OpenAI `delta.tool_calls[].index`, Anthropic content-block
/// index, Gemini emission order) and is what keeps parallel calls apart.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct ToolFragment {
    pub index: usize,
    pub id: Option<String>,
    pub name: String,
    pub arguments_raw: String,
}

/// Shared accumulator shape for every dialect's stream.
#[derive(Debug, Default)]
pub struct StreamState {
    pub text: String,
    pub reasoning: String,
    pub tools: Vec<ToolFragment>,
    pub usage: Usage,
    pub finish_reason: Option<FinishReason>,
    pub model: Option<String>,
    /// Frames handed to the dialect so far.
    pub frames: usize,
    /// Set once a frame matched this dialect's shape. When it stays `false`
    /// the transport fell back to parsing the whole body.
    pub recognized: bool,
    pub done: bool,
    /// Last raw body/chunk, for debugging.
    pub raw: Value,
    /// Dialect-private scratch (block indices, counters).
    pub scratch: Value,
    /// Tool indices whose [`LlmEvent::ToolCallReady`] has already been queued,
    /// so detecting the call a second time (a later fragment, `finish_reason`,
    /// or a repeated chunk) can never fire the hook twice.
    ready_indices: Vec<usize>,
    /// The tool index currently receiving fragments (OpenAI-compatible only).
    active_tool_index: Option<usize>,
    /// Exact opaque `reasoning_details` fragments. Bounded and discarded as a
    /// whole on overflow or conflict; never converted to text.
    reasoning_details: ReasoningDetailsAccumulator,
    pending: Vec<LlmEvent>,
}

impl StreamState {
    pub fn new() -> Self {
        StreamState::default()
    }

    pub fn push_text(&mut self, t: &str) {
        if t.is_empty() {
            return;
        }
        self.text.push_str(t);
        self.pending.push(LlmEvent::TextDelta(t.to_string()));
    }

    pub fn push_reasoning(&mut self, t: &str) {
        if t.is_empty() {
            return;
        }
        self.reasoning.push_str(t);
        self.pending.push(LlmEvent::ReasoningDelta(t.to_string()));
    }

    /// Fragment for `index`, created on first sight. Kept in index order.
    pub fn tool_mut(&mut self, index: usize) -> &mut ToolFragment {
        if let Some(pos) = self.tools.iter().position(|t| t.index == index) {
            return &mut self.tools[pos];
        }
        self.tools.push(ToolFragment {
            index,
            ..Default::default()
        });
        self.tools.sort_by_key(|t| t.index);
        self.tools
            .iter_mut()
            .find(|t| t.index == index)
            .expect("just inserted")
    }

    pub fn push_tool_fragment(
        &mut self,
        index: usize,
        id: Option<String>,
        name: &str,
        arguments_fragment: &str,
    ) {
        let (effective_id, effective_name) = {
            let frag = self.tool_mut(index);
            if frag.id.is_none() {
                frag.id = id;
            }
            if frag.name.is_empty() {
                frag.name = name.to_string();
            }
            frag.arguments_raw.push_str(arguments_fragment);
            (frag.id.clone().unwrap_or_default(), frag.name.clone())
        };
        self.pending.push(LlmEvent::ToolCallDelta {
            index,
            id: effective_id,
            name: effective_name,
            arguments_fragment: arguments_fragment.to_string(),
        });
    }

    /// Queue an [`LlmEvent::ToolCallReady`] for `index` once its arguments are
    /// complete. Returns `false` for an index that is not a callable tool (a
    /// text/thinking block, or a fragment whose name never arrived) and for a
    /// call that was already announced.
    pub fn push_tool_ready(&mut self, index: usize) -> bool {
        if self.ready_indices.contains(&index) {
            return false;
        }
        let call = match self.tools.iter().find(|t| t.index == index) {
            Some(frag) if !frag.name.is_empty() => ToolCall {
                id: frag.id.clone().unwrap_or_default(),
                name: frag.name.clone(),
                arguments: parse_arguments(&frag.arguments_raw),
            },
            _ => return false,
        };
        self.ready_indices.push(index);
        self.pending.push(LlmEvent::ToolCallReady(call));
        true
    }

    /// Queue readiness for every call not announced yet. Safe to call at
    /// `finish_reason` and at end of stream: previously emitted calls are
    /// skipped, so nothing is reported twice.
    pub fn push_all_tools_ready(&mut self) {
        let indices: Vec<usize> = self.tools.iter().map(|t| t.index).collect();
        for index in indices {
            self.push_tool_ready(index);
        }
    }

    /// True when `index` already has a fragment, i.e. the provider mentioned
    /// this call before.
    pub fn has_tool(&self, index: usize) -> bool {
        self.tools.iter().any(|t| t.index == index)
    }

    /// Arguments accumulated for `index` so far. Used by dialects whose
    /// "arguments done" frame repeats the full payload: appending it again
    /// would duplicate the JSON, so they only seed it when nothing arrived
    /// through the delta frames.
    pub fn tool_arguments(&self, index: usize) -> Option<&str> {
        self.tools
            .iter()
            .find(|t| t.index == index)
            .map(|t| t.arguments_raw.as_str())
    }

    /// OpenAI-compatible streams send call *N*'s fragments before call *N+1*
    /// begins, so a new index means the previous call's arguments are already
    /// complete. Returns the index that just ended.
    pub fn advance_tool_index(&mut self, index: usize) -> Option<usize> {
        if self.has_tool(index) {
            return None;
        }
        let ended = self.active_tool_index.filter(|prev| *prev != index);
        self.active_tool_index = Some(index);
        ended
    }

    pub fn emit(&mut self, ev: LlmEvent) {
        self.pending.push(ev);
    }

    /// Drain queued events for the consumer callback.
    pub fn take_pending_events(&mut self) -> Vec<LlmEvent> {
        std::mem::take(&mut self.pending)
    }

    pub fn set_usage(&mut self, usage: Usage) {
        // Never let a partial usage object zero out counters we already have.
        // Anthropic's `message_delta` carries only `output_tokens`; Ollama's
        // final native frame carries only `eval_count`. A zero therefore means
        // "absent", not "reset to zero", and is ignored.
        if usage.input_tokens > 0 {
            self.usage.input_tokens = usage.input_tokens;
        }
        if usage.cached_input_tokens > 0 {
            self.usage.cached_input_tokens = usage.cached_input_tokens;
        }
        if usage.output_tokens > 0 {
            self.usage.output_tokens = usage.output_tokens;
        }
        if usage.reasoning_tokens > 0 {
            self.usage.reasoning_tokens = usage.reasoning_tokens;
        }
    }

    pub fn set_finish(&mut self, reason: FinishReason) {
        self.finish_reason = Some(reason);
    }

    pub fn mark_done(&mut self) {
        self.done = true;
    }

    pub fn is_done(&self) -> bool {
        self.done
    }

    pub fn finish_reason_or_default(&self) -> FinishReason {
        self.finish_reason.clone().unwrap_or_else(|| {
            if self.tools.iter().any(|t| !t.name.is_empty()) {
                FinishReason::ToolUse
            } else {
                FinishReason::Stop
            }
        })
    }

    /// Fold into the same response a non-streaming call would have returned.
    pub fn into_response(self) -> LlmResponse {
        let finish_reason = self.finish_reason_or_default();
        let tool_calls = self
            .tools
            .iter()
            .filter(|t| !t.name.is_empty())
            .map(|t| ToolCall {
                id: t.id.clone().unwrap_or_default(),
                name: t.name.clone(),
                arguments: parse_arguments(&t.arguments_raw),
            })
            .collect();
        LlmResponse {
            text: self.text,
            reasoning: if self.reasoning.trim().is_empty() {
                None
            } else {
                Some(self.reasoning)
            },
            // Only completed entries survive: the accumulator returns `None`
            // after an overflow or a conflicting signature.
            reasoning_details: self.reasoning_details.into_details(),
            tool_calls,
            usage: self.usage,
            finish_reason,
            raw: self.raw,
        }
    }
}

// ---------------------------------------------------------------------------
// The trait
// ---------------------------------------------------------------------------

pub trait Dialect: Send + Sync {
    fn kind(&self) -> DialectId;

    fn id(&self) -> &'static str {
        self.kind().as_str()
    }

    fn build(&self, req: &LlmRequest, cfg: &ProviderConfig) -> Result<PreparedRequest, LlmError>;

    fn parse(&self, body: &Value) -> Result<LlmResponse, LlmError>;

    fn apply_stream_event(&self, state: &mut StreamState, ev: SseEvent) -> Result<(), LlmError>;

    fn supports_native_tools(&self) -> bool {
        true
    }

    fn supports_streaming(&self) -> bool {
        true
    }

    fn supports_parallel_tool_calls(&self) -> bool {
        true
    }

    /// Output cap to use when neither the caller nor the catalog named one.
    fn default_max_output(&self, model: &str) -> u32 {
        default_model_max_output(model)
    }

    fn auth_style(&self) -> AuthStyle {
        AuthStyle::Bearer
    }

    /// Merged last so callers can override anything a dialect inferred.
    fn extras(&self, _req: &LlmRequest, _cfg: &ProviderConfig) -> Value {
        Value::Null
    }
}

pub fn dialect_for(id: DialectId) -> Box<dyn Dialect> {
    match id {
        DialectId::OpenAi => Box::new(OpenAiDialect::new()),
        DialectId::Responses => Box::new(ResponsesDialect::new()),
        DialectId::Anthropic => Box::new(AnthropicDialect::new()),
        DialectId::Gemini => Box::new(GeminiDialect::new()),
        DialectId::Local => Box::new(LocalDialect::new()),
    }
}

// ---------------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------------

/// Append a path to a base URL, keeping any query string at the end
/// (`https://h/openai?api-version=x` + `/chat/completions`).
fn join_url(base: &str, suffix: &str) -> String {
    let base = base.trim().trim_end_matches('/');
    match base.find('?') {
        Some(i) => format!("{}{}{}", &base[..i], suffix, &base[i..]),
        None => format!("{base}{suffix}"),
    }
}

fn append_query(url: &str, extra: &str) -> String {
    if url.contains('?') {
        format!("{url}&{extra}")
    } else {
        format!("{url}?{extra}")
    }
}

/// Translate a catalog auth style into headers (and, for `QueryKey`, a URL
/// mutation). A blank key is treated as no key so a UI that leaves the field
/// empty does not send `Bearer `.
fn apply_auth(auth: AuthStyle, key: Option<&str>, url: String) -> (String, Vec<(String, String)>) {
    let Some(key) = key.map(str::trim).filter(|k| !k.is_empty()) else {
        return (url, Vec::new());
    };
    match auth {
        AuthStyle::None => (url, Vec::new()),
        AuthStyle::Bearer => (
            url,
            vec![("authorization".to_string(), format!("Bearer {key}"))],
        ),
        AuthStyle::XApiKey => (url, vec![("x-api-key".to_string(), key.to_string())]),
        AuthStyle::Custom(header) => (url, vec![(header.to_string(), key.to_string())]),
        AuthStyle::QueryKey => (append_query(&url, &format!("key={key}")), Vec::new()),
    }
}

fn auth_style_of(dialect: &dyn Dialect, cfg: &ProviderConfig) -> AuthStyle {
    cfg.auth.unwrap_or_else(|| dialect.auth_style())
}

/// Shallow-merge `extra` over the built body. Non-object extras are ignored
/// rather than replacing the body outright - a typo in a caller's `extra`
/// should not erase the whole request.
fn merge_extra(body: &mut Value, extra: &Value) {
    if let (Value::Object(dst), Value::Object(src)) = (body, extra) {
        for (k, v) in src {
            dst.insert(k.clone(), v.clone());
        }
    }
}

fn str_field<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(|x| x.as_str())
}

fn u32_field(v: &Value, key: &str) -> Option<u32> {
    v.get(key)
        .and_then(|x| x.as_u64())
        .map(|n| n.min(u32::MAX as u64) as u32)
}

/// Thinking budget -> a coarse effort level, for vendors that only accept a
/// named effort.
fn budget_to_effort(budget: u32) -> &'static str {
    if budget >= 16_000 {
        "high"
    } else if budget >= 4_000 {
        "medium"
    } else {
        "low"
    }
}

/// Merge consecutive same-role messages by concatenating their block arrays.
/// Anthropic and Gemini both reject non-alternating roles, and a turn with two
/// parallel tool calls produces exactly that.
fn merge_block_messages(mut messages: Vec<(Role, Vec<Value>)>) -> Vec<(Role, Vec<Value>)> {
    let mut out: Vec<(Role, Vec<Value>)> = Vec::with_capacity(messages.len());
    for (role, blocks) in messages.drain(..) {
        if blocks.is_empty() {
            continue;
        }
        if let Some(last) = out.last_mut() {
            if last.0 == role {
                last.1.extend(blocks);
                continue;
            }
        }
        out.push((role, blocks));
    }
    out
}

/// Best-effort request cost estimate, used by tests and by callers that want
/// to charge a turn before it happens.
pub fn estimate_cost_usd(model: &str, usage: &Usage) -> Option<f64> {
    let pricing: &Pricing = catalog::price_for(model)?;
    Some(pricing.cost_usd(
        usage.input_tokens,
        usage.output_tokens,
        usage.cached_input_tokens,
    ))
}

// ---------------------------------------------------------------------------
// OpenAI-compatible
// ---------------------------------------------------------------------------

/// Chat Completions dialect: OpenAI plus the ~14 vendors that clone it.
#[derive(Debug, Default, Clone, Copy)]
pub struct OpenAiDialect;

impl OpenAiDialect {
    pub fn new() -> Self {
        OpenAiDialect
    }
}

/// Vendor quirks keyed off the model id.
///
/// This is the one place a dialect needs to know model names, because the
/// deviation is in the *request*: OpenAI's reasoning models reject
/// `temperature` and renamed `max_tokens` to `max_completion_tokens`, and
/// several vendors ship a `thinking: "on" | "off"` toggle instead of a budget.
fn openai_rejects_temperature(model: &str) -> bool {
    let m = model.to_ascii_lowercase();
    m.starts_with("o1")
        || m.starts_with("o3")
        || m.starts_with("o4")
        || m.starts_with("gpt-5")
        || m.starts_with("gpt-oss")
        || m.contains("deepseek-reasoner")
        || m.starts_with("codex")
}

fn openai_needs_completion_tokens(model: &str) -> bool {
    let m = model.to_ascii_lowercase();
    m.starts_with("o1")
        || m.starts_with("o3")
        || m.starts_with("o4")
        || m.starts_with("gpt-5")
        || m.starts_with("codex")
        || m.starts_with("gpt-4.1")
}

/// Vendors that expose a boolean thinking toggle rather than a token budget.
fn openai_toggle_thinking(model: &str) -> bool {
    let m = model.to_ascii_lowercase();
    m.starts_with("kimi") || m.starts_with("glm") || m.starts_with("mimo") || m.starts_with("grok")
}

fn openai_chat_url(base: &str) -> String {
    let b = base.trim().trim_end_matches('/');
    if b.is_empty() {
        return String::new();
    }
    if b.contains("/chat/completions") {
        b.to_string()
    } else {
        join_url(b, "/chat/completions")
    }
}

fn openai_tool_specs(tools: &[ToolSpec]) -> Value {
    if tools.is_empty() {
        return Value::Null;
    }
    Value::Array(
        tools
            .iter()
            .map(|t| {
                json!({
                    "type": "function",
                    "function": {
                        "name": t.name,
                        "description": t.description,
                        "parameters": t.parameters,
                    }
                })
            })
            .collect(),
    )
}

/// OpenAI content: a plain string when the turn is text-only (best
/// compatibility), an array only when there are images.
fn openai_user_content(content: &MessageContent) -> Value {
    match content {
        MessageContent::Text(t) => Value::String(t.clone()),
        MessageContent::Parts(parts) => {
            let has_image = parts.iter().any(|p| matches!(p, ContentPart::Image { .. }));
            if !has_image {
                return Value::String(content.text());
            }
            let mut items: Vec<Value> = Vec::new();
            for p in parts {
                match p {
                    ContentPart::Text(t) if !t.is_empty() => {
                        items.push(json!({ "type": "text", "text": t }))
                    }
                    ContentPart::Image {
                        media_type,
                        data,
                        source,
                    } => {
                        let url = if *source == ImageSource::Url {
                            data.clone()
                        } else {
                            format!("data:{media_type};base64,{data}")
                        };
                        items.push(json!({ "type": "image_url", "image_url": { "url": url } }));
                    }
                    _ => {}
                }
            }
            Value::Array(items)
        }
    }
}

fn openai_tool_call_value(tc: &ToolCall) -> Value {
    json!({
        "id": tc.id,
        "type": "function",
        "function": {
            "name": tc.name,
            // OpenAI transports arguments as a JSON *string*, not an object.
            "arguments": tc.arguments.to_string(),
        }
    })
}

fn openai_message<R: Fn(&LlmMessage) -> Option<Value>>(
    m: &LlmMessage,
    replay: &R,
) -> Option<Value> {
    match m.role {
        Role::System => {
            let text = m.content.text();
            if text.is_empty() {
                None
            } else {
                Some(json!({ "role": "system", "content": text }))
            }
        }
        Role::User => {
            let content = openai_user_content(&m.content);
            if m.content.is_empty() {
                None
            } else {
                Some(json!({ "role": "user", "content": content }))
            }
        }
        Role::Tool => {
            // Anthropic-style tool results arrive with role Tool; OpenAI wants
            // a `tool` message keyed by the original call id. Without an id the
            // message cannot be a tool answer, so its text is kept as a plain
            // user turn instead of being dropped or sent as an orphan.
            let text = m.content.text();
            match m
                .tool_call_id
                .as_ref()
                .map(|id| id.trim())
                .filter(|id| !id.is_empty())
            {
                Some(id) => Some(json!({
                    "role": "tool",
                    "tool_call_id": id,
                    "content": text,
                })),
                None if !text.is_empty() => Some(json!({ "role": "user", "content": text })),
                None => None,
            }
        }
        Role::Assistant => {
            // An empty id is not a valid wire id; a call without one is
            // dropped here and its result is downgraded by the Tool arm.
            let mut calls: Vec<Value> = m
                .tool_calls
                .iter()
                .filter(|tc| !tc.id.trim().is_empty())
                .map(openai_tool_call_value)
                .collect();
            if let MessageContent::Parts(parts) = &m.content {
                for p in parts {
                    if let ContentPart::ToolUse { id, name, input } = p {
                        if id.trim().is_empty() {
                            continue;
                        }
                        calls.push(openai_tool_call_value(&ToolCall::new(
                            id.clone(),
                            name.clone(),
                            input.clone(),
                        )));
                    }
                }
            }
            let text = m.content.text();
            if text.is_empty() && calls.is_empty() {
                return None;
            }
            // DeepSeek (and others) require the reasoning trace to be echoed
            // back whenever tool calls are in play.
            let mut msg = json!({
                "role": "assistant",
                "content": if text.is_empty() && !calls.is_empty() { Value::Null } else { Value::String(text) },
            });
            if !calls.is_empty() {
                msg["tool_calls"] = Value::Array(calls);
            }
            // Opaque reasoning details win over the text trace: replaying
            // both would sign the same turn twice. The details are exact
            // provider JSON and are never derived from `Thinking` text.
            if let Some(details) = replay(m) {
                msg["reasoning_details"] = details;
            } else if let MessageContent::Parts(parts) = &m.content {
                for p in parts {
                    if let ContentPart::Thinking(t) = p {
                        if !t.is_empty() {
                            msg["reasoning_content"] = Value::String(t.clone());
                            break;
                        }
                    }
                }
            }
            Some(msg)
        }
    }
}

pub fn openai_messages(req: &LlmRequest) -> Vec<Value> {
    openai_messages_with(req, |_| None)
}

/// As [`openai_messages`], with a per-message lookup for opaque reasoning
/// details. The callback returns the exact provider JSON to replay; when it
/// does, `reasoning_content` is not also written for that message.
pub fn openai_messages_with<R: Fn(&LlmMessage) -> Option<Value>>(
    req: &LlmRequest,
    replay: R,
) -> Vec<Value> {
    let mut out = Vec::with_capacity(req.messages.len() + 1);
    if !req.system.trim().is_empty() {
        out.push(json!({ "role": "system", "content": req.system.trim() }));
    }
    for m in &req.messages {
        if let Some(v) = openai_message(m, &replay) {
            out.push(v);
        }
    }
    out
}

fn openai_reasoning_params(model: &str, thinking: Option<&ThinkingMode>) -> Map<String, Value> {
    let mut map = Map::new();
    let m = model.to_ascii_lowercase();
    match m.as_str() {
        _ if m.starts_with("deepseek") => {
            let enabled = !matches!(thinking, Some(ThinkingMode::Off));
            map.insert(
                "thinking".to_string(),
                json!({ "type": if enabled { "enabled" } else { "disabled" } }),
            );
            if let Some(ThinkingMode::On { budget_tokens }) = thinking {
                map.insert(
                    "reasoning_effort".to_string(),
                    Value::String(budget_to_effort(*budget_tokens).to_string()),
                );
            }
        }
        _ if openai_toggle_thinking(model) => {
            map.insert(
                "thinking".to_string(),
                Value::String(
                    match thinking {
                        Some(ThinkingMode::Off) => "off",
                        Some(ThinkingMode::On { .. }) => "on",
                        _ => "auto",
                    }
                    .to_string(),
                ),
            );
        }
        _ => {
            // OpenAI reasoning models: named effort, no temperature.
            if let Some(thinking) = thinking {
                match thinking {
                    ThinkingMode::Off => {
                        map.insert("reasoning_effort".to_string(), json!("none"));
                    }
                    ThinkingMode::On { budget_tokens } => {
                        map.insert(
                            "reasoning_effort".to_string(),
                            json!(budget_to_effort(*budget_tokens)),
                        );
                    }
                    ThinkingMode::Auto => {}
                }
            }
        }
    }
    map
}

impl Dialect for OpenAiDialect {
    fn kind(&self) -> DialectId {
        DialectId::OpenAi
    }

    fn build(&self, req: &LlmRequest, cfg: &ProviderConfig) -> Result<PreparedRequest, LlmError> {
        let normalized = super::history::normalized_request(req);
        let req = &*normalized;
        let base = cfg
            .base_url
            .clone()
            .unwrap_or_else(|| default_base_url(&cfg.id));
        if base.trim().is_empty() {
            return Err(LlmError::BadRequest(format!(
                "provider '{}' needs a base URL",
                cfg.id
            )));
        }
        let url = openai_chat_url(&base);
        let mut headers = vec![("content-type".to_string(), "application/json".to_string())];

        let mut body = Map::new();
        body.insert("model".to_string(), Value::String(req.model.clone()));
        body.insert(
            "messages".to_string(),
            Value::Array(openai_messages_with(req, |message| {
                // Opaque reasoning details are replayed only for a route that
                // declares that field, and only from this run's in-memory
                // cache - never from history, text or another model's turn.
                crate::llm::replay::reasoning_details_for(
                    &cfg.id,
                    &base,
                    &req.model,
                    cfg.api_key.as_deref(),
                    message.tool_calls.first().map(|call| call.id.as_str()),
                )
            })),
        );
        body.insert("stream".to_string(), Value::Bool(req.stream));
        if req.stream {
            // Without this, streamed OpenAI responses carry no usage at all and
            // cost accounting silently reports zero for every turn.
            body.insert(
                "stream_options".to_string(),
                json!({ "include_usage": true }),
            );
        }

        // A request that names no output cap leaves the limit to the provider
        // (usually the model's own maximum). Sub-agent workers run with
        // `max_tokens: None` and must not be truncated by a small fallback.
        if let Some(max) = req.max_output_tokens {
            let max_key = if openai_needs_completion_tokens(&req.model) {
                "max_completion_tokens"
            } else {
                "max_tokens"
            };
            body.insert(max_key.to_string(), json!(max));
        }

        if let Some(t) = req.temperature {
            if !openai_rejects_temperature(&req.model) {
                body.insert("temperature".to_string(), json!(t));
            }
        }
        if !req.stop.is_empty() {
            body.insert("stop".to_string(), json!(req.stop));
        }
        if let Some(tools) = non_null(openai_tool_specs(&req.tools)) {
            body.insert("tools".to_string(), tools);
            if req.stream {
                body.insert("parallel_tool_calls".to_string(), Value::Bool(true));
            }
        }
        for (k, v) in openai_reasoning_params(&req.model, req.thinking.as_ref()) {
            body.insert(k, v);
        }

        let mut body_value = Value::Object(body);
        merge_extra(&mut body_value, &req.extra);
        merge_extra(&mut body_value, &cfg.extra);
        merge_extra(&mut body_value, &self.extras(req, cfg));

        let key = cfg.api_key.clone();
        let (url, auth) = apply_auth(auth_style_of(self, cfg), key.as_deref(), redact_url(&url));
        headers.extend(auth);
        headers.extend(cfg.headers.clone());

        Ok(PreparedRequest {
            url,
            method: Method::Post,
            headers,
            body: body_value,
        })
    }

    fn parse(&self, body: &Value) -> Result<LlmResponse, LlmError> {
        let choices = body
            .get("choices")
            .and_then(|c| c.as_array())
            .ok_or_else(|| {
                LlmError::BadResponse(format!(
                    "no `choices` in OpenAI response: {}",
                    super::error::truncate(&body.to_string(), 300)
                ))
            })?;
        let choice = choices.first().cloned().unwrap_or_default();
        let message = choice.get("message").cloned().unwrap_or_default();

        let mut tool_calls = Vec::new();
        if let Some(arr) = message.get("tool_calls").and_then(|v| v.as_array()) {
            for (i, tc) in arr.iter().enumerate() {
                let f = tc.get("function").cloned().unwrap_or_default();
                let name = str_field(&f, "name").unwrap_or_default().to_string();
                if name.is_empty() {
                    continue;
                }
                let raw = f.get("arguments").cloned().unwrap_or(Value::Null);
                let arguments = match raw {
                    Value::String(s) => parse_arguments(&s),
                    other => other,
                };
                tool_calls.push(ToolCall::new(
                    str_field(tc, "id")
                        .map(str::to_string)
                        .unwrap_or_else(|| format!("call_{i}")),
                    name,
                    arguments,
                ));
            }
        }

        let text = str_field(&message, "content")
            .unwrap_or_default()
            .to_string();
        let reasoning = str_field(&message, "reasoning_content")
            .or_else(|| str_field(&message, "reasoning"))
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string);

        let mut finish_reason =
            FinishReason::from_openai(str_field(&choice, "finish_reason").unwrap_or(""));
        if tool_calls.is_empty() && finish_reason == FinishReason::Stop && text.is_empty() {
            // Some gateways report `finish_reason: null` for a tool turn.
            finish_reason = FinishReason::Stop;
        }

        Ok(LlmResponse {
            text,
            reasoning,
            // Exact provider JSON: the objects are opaque and replayed
            // verbatim, never rebuilt from a scalar.
            reasoning_details: message
                .get("reasoning_details")
                .filter(|value| !value.is_null())
                .cloned(),
            tool_calls,
            usage: openai_usage(body),
            finish_reason,
            raw: body.clone(),
        })
    }

    fn apply_stream_event(&self, state: &mut StreamState, ev: SseEvent) -> Result<(), LlmError> {
        state.frames += 1;
        // `[DONE]` can arrive with no `finish_reason` frame. Either way no
        // further fragments are coming, so announce anything still pending.
        if ev.is_done() {
            state.push_all_tools_ready();
        }
        if apply_common_stream_event(state, &ev) {
            return Ok(());
        }
        let SseEvent::Event { data, .. } = &ev else {
            return Ok(());
        };
        let Ok(json) = serde_json::from_str::<Value>(data) else {
            return Ok(());
        };

        // Ollama's native shape, tolerated here too so a mis-detected local
        // provider still streams instead of producing an empty turn.
        if let Some(msg) = json.get("message") {
            state.recognized = true;
            if let Some(t) = msg.get("content").and_then(|v| v.as_str()) {
                state.push_text(t);
            }
            if let Some(t) = msg.get("thinking").and_then(|v| v.as_str()) {
                state.push_reasoning(t);
            }
            if json.get("done").and_then(|d| d.as_bool()).unwrap_or(false) {
                state.mark_done();
            }
            return Ok(());
        }

        let Some(choices) = json.get("choices").and_then(|c| c.as_array()) else {
            // OpenAI sends a final usage-only chunk with `choices: []`.
            if json.get("usage").is_some() {
                state.recognized = true;
                state.set_usage(openai_usage(&json));
            }
            return Ok(());
        };
        state.recognized = true;

        if let Some(model) = str_field(&json, "model") {
            state.model = Some(model.to_string());
        }
        let choice = choices.first().cloned().unwrap_or_default();
        let delta = choice.get("delta").cloned().unwrap_or_default();

        // Opaque reasoning details stream as fragments; merge them exactly.
        // A conflicting signature or an overflow discards the whole capture,
        // which is why the accumulator, not a string, owns them.
        state.reasoning_details.push_delta(&delta);

        if let Some(rc) =
            str_field(&delta, "reasoning_content").or_else(|| str_field(&delta, "reasoning"))
        {
            state.push_reasoning(rc);
        }
        if let Some(t) = str_field(&delta, "content") {
            state.push_text(t);
        }
        if let Some(arr) = delta.get("tool_calls").and_then(|v| v.as_array()) {
            for tc in arr {
                let index = tc.get("index").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                // Arguments for a call are complete before the next index
                // starts, so a genuinely new index is the earliest point we
                // can hand the previous call to the harness.
                if let Some(ended) = state.advance_tool_index(index) {
                    state.push_tool_ready(ended);
                }
                let id = str_field(tc, "id").map(str::to_string);
                let f = tc.get("function").cloned().unwrap_or_default();
                let name = str_field(&f, "name").unwrap_or_default();
                let frag = str_field(&f, "arguments").unwrap_or_default();
                state.push_tool_fragment(index, id, name, frag);
            }
        }
        if let Some(reason) = str_field(&choice, "finish_reason") {
            if !reason.is_empty() {
                state.set_finish(FinishReason::from_openai(reason));
                // Nothing more can arrive for a call that has not been
                // announced: report every remaining one exactly once.
                state.push_all_tools_ready();
            }
        }
        if json.get("usage").is_some() {
            state.set_usage(openai_usage(&json));
        }
        Ok(())
    }

    fn extras(&self, _req: &LlmRequest, _cfg: &ProviderConfig) -> Value {
        Value::Null
    }
}

fn non_null(v: Value) -> Option<Value> {
    match v {
        Value::Null => None,
        other => Some(other),
    }
}

pub fn openai_usage(json: &Value) -> Usage {
    let u = json.get("usage").cloned().unwrap_or_default();
    Usage {
        input_tokens: u32_field(&u, "prompt_tokens")
            .or_else(|| u32_field(&u, "input_tokens"))
            .unwrap_or(0),
        output_tokens: u32_field(&u, "completion_tokens")
            .or_else(|| u32_field(&u, "output_tokens"))
            .unwrap_or(0),
        cached_input_tokens: u
            .get("prompt_tokens_details")
            .and_then(|d| u32_field(d, "cached_tokens"))
            .or_else(|| u32_field(&u, "cached_tokens"))
            .or_else(|| u32_field(&u, "prompt_cache_hit_tokens"))
            .unwrap_or(0),
        reasoning_tokens: u
            .get("completion_tokens_details")
            .and_then(|d| u32_field(d, "reasoning_tokens"))
            .or_else(|| u32_field(&u, "reasoning_tokens"))
            .unwrap_or(0),
    }
}

/// `[DONE]` and `:` comments are handled identically for every dialect.
fn apply_common_stream_event(state: &mut StreamState, ev: &SseEvent) -> bool {
    match ev {
        SseEvent::Done => {
            state.mark_done();
            true
        }
        SseEvent::Comment(_) => true,
        SseEvent::Event { .. } => false,
    }
}

// ---------------------------------------------------------------------------
// OpenAI Responses
// ---------------------------------------------------------------------------

/// OpenAI's Responses API (`POST /responses`).
///
/// Same vendor as [`OpenAiDialect`] but a different contract: the system prompt
/// is `instructions`, conversation turns are a flat `input` item list,
/// function tools are declared flat, and the stream is a typed event sequence
/// (`response.output_text.delta`, `response.function_call_arguments.delta`,
/// `response.completed`, ...). OpenCode serves several models - SubQ Savant
/// 1.4 Free among them - only over this API, so the harness needs it as a
/// first-class dialect rather than a translation of Chat Completions.
#[derive(Debug, Default, Clone, Copy)]
pub struct ResponsesDialect;

impl ResponsesDialect {
    pub fn new() -> Self {
        ResponsesDialect
    }
}

/// Responses shares the OpenAI base; only the final path segment changes.
fn responses_url(base: &str) -> String {
    let base = base.trim();
    let (path, query) = match base.split_once('?') {
        Some((path, query)) => (path.trim_end_matches('/'), Some(query)),
        None => (base.trim_end_matches('/'), None),
    };
    if path.is_empty() {
        return String::new();
    }
    let path = if path.ends_with("/responses") {
        path.to_string()
    } else if let Some(head) = path.strip_suffix("/chat/completions") {
        format!("{head}/responses")
    } else {
        format!("{path}/responses")
    };
    match query {
        Some(query) => format!("{path}?{query}"),
        None => path,
    }
}

fn responses_text_part(text: &str) -> Value {
    json!({ "type": "input_text", "text": text })
}

fn responses_image_part(media_type: &str, data: &str, source: ImageSource) -> Value {
    let url = match source {
        ImageSource::Url => data.to_string(),
        ImageSource::Base64 => format!("data:{media_type};base64,{data}"),
    };
    json!({ "type": "input_image", "image_url": url })
}

fn responses_function_call(id: &str, name: &str, arguments: &Value) -> Value {
    json!({
        "type": "function_call",
        "call_id": id,
        "name": name,
        "arguments": arguments.to_string(),
    })
}

/// Responses `input` items: messages plus standalone `function_call` /
/// `function_call_output` records. Tool results are top-level items here, not
/// a message role, so one harness message can expand into several entries.
pub fn responses_input(req: &LlmRequest) -> Vec<Value> {
    let mut out = Vec::new();
    for m in &req.messages {
        match m.role {
            Role::System => {
                let text = m.content.text();
                if !text.is_empty() {
                    out.push(json!({ "role": "system", "content": text }));
                }
            }
            Role::User => {
                let mut parts: Vec<Value> = Vec::new();
                let mut items: Vec<Value> = Vec::new();
                match &m.content {
                    MessageContent::Text(t) => {
                        if !t.is_empty() {
                            parts.push(responses_text_part(t));
                        }
                    }
                    MessageContent::Parts(list) => {
                        for p in list {
                            match p {
                                ContentPart::Text(t) => {
                                    if !t.is_empty() {
                                        parts.push(responses_text_part(t));
                                    }
                                }
                                ContentPart::Image {
                                    media_type,
                                    data,
                                    source,
                                } => parts.push(responses_image_part(media_type, data, *source)),
                                ContentPart::ToolResult {
                                    tool_call_id,
                                    content,
                                    ..
                                } => items.push(json!({
                                    "type": "function_call_output",
                                    "call_id": tool_call_id,
                                    "output": content,
                                })),
                                ContentPart::ToolUse { id, name, input } => {
                                    items.push(responses_function_call(id, name, input));
                                }
                                ContentPart::Thinking(_) => {}
                            }
                        }
                    }
                }
                if !parts.is_empty() {
                    out.push(json!({ "role": "user", "content": parts }));
                }
                out.extend(items);
            }
            Role::Assistant => {
                let text = m.content.text();
                if !text.is_empty() {
                    out.push(json!({
                        "role": "assistant",
                        "content": [{ "type": "output_text", "text": text }],
                    }));
                }
                for tc in &m.tool_calls {
                    if tc.id.trim().is_empty() {
                        continue;
                    }
                    out.push(responses_function_call(&tc.id, &tc.name, &tc.arguments));
                }
                if let MessageContent::Parts(list) = &m.content {
                    for p in list {
                        if let ContentPart::ToolUse { id, name, input } = p {
                            if id.trim().is_empty() {
                                continue;
                            }
                            out.push(responses_function_call(id, name, input));
                        }
                    }
                }
                // Thinking is deliberately not replayed: Responses reasoning
                // items carry provider ids and encrypted content that cannot
                // be reconstructed from plain text.
            }
            Role::Tool => {
                let output = m.content.text();
                match m
                    .tool_call_id
                    .as_ref()
                    .map(|id| id.trim())
                    .filter(|id| !id.is_empty())
                {
                    Some(id) => out.push(json!({
                        "type": "function_call_output",
                        "call_id": id,
                        "output": output,
                    })),
                    // Nowhere for an id-less tool answer to go: keep its text
                    // rather than dropping it.
                    None if !output.is_empty() => out.push(json!({
                        "role": "user",
                        "content": [responses_text_part(&output)],
                    })),
                    None => {}
                }
            }
        }
    }
    out
}

fn responses_tools(tools: &[ToolSpec]) -> Value {
    Value::Array(
        tools
            .iter()
            .map(|t| {
                json!({
                    "type": "function",
                    "name": t.name,
                    "description": t.description,
                    "parameters": t.parameters,
                })
            })
            .collect(),
    )
}

fn responses_reasoning(thinking: Option<&ThinkingMode>, extra: &Value) -> Option<Value> {
    let mut reasoning = Map::new();
    // The harness builds provider-native thinking params (reasoning_effort)
    // before the dialect sees the turn; Responses nests the same value under
    // `reasoning.effort` instead of taking it at the top level.
    if let Some(effort) = extra
        .get("reasoning_effort")
        .and_then(Value::as_str)
        .filter(|e| !e.is_empty())
    {
        reasoning.insert("effort".to_string(), json!(effort));
    }
    match thinking {
        Some(ThinkingMode::On { budget_tokens }) => {
            reasoning.insert(
                "effort".to_string(),
                json!(budget_to_effort(*budget_tokens)),
            );
        }
        Some(ThinkingMode::Off) => {
            reasoning.insert("effort".to_string(), json!("none"));
        }
        _ => {}
    }
    if reasoning.is_empty() {
        return None;
    }
    // No `summary` request by default: not every reasoning model accepts it.
    // The stream parser still folds summary deltas when a provider sends them.
    Some(Value::Object(reasoning))
}

pub fn responses_usage(json: &Value) -> Usage {
    let u = json.get("usage").cloned().unwrap_or_default();
    Usage {
        input_tokens: u32_field(&u, "input_tokens")
            .or_else(|| u32_field(&u, "prompt_tokens"))
            .unwrap_or(0),
        output_tokens: u32_field(&u, "output_tokens")
            .or_else(|| u32_field(&u, "completion_tokens"))
            .unwrap_or(0),
        cached_input_tokens: u
            .get("input_tokens_details")
            .and_then(|d| u32_field(d, "cached_tokens"))
            .or_else(|| {
                u.get("prompt_tokens_details")
                    .and_then(|d| u32_field(d, "cached_tokens"))
            })
            .or_else(|| u32_field(&u, "cached_tokens"))
            .unwrap_or(0),
        reasoning_tokens: u
            .get("output_tokens_details")
            .and_then(|d| u32_field(d, "reasoning_tokens"))
            .or_else(|| {
                u.get("completion_tokens_details")
                    .and_then(|d| u32_field(d, "reasoning_tokens"))
            })
            .or_else(|| u32_field(&u, "reasoning_tokens"))
            .unwrap_or(0),
    }
}

fn responses_error_text(err: &Value) -> String {
    let raw = str_field(err, "message")
        .filter(|m| !m.trim().is_empty())
        .or_else(|| str_field(err, "code"))
        .map(str::to_string)
        .unwrap_or_else(|| err.to_string());
    super::error::truncate(&super::error::redact_secrets(&raw), 300)
}

fn responses_api_error(err: &Value) -> LlmError {
    let code = str_field(err, "code").unwrap_or_default();
    let detail = responses_error_text(err);
    match code {
        "rate_limit_exceeded" | "rate_limit_error" | "insufficient_quota" => {
            LlmError::RateLimited {
                retry_after: None,
                detail,
            }
        }
        "invalid_api_key" | "authentication_error" | "permission_denied" => LlmError::Auth(detail),
        "model_not_found" => LlmError::ModelNotFound(detail),
        "content_filter" | "content_policy_violation" => LlmError::ContentFiltered(detail),
        _ if code.contains("rate_limit") => LlmError::RateLimited {
            retry_after: None,
            detail,
        },
        _ => LlmError::BadResponse(detail),
    }
}

fn responses_output_index(json: &Value) -> usize {
    json.get("output_index")
        .and_then(Value::as_u64)
        .unwrap_or(0) as usize
}

fn responses_finish(status: &str, incomplete: &str, has_tool_calls: bool) -> FinishReason {
    match status {
        "incomplete" => match incomplete {
            "max_output_tokens" => FinishReason::Length,
            "content_filter" => FinishReason::ContentFilter,
            "" => FinishReason::Stop,
            other => FinishReason::Other(other.to_string()),
        },
        "failed" => FinishReason::Error,
        _ if has_tool_calls => FinishReason::ToolUse,
        _ => FinishReason::Stop,
    }
}

impl Dialect for ResponsesDialect {
    fn kind(&self) -> DialectId {
        DialectId::Responses
    }

    fn build(&self, req: &LlmRequest, cfg: &ProviderConfig) -> Result<PreparedRequest, LlmError> {
        let normalized = super::history::normalized_request(req);
        let req = &*normalized;
        let base = cfg
            .base_url
            .clone()
            .unwrap_or_else(|| default_base_url(&cfg.id));
        let url = responses_url(&base);
        if url.is_empty() {
            return Err(LlmError::BadRequest(format!(
                "provider '{}' needs a base URL",
                cfg.id
            )));
        }
        let mut headers = vec![("content-type".to_string(), "application/json".to_string())];

        let mut extra = req.extra.clone();
        let reasoning = responses_reasoning(req.thinking.as_ref(), &extra);
        // Moved under `reasoning`, never sent twice at the top level.
        if let Value::Object(map) = &mut extra {
            map.remove("reasoning_effort");
        }

        let mut body = Map::new();
        body.insert("model".to_string(), Value::String(req.model.clone()));
        body.insert("stream".to_string(), Value::Bool(req.stream));
        // Agent turns are ephemeral: do not leave them in the provider's
        // server-side response store.
        body.insert("store".to_string(), Value::Bool(false));
        if !req.system.trim().is_empty() {
            body.insert(
                "instructions".to_string(),
                Value::String(req.system.trim().to_string()),
            );
        }
        body.insert("input".to_string(), Value::Array(responses_input(req)));

        if let Some(max) = req.max_output_tokens {
            body.insert("max_output_tokens".to_string(), json!(max));
        }

        if let Some(t) = req.temperature {
            if !openai_rejects_temperature(&req.model) {
                body.insert("temperature".to_string(), json!(t));
            }
        }
        if !req.tools.is_empty() {
            body.insert("tools".to_string(), responses_tools(&req.tools));
            body.insert("tool_choice".to_string(), json!("auto"));
            if req.stream {
                body.insert("parallel_tool_calls".to_string(), Value::Bool(true));
            }
        }
        if let Some(reasoning) = reasoning {
            body.insert("reasoning".to_string(), reasoning);
        }
        // The Responses API has no `stop` parameter; a caller's stop list is
        // dropped rather than sent as an unknown field.

        let mut body_value = Value::Object(body);
        merge_extra(&mut body_value, &extra);
        merge_extra(&mut body_value, &cfg.extra);
        merge_extra(&mut body_value, &self.extras(req, cfg));

        let key = cfg.api_key.clone();
        let (url, auth) = apply_auth(auth_style_of(self, cfg), key.as_deref(), redact_url(&url));
        headers.extend(auth);
        headers.extend(cfg.headers.clone());

        Ok(PreparedRequest {
            url,
            method: Method::Post,
            headers,
            body: body_value,
        })
    }

    fn parse(&self, body: &Value) -> Result<LlmResponse, LlmError> {
        if let Some(err) = body.get("error").filter(|e| !e.is_null()) {
            return Err(responses_api_error(err));
        }
        let status = str_field(body, "status").unwrap_or_default();
        if status == "failed" {
            return Err(responses_api_error(
                body.get("error").unwrap_or(&Value::Null),
            ));
        }

        let mut text = String::new();
        let mut reasoning = String::new();
        let mut tool_calls = Vec::new();
        if let Some(items) = body.get("output").and_then(Value::as_array) {
            for (i, item) in items.iter().enumerate() {
                match str_field(item, "type").unwrap_or_default() {
                    "message" => {
                        if let Some(parts) = item.get("content").and_then(Value::as_array) {
                            for part in parts {
                                match str_field(part, "type").unwrap_or_default() {
                                    "output_text" | "text" => {
                                        if let Some(t) = str_field(part, "text") {
                                            text.push_str(t);
                                        }
                                    }
                                    "refusal" => {
                                        if let Some(t) = str_field(part, "refusal") {
                                            text.push_str(t);
                                        }
                                    }
                                    _ => {}
                                }
                            }
                        }
                    }
                    "function_call" => {
                        let name = str_field(item, "name").unwrap_or_default().to_string();
                        if name.is_empty() {
                            continue;
                        }
                        tool_calls.push(ToolCall::new(
                            str_field(item, "call_id")
                                .or_else(|| str_field(item, "id"))
                                .map(str::to_string)
                                .unwrap_or_else(|| format!("call_{i}")),
                            name,
                            parse_arguments(str_field(item, "arguments").unwrap_or_default()),
                        ));
                    }
                    "reasoning" => {
                        if let Some(summary) = item.get("summary").and_then(Value::as_array) {
                            for part in summary {
                                if let Some(t) = str_field(part, "text") {
                                    reasoning.push_str(t);
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        let incomplete = body
            .get("incomplete_details")
            .and_then(|d| str_field(d, "reason"))
            .unwrap_or_default();
        let finish_reason = responses_finish(status, incomplete, !tool_calls.is_empty());
        Ok(LlmResponse {
            text,
            reasoning: if reasoning.trim().is_empty() {
                None
            } else {
                Some(reasoning)
            },
            // Only the Chat Completions dialect speaks this field.
            reasoning_details: None,
            tool_calls,
            usage: responses_usage(body),
            finish_reason,
            raw: body.clone(),
        })
    }

    fn apply_stream_event(&self, state: &mut StreamState, ev: SseEvent) -> Result<(), LlmError> {
        state.frames += 1;
        if ev.is_done() {
            // `[DONE]` may be the only end marker; announce anything pending.
            state.push_all_tools_ready();
        }
        if apply_common_stream_event(state, &ev) {
            return Ok(());
        }
        let SseEvent::Event { data, .. } = &ev else {
            return Ok(());
        };
        let Ok(json) = serde_json::from_str::<Value>(data) else {
            return Ok(());
        };
        let ty = str_field(&json, "type").unwrap_or_default();
        if ty.is_empty() {
            return Ok(());
        }
        state.recognized = true;
        state.raw = json.clone();

        match ty {
            "response.created" | "response.in_progress" => {
                if let Some(model) = json.get("response").and_then(|r| str_field(r, "model")) {
                    state.model = Some(model.to_string());
                }
            }
            "response.output_text.delta" => {
                if let Some(delta) = str_field(&json, "delta") {
                    state.push_text(delta);
                }
            }
            "response.reasoning_summary_text.delta" | "response.reasoning_text.delta" => {
                if let Some(delta) = str_field(&json, "delta") {
                    state.push_reasoning(delta);
                }
            }
            "response.output_item.added" => {
                let index = responses_output_index(&json);
                let item = json.get("item").cloned().unwrap_or_default();
                if str_field(&item, "type") == Some("function_call") {
                    let id = str_field(&item, "call_id").or_else(|| str_field(&item, "id"));
                    let name = str_field(&item, "name").unwrap_or_default();
                    state.push_tool_fragment(index, id.map(str::to_string), name, "");
                }
            }
            "response.function_call_arguments.delta" => {
                if let Some(delta) = str_field(&json, "delta") {
                    state.push_tool_fragment(responses_output_index(&json), None, "", delta);
                }
            }
            "response.function_call_arguments.done" => {
                let index = responses_output_index(&json);
                if let Some(full) = str_field(&json, "arguments") {
                    if state
                        .tool_arguments(index)
                        .map(str::is_empty)
                        .unwrap_or(true)
                    {
                        state.push_tool_fragment(index, None, "", full);
                    }
                }
                state.push_tool_ready(index);
            }
            "response.output_item.done" => {
                let index = responses_output_index(&json);
                let item = json.get("item").cloned().unwrap_or_default();
                if str_field(&item, "type") == Some("function_call") {
                    // Some gateways skip the delta/done pair and only send the
                    // finished item.
                    if let Some(full) = str_field(&item, "arguments") {
                        if state
                            .tool_arguments(index)
                            .map(str::is_empty)
                            .unwrap_or(true)
                        {
                            state.push_tool_fragment(index, None, "", full);
                        }
                    }
                    state.push_tool_ready(index);
                }
            }
            "response.completed" | "response.incomplete" => {
                let response = json.get("response").cloned().unwrap_or_default();
                state.set_usage(responses_usage(&response));
                let status = str_field(&response, "status").unwrap_or_default();
                let incomplete = response
                    .get("incomplete_details")
                    .and_then(|d| str_field(d, "reason"))
                    .unwrap_or_default();
                let has_calls = response
                    .get("output")
                    .and_then(Value::as_array)
                    .map(|items| {
                        items
                            .iter()
                            .any(|item| str_field(item, "type") == Some("function_call"))
                    })
                    .unwrap_or(false)
                    || state.tools.iter().any(|tool| !tool.name.is_empty());
                state.set_finish(responses_finish(status, incomplete, has_calls));
                state.push_all_tools_ready();
                state.mark_done();
            }
            "response.failed" => {
                let response = json.get("response").cloned().unwrap_or_default();
                let err = response
                    .get("error")
                    .filter(|e| !e.is_null())
                    .cloned()
                    .or_else(|| json.get("error").cloned())
                    .unwrap_or_default();
                let msg = responses_error_text(&err);
                state.emit(LlmEvent::Error(msg.clone()));
                state.set_finish(FinishReason::Error);
                state.push_all_tools_ready();
                state.mark_done();
                return Err(LlmError::BadResponse(msg));
            }
            "error" => {
                let msg = responses_error_text(&json);
                state.emit(LlmEvent::Error(msg.clone()));
                state.set_finish(FinishReason::Error);
                state.mark_done();
                return Err(LlmError::BadResponse(msg));
            }
            _ => {}
        }
        Ok(())
    }

    fn default_max_output(&self, model: &str) -> u32 {
        default_model_max_output(model)
    }
}

/// Output allowance when the request and catalog do not name one. The Nexus
/// Auto router (`auto`) has no published per-model limit, and reasoning
/// models can spend a small default entirely inside thinking.
fn default_model_max_output(model: &str) -> u32 {
    if model.trim().eq_ignore_ascii_case("auto") {
        return 32_768;
    }
    catalog::max_output_for(model).unwrap_or(catalog::DEFAULT_MAX_OUTPUT)
}

fn default_base_url(provider_id: &str) -> String {
    catalog::resolve_provider(provider_id)
        .map(|p| p.base_url.to_string())
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------
// Anthropic
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Clone, Copy)]
pub struct AnthropicDialect;

impl AnthropicDialect {
    pub fn new() -> Self {
        AnthropicDialect
    }
}

/// `2023-06-01` is the stable Messages API version.
const ANTHROPIC_VERSION: &str = "2023-06-01";

fn anthropic_messages_url(base: &str) -> String {
    let b = base.trim().trim_end_matches('/');
    if b.is_empty() {
        return String::new();
    }
    if b.contains("/v1/messages") {
        b.to_string()
    } else if b.ends_with("/v1") {
        // A catalog route base already carries the version prefix
        // (`…/anthropic/v1`); appending `/v1/messages` would double it.
        join_url(b, "/messages")
    } else {
        join_url(b, "/v1/messages")
    }
}

fn anthropic_block(p: &ContentPart) -> Option<Value> {
    match p {
        ContentPart::Text(t) => {
            if t.is_empty() {
                None
            } else {
                Some(json!({ "type": "text", "text": t }))
            }
        }
        ContentPart::Thinking(t) => {
            if t.is_empty() {
                None
            } else {
                Some(json!({ "type": "thinking", "thinking": t }))
            }
        }
        ContentPart::ToolUse { id, name, input } => Some(json!({
            "type": "tool_use", "id": id, "name": name, "input": input,
        })),
        ContentPart::ToolResult {
            tool_call_id,
            content,
            is_error,
        } => Some(json!({
            "type": "tool_result",
            // Anthropic's wire key is `tool_use_id`; our contract calls it
            // `tool_call_id`.
            "tool_use_id": tool_call_id,
            "content": content,
            "is_error": is_error,
        })),
        ContentPart::Image {
            media_type,
            data,
            source,
        } => Some(match source {
            ImageSource::Url => json!({
                "type": "image",
                "source": { "type": "url", "url": data },
            }),
            ImageSource::Base64 => json!({
                "type": "image",
                "source": { "type": "base64", "media_type": media_type, "data": data },
            }),
        }),
    }
}

/// Anthropic Messages array. Tool results are *user* turns and consecutive
/// same-role turns are merged, because the API rejects non-alternating roles -
/// which is exactly what two parallel tool calls produce.
pub fn anthropic_messages(req: &LlmRequest) -> Vec<Value> {
    let mut raw: Vec<(Role, Vec<Value>)> = Vec::new();

    for m in &req.messages {
        let mut blocks: Vec<Value> = Vec::new();
        let mut role = m.role;
        // A Tool-role message's text *is* the tool result payload, so it must
        // not also be emitted as a free text block.
        let is_tool_result =
            m.role == Role::Tool || (m.role == Role::User && m.tool_call_id.is_some());
        let mut has_tool_result = false;
        match &m.content {
            MessageContent::Text(t) => {
                if !t.is_empty() && !is_tool_result {
                    blocks.push(json!({ "type": "text", "text": t }));
                }
            }
            MessageContent::Parts(parts) => {
                for p in parts {
                    if let Some(b) = anthropic_block(p) {
                        if b.get("type").and_then(Value::as_str) == Some("tool_result") {
                            has_tool_result = true;
                        }
                        blocks.push(b);
                    }
                }
            }
        }
        // Native tool calls on the message object. An empty id cannot be a
        // tool_use, and its result is downgraded below.
        for tc in &m.tool_calls {
            if tc.id.trim().is_empty() {
                continue;
            }
            blocks.push(json!({
                "type": "tool_use", "id": tc.id, "name": tc.name, "input": tc.arguments,
            }));
        }
        if is_tool_result {
            match m
                .tool_call_id
                .as_ref()
                .map(|id| id.trim())
                .filter(|id| !id.is_empty())
            {
                Some(id) => {
                    if !has_tool_result {
                        let mut block = json!({
                            "type": "tool_result",
                            "tool_use_id": id,
                            "content": m.content.text(),
                        });
                        if m.is_error {
                            block["is_error"] = Value::Bool(true);
                        }
                        blocks.insert(0, block);
                    }
                    role = Role::User;
                }
                // A tool message with no id cannot be a tool_result; its text
                // is kept as an ordinary block instead of being dropped.
                None if !has_tool_result => {
                    let text = m.content.text();
                    if !text.is_empty() {
                        blocks.push(json!({ "type": "text", "text": text }));
                    }
                }
                None => {}
            }
        }
        raw.push((role, blocks));
    }

    merge_block_messages(raw)
        .into_iter()
        .map(|(role, blocks)| {
            json!({
                "role": match role { Role::Assistant => "assistant", _ => "user" },
                "content": blocks,
            })
        })
        .collect()
}

fn anthropic_tools(tools: &[ToolSpec]) -> Value {
    if tools.is_empty() {
        return Value::Null;
    }
    Value::Array(
        tools
            .iter()
            .map(|t| {
                json!({
                    "name": t.name,
                    "description": t.description,
                    // Anthropic's key is `input_schema`, not `parameters`.
                    "input_schema": t.parameters,
                })
            })
            .collect(),
    )
}

pub fn anthropic_usage(json: &Value) -> Usage {
    let u = json.get("usage").cloned().unwrap_or_default();
    Usage {
        input_tokens: u32_field(&u, "input_tokens").unwrap_or(0),
        output_tokens: u32_field(&u, "output_tokens").unwrap_or(0),
        cached_input_tokens: u32_field(&u, "cache_read_input_tokens")
            .or_else(|| u32_field(&u, "cached_input_tokens"))
            .unwrap_or(0),
        reasoning_tokens: 0,
    }
}

impl Dialect for AnthropicDialect {
    fn kind(&self) -> DialectId {
        DialectId::Anthropic
    }

    fn auth_style(&self) -> AuthStyle {
        AuthStyle::XApiKey
    }

    fn build(&self, req: &LlmRequest, cfg: &ProviderConfig) -> Result<PreparedRequest, LlmError> {
        let normalized = super::history::normalized_request(req);
        let req = &*normalized;
        let base = cfg
            .base_url
            .clone()
            .unwrap_or_else(|| default_base_url(&cfg.id));
        let url = anthropic_messages_url(&base);
        if url.is_empty() {
            return Err(LlmError::BadRequest(format!(
                "provider '{}' needs a base URL",
                cfg.id
            )));
        }
        let mut headers = vec![
            ("content-type".to_string(), "application/json".to_string()),
            (
                "anthropic-version".to_string(),
                ANTHROPIC_VERSION.to_string(),
            ),
        ];

        let max = req
            .max_output_tokens
            .unwrap_or_else(|| self.default_max_output(&req.model));
        // `max_tokens` is mandatory on this API.
        let mut thinking = req.thinking.clone();
        if let Some(ThinkingMode::On { budget_tokens }) = &mut thinking {
            // The budget is drawn from the same allowance as the answer, so a
            // budget >= max_tokens would let a turn produce zero output.
            let cap = max.saturating_sub(1024).max(1024);
            *budget_tokens = (*budget_tokens).min(cap);
        }

        let mut body = Map::new();
        body.insert("model".to_string(), Value::String(req.model.clone()));
        body.insert(
            "messages".to_string(),
            Value::Array(anthropic_messages(req)),
        );
        body.insert("max_tokens".to_string(), json!(max));
        body.insert("stream".to_string(), Value::Bool(req.stream));
        if !req.system.trim().is_empty() {
            body.insert(
                "system".to_string(),
                Value::String(req.system.trim().to_string()),
            );
        }
        let mut temperature_dropped = false;
        if let Some(t) = req.temperature {
            // Extended thinking requires temperature == 1; sending the caller's
            // value is a hard 400.
            if thinking.is_none() {
                body.insert("temperature".to_string(), json!(t));
            } else {
                temperature_dropped = true;
            }
        }
        if !req.stop.is_empty() {
            body.insert("stop_sequences".to_string(), json!(req.stop));
        }
        if let Some(tools) = non_null(anthropic_tools(&req.tools)) {
            body.insert("tools".to_string(), tools);
        }
        match &thinking {
            Some(ThinkingMode::On { budget_tokens }) => {
                body.insert(
                    "thinking".to_string(),
                    json!({ "type": "enabled", "budget_tokens": budget_tokens }),
                );
            }
            Some(ThinkingMode::Off) => {
                body.insert("thinking".to_string(), json!({ "type": "disabled" }));
            }
            _ => {}
        }
        let _ = temperature_dropped;

        let mut body_value = Value::Object(body);
        merge_extra(&mut body_value, &req.extra);
        merge_extra(&mut body_value, &cfg.extra);
        merge_extra(&mut body_value, &self.extras(req, cfg));

        let key = cfg.api_key.clone();
        let (url, auth) = apply_auth(auth_style_of(self, cfg), key.as_deref(), redact_url(&url));
        headers.extend(auth);
        headers.extend(cfg.headers.clone());

        Ok(PreparedRequest {
            url,
            method: Method::Post,
            headers,
            body: body_value,
        })
    }

    fn parse(&self, body: &Value) -> Result<LlmResponse, LlmError> {
        if let Some(err) = body.get("error") {
            return Err(anthropic_api_error(err));
        }
        let blocks = body.get("content").and_then(|c| c.as_array());
        let mut text = String::new();
        let mut reasoning = String::new();
        let mut tool_calls = Vec::new();
        if let Some(blocks) = blocks {
            for b in blocks {
                match str_field(b, "type").unwrap_or_default() {
                    "text" => {
                        if let Some(t) = str_field(b, "text") {
                            text.push_str(t);
                        }
                    }
                    "thinking" => {
                        if let Some(t) = str_field(b, "thinking") {
                            reasoning.push_str(t);
                        }
                    }
                    "redacted_thinking" => reasoning.push_str("[redacted]"),
                    "tool_use" => {
                        let name = str_field(b, "name").unwrap_or_default().to_string();
                        if name.is_empty() {
                            continue;
                        }
                        tool_calls.push(ToolCall::new(
                            str_field(b, "id")
                                .map(str::to_string)
                                .unwrap_or_else(|| format!("toolu_{}", tool_calls.len())),
                            name,
                            b.get("input").cloned().unwrap_or_else(|| json!({})),
                        ));
                    }
                    _ => {}
                }
            }
        }
        let finish_reason =
            FinishReason::from_anthropic(str_field(body, "stop_reason").unwrap_or_default());
        Ok(LlmResponse {
            text,
            reasoning: if reasoning.trim().is_empty() {
                None
            } else {
                Some(reasoning)
            },
            // Only the Chat Completions dialect speaks this field.
            reasoning_details: None,
            tool_calls,
            usage: anthropic_usage(body),
            finish_reason,
            raw: body.clone(),
        })
    }

    fn apply_stream_event(&self, state: &mut StreamState, ev: SseEvent) -> Result<(), LlmError> {
        state.frames += 1;
        if apply_common_stream_event(state, &ev) {
            return Ok(());
        }
        let SseEvent::Event { data, .. } = &ev else {
            return Ok(());
        };
        let Ok(json) = serde_json::from_str::<Value>(data) else {
            return Ok(());
        };
        let ty = str_field(&json, "type").unwrap_or_default();
        if ty.is_empty() {
            return Ok(());
        }
        state.recognized = true;
        let index = json.get("index").and_then(|v| v.as_u64()).unwrap_or(0) as usize;

        match ty {
            "message_start" => {
                let message = json.get("message").cloned().unwrap_or_default();
                if let Some(model) = str_field(&message, "model") {
                    state.model = Some(model.to_string());
                }
                // `message_start` nests usage under `message`, unlike every
                // other Anthropic frame.
                if message.get("usage").is_some() {
                    state.set_usage(anthropic_usage(&message));
                }
            }
            "content_block_start" => {
                let block = json.get("content_block").cloned().unwrap_or_default();
                match str_field(&block, "type").unwrap_or_default() {
                    // Anthropic ships the FIRST text/thinking fragment inside
                    // the start event, not as a delta.
                    "text" => {
                        if let Some(t) = str_field(&block, "text") {
                            state.push_text(t);
                        }
                    }
                    "thinking" => {
                        if let Some(t) = str_field(&block, "thinking") {
                            state.push_reasoning(t);
                        }
                    }
                    "tool_use" => {
                        let id = str_field(&block, "id").map(str::to_string);
                        let name = str_field(&block, "name").unwrap_or_default();
                        // Anthropic sends input: {} as a placeholder and the
                        // real arguments as input_json_delta fragments.
                        // Seeding the buffer with the placeholder would prefix
                        // the accumulated JSON with {}.
                        let initial = block
                            .get("input")
                            .filter(|v| {
                                !v.is_null() && v.as_object().map(|o| !o.is_empty()).unwrap_or(true)
                            })
                            .map(|v| v.to_string())
                            .unwrap_or_default();
                        state.push_tool_fragment(index, id, name, &initial);
                    }
                    _ => {}
                }
            }
            "content_block_delta" => {
                let delta = json.get("delta").cloned().unwrap_or_default();
                let delta_type = str_field(&delta, "type").unwrap_or_default();
                if delta_type == "text_delta" {
                    if let Some(t) = str_field(&delta, "text") {
                        state.push_text(t);
                    }
                } else if delta_type == "thinking_delta" {
                    if let Some(t) = str_field(&delta, "thinking") {
                        state.push_reasoning(t);
                    }
                } else if delta_type == "input_json_delta" {
                    if let Some(partial) = str_field(&delta, "partial_json") {
                        state.push_tool_fragment(index, None, "", partial);
                    }
                }
                // `signature_delta` and `citations_delta` carry integrity
                // metadata we do not need to replay.
            }
            "content_block_stop" => {
                // A `tool_use` block is complete exactly here: every
                // `input_json_delta` has arrived and the next block has not
                // started. `push_tool_ready` ignores text/thinking blocks
                // because only tool calls have a fragment at this index.
                state.push_tool_ready(index);
            }
            "message_delta" => {
                if let Some(reason) = json
                    .get("delta")
                    .and_then(|d| d.get("stop_reason"))
                    .and_then(|v| v.as_str())
                {
                    state.set_finish(FinishReason::from_anthropic(reason));
                }
                // `message_delta` usage usually carries only `output_tokens`;
                // `set_usage` merges instead of overwriting.
                state.set_usage(anthropic_usage(&json));
            }
            "message_stop" => state.mark_done(),
            "error" => {
                let err = json.get("error").cloned().unwrap_or_default();
                let msg = anthropic_api_error(&err).to_string();
                state.emit(LlmEvent::Error(msg));
                state.set_finish(FinishReason::Error);
                state.mark_done();
                return Err(LlmError::BadResponse("anthropic stream error".into()));
            }
            _ => {}
        }
        Ok(())
    }

    fn default_max_output(&self, model: &str) -> u32 {
        catalog::max_output_for(model).unwrap_or(8192)
    }
}

fn anthropic_api_error(err: &Value) -> LlmError {
    let ty = str_field(err, "type").unwrap_or_default();
    let msg = str_field(err, "message").unwrap_or_default().to_string();
    let detail = if msg.is_empty() { err.to_string() } else { msg };
    match ty {
        "rate_limit_error" => LlmError::RateLimited {
            retry_after: None,
            detail,
        },
        "authentication_error" | "permission_error" => LlmError::Auth(detail),
        "not_found_error" => LlmError::ModelNotFound(detail),
        "overloaded_error" | "api_error" => LlmError::Transport(detail),
        _ if err.get("type").is_some() => LlmError::BadResponse(format!("{ty}: {detail}")),
        _ => LlmError::BadResponse(detail),
    }
}

// ---------------------------------------------------------------------------
// Gemini
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Clone, Copy)]
pub struct GeminiDialect;

impl GeminiDialect {
    pub fn new() -> Self {
        GeminiDialect
    }
}

fn gemini_url(base: &str, model: &str, stream: bool) -> String {
    let model = model.trim().trim_start_matches("models/");
    let b = base.trim().trim_end_matches('/');
    let (b, query) = match b.split_once('?') {
        Some((head, q)) => (head, Some(q.to_string())),
        None => (b, None),
    };
    let b = if b.contains("/models") {
        b.to_string()
    } else {
        format!("{b}/v1beta/models")
    };
    let verb = if stream {
        "streamGenerateContent"
    } else {
        "generateContent"
    };
    let mut url = format!("{b}/{model}:{verb}");
    if stream {
        url = append_query(&url, "alt=sse");
    }
    if let Some(q) = query {
        url = append_query(&url, &q);
    }
    url
}

fn gemini_part(p: &ContentPart, fn_names: &mut Vec<(String, String)>) -> Option<Value> {
    match p {
        ContentPart::Text(t) => (!t.is_empty()).then(|| json!({ "text": t })),
        // Gemini thought parts need their provider `thoughtSignature` to be
        // replayed; without it the request is rejected, so plain thinking is
        // not sent back.
        ContentPart::Thinking(_) => None,
        ContentPart::ToolUse { id, name, input } => {
            fn_names.push((id.clone(), name.clone()));
            Some(json!({ "functionCall": { "name": name, "args": input } }))
        }
        ContentPart::ToolResult {
            tool_call_id,
            content,
            ..
        } => match fn_names.iter().find(|(id, _)| id == tool_call_id) {
            Some((_, name)) => Some(json!({
                "functionResponse": { "name": name, "response": { "result": content } }
            })),
            // An answer with no matching call is invalid as a
            // functionResponse; keep it as text instead.
            None => Some(json!({ "text": content })),
        },
        ContentPart::Image {
            media_type,
            data,
            source,
        } => Some(match source {
            ImageSource::Url => json!({
                "fileData": { "fileUri": data }
            }),
            ImageSource::Base64 => json!({
                "inlineData": { "mimeType": media_type, "data": data }
            }),
        }),
    }
}

/// Gemini `contents`. The API never returns ids for `functionCall`, so we
/// mint stable `call_<n>` ids on parse and map them back to names here -
/// without that lookup a `tool_call_id` could not be turned back into the
/// `functionResponse.name` Gemini requires.
pub fn gemini_contents(req: &LlmRequest) -> Vec<Value> {
    let mut raw: Vec<(Role, Vec<Value>)> = Vec::new();
    let mut fn_names: Vec<(String, String)> = Vec::new();

    for m in &req.messages {
        let role = match m.role {
            Role::Assistant => Role::Assistant,
            _ => Role::User,
        };
        let tool_result_id = m
            .tool_call_id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty());
        let mut parts: Vec<Value> = Vec::new();
        match &m.content {
            MessageContent::Text(t) => {
                if !t.is_empty() && tool_result_id.is_none() {
                    parts.push(json!({ "text": t }));
                }
            }
            MessageContent::Parts(list) => {
                for p in list {
                    if let Some(v) = gemini_part(p, &mut fn_names) {
                        parts.push(v);
                    }
                }
            }
        }
        for tc in &m.tool_calls {
            if !tc.id.trim().is_empty() {
                fn_names.push((tc.id.clone(), tc.name.clone()));
            }
            parts.push(json!({ "functionCall": { "name": tc.name, "args": tc.arguments } }));
        }
        if let Some(id) = tool_result_id {
            // The tool result *is* this turn's content; a matching function
            // declaration turns it into the response part Gemini expects.
            let already_answered = parts.iter().any(|p| p.get("functionResponse").is_some());
            let name = fn_names
                .iter()
                .find(|(call_id, _)| call_id == id)
                .map(|(_, name)| name.clone());
            match name.filter(|_| !already_answered) {
                Some(name) => {
                    parts.retain(|p| p.get("text").is_none());
                    // First part of the turn: a function response has to sit
                    // in the same order as its call, ahead of merged text or
                    // images.
                    parts.insert(
                        0,
                        json!({
                            "functionResponse": {
                                "name": name,
                                "response": { "result": m.content.text() },
                            }
                        }),
                    );
                }
                // No declaration to answer: keep the text, never a
                // functionResponse with an invented function name.
                None if !already_answered => {
                    let text = m.content.text();
                    if !text.is_empty() {
                        parts.push(json!({ "text": text }));
                    }
                }
                None => {}
            }
        }
        raw.push((role, parts));
    }

    merge_block_messages(raw)
        .into_iter()
        .map(|(role, parts)| {
            json!({
                "role": if role == Role::Assistant { "model" } else { "user" },
                "parts": parts,
            })
        })
        .collect()
}

fn gemini_tools(tools: &[ToolSpec]) -> Value {
    if tools.is_empty() {
        return Value::Null;
    }
    let decls: Vec<Value> = tools
        .iter()
        .map(|t| {
            json!({
                "name": t.name,
                "description": t.description,
                "parameters": t.parameters,
            })
        })
        .collect();
    json!([{ "functionDeclarations": decls }])
}

pub fn gemini_usage(json: &Value) -> Usage {
    let u = json.get("usageMetadata").cloned().unwrap_or_default();
    Usage {
        input_tokens: u32_field(&u, "promptTokenCount").unwrap_or(0),
        output_tokens: u32_field(&u, "candidatesTokenCount").unwrap_or(0),
        cached_input_tokens: u32_field(&u, "cachedContentTokenCount").unwrap_or(0),
        reasoning_tokens: u32_field(&u, "thoughtsTokenCount").unwrap_or(0),
    }
}

/// The 3.x family takes a named `thinkingLevel`; 2.5 took a token
/// `thinkingBudget`.
fn gemini_thinking_config(model: &str, thinking: Option<&ThinkingMode>) -> Option<Value> {
    let is_3x = gemini_major(model) >= 3;
    match thinking {
        None => None,
        Some(ThinkingMode::Auto) => None,
        Some(ThinkingMode::Off) => Some(if is_3x {
            json!({ "thinkingLevel": "none" })
        } else {
            json!({ "thinkingBudget": 0 })
        }),
        Some(ThinkingMode::On { budget_tokens }) => Some(if is_3x {
            json!({ "thinkingLevel": budget_to_effort(*budget_tokens) })
        } else {
            json!({ "thinkingBudget": budget_tokens })
        }),
    }
}

fn gemini_major(model: &str) -> u32 {
    let m = model.to_ascii_lowercase();
    let rest = m.trim_start_matches("gemini-");
    rest.split(['.', '-', ' '])
        .next()
        .and_then(|n| n.parse::<u32>().ok())
        .unwrap_or(0)
}

impl Dialect for GeminiDialect {
    fn kind(&self) -> DialectId {
        DialectId::Gemini
    }

    fn auth_style(&self) -> AuthStyle {
        AuthStyle::Custom("x-goog-api-key")
    }

    /// The harness treats Gemini turns as single requests (as the old client
    /// did at `swarm/llm.rs:268-270`) and fake-chunked the result into
    /// 120-character events. One real request plus one event is both simpler
    /// and more honest, so streaming is off here.
    ///
    /// The SSE handler below is nonetheless implemented and tested, so
    /// flipping this flag is a one-line change rather than a rewrite.
    fn supports_streaming(&self) -> bool {
        false
    }

    fn build(&self, req: &LlmRequest, cfg: &ProviderConfig) -> Result<PreparedRequest, LlmError> {
        let normalized = super::history::normalized_request(req);
        let req = &*normalized;
        let base = cfg
            .base_url
            .clone()
            .unwrap_or_else(|| default_base_url(&cfg.id));
        if base.trim().is_empty() {
            return Err(LlmError::BadRequest(format!(
                "provider '{}' needs a base URL",
                cfg.id
            )));
        }
        let url = gemini_url(&base, &req.model, req.stream);
        let mut headers = vec![("content-type".to_string(), "application/json".to_string())];

        let mut gen = Map::new();
        if let Some(max) = req.max_output_tokens {
            gen.insert("maxOutputTokens".to_string(), json!(max));
        }
        if let Some(t) = req.temperature {
            gen.insert("temperature".to_string(), json!(t));
        }
        if !req.stop.is_empty() {
            gen.insert("stopSequences".to_string(), json!(req.stop));
        }
        if let Some(tc) = gemini_thinking_config(&req.model, req.thinking.as_ref()) {
            gen.insert("thinkingConfig".to_string(), tc);
        }

        let mut body = Map::new();
        body.insert("contents".to_string(), Value::Array(gemini_contents(req)));
        if !gen.is_empty() {
            body.insert("generationConfig".to_string(), Value::Object(gen));
        }
        if !req.system.trim().is_empty() {
            body.insert(
                "systemInstruction".to_string(),
                json!({ "parts": [{ "text": req.system.trim() }] }),
            );
        }
        if let Some(tools) = non_null(gemini_tools(&req.tools)) {
            body.insert("tools".to_string(), tools);
        }

        let mut body_value = Value::Object(body);
        merge_extra(&mut body_value, &req.extra);
        merge_extra(&mut body_value, &cfg.extra);
        merge_extra(&mut body_value, &self.extras(req, cfg));

        let key = cfg.api_key.clone();
        let (url, auth) = apply_auth(auth_style_of(self, cfg), key.as_deref(), redact_url(&url));
        headers.extend(auth);
        headers.extend(cfg.headers.clone());
        Ok(PreparedRequest {
            url,
            method: Method::Post,
            headers,
            body: body_value,
        })
    }

    fn parse(&self, body: &Value) -> Result<LlmResponse, LlmError> {
        if let Some(err) = body.get("error") {
            return Err(gemini_api_error(err));
        }
        if let Some(blocked) = body
            .get("promptFeedback")
            .and_then(|p| p.get("blockReason"))
            .and_then(|v| v.as_str())
        {
            if !blocked.is_empty() && blocked != "BLOCK_REASON_UNSPECIFIED" {
                return Err(LlmError::ContentFiltered(blocked.to_string()));
            }
        }
        let candidate = body
            .get("candidates")
            .and_then(|c| c.as_array())
            .and_then(|a| a.first())
            .cloned()
            .ok_or_else(|| {
                LlmError::BadResponse(format!(
                    "no `candidates` in Gemini response: {}",
                    super::error::truncate(&body.to_string(), 300)
                ))
            })?;

        let mut text = String::new();
        let mut reasoning = String::new();
        let mut tool_calls = Vec::new();
        if let Some(parts) = candidate
            .get("content")
            .and_then(|c| c.get("parts"))
            .and_then(|p| p.as_array())
        {
            for (i, part) in parts.iter().enumerate() {
                if let Some(t) = str_field(part, "text") {
                    if part
                        .get("thought")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false)
                    {
                        reasoning.push_str(t);
                    } else {
                        text.push_str(t);
                    }
                }
                if let Some(fc) = part.get("functionCall") {
                    let name = str_field(fc, "name").unwrap_or_default().to_string();
                    if name.is_empty() {
                        continue;
                    }
                    tool_calls.push(ToolCall::new(
                        format!("call_{i}"),
                        name,
                        fc.get("args").cloned().unwrap_or_else(|| json!({})),
                    ));
                }
            }
        }

        let finish_reason =
            FinishReason::from_gemini(str_field(&candidate, "finishReason").unwrap_or_default());
        Ok(LlmResponse {
            text,
            reasoning: if reasoning.trim().is_empty() {
                None
            } else {
                Some(reasoning)
            },
            // Only the Chat Completions dialect speaks this field.
            reasoning_details: None,
            tool_calls,
            usage: gemini_usage(body),
            finish_reason,
            raw: body.clone(),
        })
    }

    fn apply_stream_event(&self, state: &mut StreamState, ev: SseEvent) -> Result<(), LlmError> {
        state.frames += 1;
        if apply_common_stream_event(state, &ev) {
            return Ok(());
        }
        let SseEvent::Event { data, .. } = &ev else {
            return Ok(());
        };
        let Ok(json) = serde_json::from_str::<Value>(data) else {
            return Ok(());
        };
        if json.get("candidates").is_none() {
            return Ok(());
        }
        state.recognized = true;
        state.raw = json.clone();

        if let Some(model) = str_field(&json, "modelVersion") {
            state.model = Some(model.to_string());
        }
        let candidate = json
            .get("candidates")
            .and_then(|c| c.as_array())
            .and_then(|a| a.first())
            .cloned()
            .unwrap_or_default();
        let base_index = state.tools.len();
        let mut added = 0usize;
        if let Some(parts) = candidate
            .get("content")
            .and_then(|c| c.get("parts"))
            .and_then(|p| p.as_array())
        {
            for part in parts {
                if let Some(t) = str_field(part, "text") {
                    if part
                        .get("thought")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false)
                    {
                        state.push_reasoning(t);
                    } else {
                        state.push_text(t);
                    }
                }
                if let Some(fc) = part.get("functionCall") {
                    let name = str_field(fc, "name").unwrap_or_default();
                    if !name.is_empty() {
                        let index = base_index + added;
                        added += 1;
                        state.push_tool_fragment(
                            index,
                            Some(format!("call_{index}")),
                            name,
                            &fc.get("args")
                                .cloned()
                                .unwrap_or_else(|| json!({}))
                                .to_string(),
                        );
                        // Gemini sends a completed `functionCall` part, not
                        // argument fragments, so this is already the earliest
                        // safe point. (`supports_streaming()` is still false
                        // for this dialect, so the live client path reaches the
                        // same signal through `LlmResponse::into_events`.)
                        state.push_tool_ready(index);
                    }
                }
            }
        }
        if let Some(reason) = str_field(&candidate, "finishReason") {
            if !reason.is_empty() {
                state.set_finish(FinishReason::from_gemini(reason));
                state.push_all_tools_ready();
                state.mark_done();
            }
        }
        state.set_usage(gemini_usage(&json));
        Ok(())
    }

    fn default_max_output(&self, model: &str) -> u32 {
        catalog::max_output_for(model).unwrap_or(8192)
    }
}

fn gemini_api_error(err: &Value) -> LlmError {
    let msg = str_field(err, "message")
        .map(str::to_string)
        .unwrap_or_else(|| err.to_string());
    let status = err.get("status").and_then(|v| v.as_str()).unwrap_or("");
    match status {
        "RESOURCE_EXHAUSTED" => LlmError::RateLimited {
            retry_after: None,
            detail: msg,
        },
        "PERMISSION_DENIED" | "UNAUTHENTICATED" => LlmError::Auth(msg),
        "NOT_FOUND" => LlmError::ModelNotFound(msg),
        "SAFETY" | "PROHIBITED_CONTENT" | "SPII" => LlmError::ContentFiltered(msg),
        _ if err.to_string().contains("RESOURCE_EXHAUSTED") => LlmError::RateLimited {
            retry_after: None,
            detail: msg,
        },
        _ => LlmError::BadResponse(msg),
    }
}

// ---------------------------------------------------------------------------
// Local
// ---------------------------------------------------------------------------

/// Local inference servers (Ollama, LM Studio, llama.cpp).
///
/// All three expose OpenAI-compatible `/v1/chat/completions`, so the wire
/// shape is reused verbatim; what differs is the *contract*: no credential, no
/// `stream_options`, a conservative output cap, and tolerance for Ollama's
/// native line format. The old code lumped every localhost URL into `custom`,
/// which meant local models had no catalog entry, no context window and no
/// (zero) price.
#[derive(Debug, Default, Clone, Copy)]
pub struct LocalDialect;

impl LocalDialect {
    pub fn new() -> Self {
        LocalDialect
    }
}

impl Dialect for LocalDialect {
    fn kind(&self) -> DialectId {
        DialectId::Local
    }

    fn auth_style(&self) -> AuthStyle {
        AuthStyle::None
    }

    fn build(&self, req: &LlmRequest, cfg: &ProviderConfig) -> Result<PreparedRequest, LlmError> {
        let normalized = super::history::normalized_request(req);
        let req = &*normalized;
        let base = cfg
            .base_url
            .clone()
            .unwrap_or_else(|| default_base_url(&cfg.id));
        let url = openai_chat_url(&base);
        if url.is_empty() {
            return Err(LlmError::BadRequest(format!(
                "provider '{}' needs a base URL",
                cfg.id
            )));
        }
        let mut headers = vec![("content-type".to_string(), "application/json".to_string())];

        let mut body = Map::new();
        body.insert("model".to_string(), Value::String(req.model.clone()));
        body.insert("messages".to_string(), Value::Array(openai_messages(req)));
        body.insert("stream".to_string(), Value::Bool(req.stream));
        if let Some(max) = req.max_output_tokens {
            body.insert("max_tokens".to_string(), json!(max));
        }
        if let Some(t) = req.temperature {
            body.insert("temperature".to_string(), json!(t));
        }
        if !req.stop.is_empty() {
            body.insert("stop".to_string(), json!(req.stop));
        }
        if let Some(tools) = non_null(openai_tool_specs(&req.tools)) {
            body.insert("tools".to_string(), tools);
        }
        // No `stream_options`: llama.cpp and LM Studio reject unknown body
        // fields on some builds, and local servers already report usage on the
        // final chunk.

        let mut body_value = Value::Object(body);
        merge_extra(&mut body_value, &req.extra);
        merge_extra(&mut body_value, &cfg.extra);

        headers.extend(cfg.headers.clone());
        Ok(PreparedRequest {
            url,
            method: Method::Post,
            headers,
            body: body_value,
        })
    }

    fn parse(&self, body: &Value) -> Result<LlmResponse, LlmError> {
        // Ollama's native `/api/chat` response is a superset of the compat
        // shape for our purposes.
        if let Some(msg) = body.get("message") {
            let mut out = OpenAiDialect::new()
                .parse(&json!({ "choices": [{ "message": msg, "finish_reason": "stop" }] }))?;
            out.raw = body.clone();
            out.usage = Usage {
                input_tokens: body
                    .get("prompt_eval_count")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0) as u32,
                output_tokens: body.get("eval_count").and_then(|v| v.as_u64()).unwrap_or(0) as u32,
                cached_input_tokens: 0,
                reasoning_tokens: 0,
            };
            return Ok(out);
        }
        OpenAiDialect::new().parse(body)
    }

    fn apply_stream_event(&self, state: &mut StreamState, ev: SseEvent) -> Result<(), LlmError> {
        state.frames += 1;
        if apply_common_stream_event(state, &ev) {
            return Ok(());
        }
        let SseEvent::Event { data, .. } = &ev else {
            return Ok(());
        };
        let Ok(json) = serde_json::from_str::<Value>(data) else {
            return Ok(());
        };
        // Ollama native: bare JSON lines, no `data:` prefix, `done: true`.
        if let Some(msg) = json.get("message") {
            state.recognized = true;
            if let Some(t) = msg.get("content").and_then(|v| v.as_str()) {
                state.push_text(t);
            }
            if let Some(t) = msg.get("thinking").and_then(|v| v.as_str()) {
                state.push_reasoning(t);
            }
            state.set_usage(Usage {
                input_tokens: json
                    .get("prompt_eval_count")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0) as u32,
                output_tokens: json.get("eval_count").and_then(|v| v.as_u64()).unwrap_or(0) as u32,
                cached_input_tokens: 0,
                reasoning_tokens: 0,
            });
            if json.get("done").and_then(|d| d.as_bool()).unwrap_or(false) {
                state.mark_done();
            }
            return Ok(());
        }
        OpenAiDialect::new().apply_stream_event(state, ev)
    }

    fn default_max_output(&self, model: &str) -> u32 {
        catalog::max_output_for(model).unwrap_or(4096)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Feed frames one at a time and keep each frame's events, so a test can
    /// prove *when* a readiness event appeared, not merely that it did.
    fn feed_frames(d: &dyn Dialect, frames: &[&str]) -> Vec<Vec<LlmEvent>> {
        let mut state = StreamState::new();
        let mut decoder = SseDecoder::new();
        let mut out = Vec::new();
        for frame in frames {
            for ev in decoder.push(frame.as_bytes()) {
                d.apply_stream_event(&mut state, ev).expect("frame folds");
            }
            out.push(state.take_pending_events());
        }
        for ev in decoder.finish() {
            d.apply_stream_event(&mut state, ev).expect("tail folds");
        }
        out.push(state.take_pending_events());
        out
    }

    fn ready_calls(batches: &[Vec<LlmEvent>]) -> Vec<ToolCall> {
        batches
            .iter()
            .flatten()
            .filter_map(|ev| match ev {
                LlmEvent::ToolCallReady(call) => Some(call.clone()),
                _ => None,
            })
            .collect()
    }

    fn ready_at(batches: &[Vec<LlmEvent>], id: &str) -> Option<usize> {
        batches.iter().position(|batch| {
            batch
                .iter()
                .any(|ev| matches!(ev, LlmEvent::ToolCallReady(c) if c.id == id))
        })
    }

    #[test]
    fn anthropic_content_block_stop_emits_the_completed_call_early() {
        let d = AnthropicDialect::new();
        let frames = [
            // Block 0: text, so its stop must not announce anything.
            "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"On it.\"}}\n\n",
            "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
            // Block 1: first tool call.
            "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"tool_use\",\"id\":\"toolu_1\",\"name\":\"view_file\",\"input\":{}}}\n\n",
            "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"path\\\":\"}}\n\n",
            "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"\\\"a.rs\\\"}\"}}\n\n",
            // <<< the early point under test
            "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":1}\n\n",
            // Block 2: second tool call starts only after that stop.
            "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":2,\"content_block\":{\"type\":\"tool_use\",\"id\":\"toolu_2\",\"name\":\"view_file\",\"input\":{}}}\n\n",
            "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":2,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"path\\\":\\\"b.rs\\\"}\"}}\n\n",
            "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":2}\n\n",
            "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"}}\n\n",
            "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n",
        ];
        let batches = feed_frames(&d, &frames);

        let first_ready = ready_at(&batches, "toolu_1").expect("first call must become ready");
        assert_eq!(
            first_ready, 5,
            "the ready event must fire on the first call's content_block_stop"
        );
        assert!(
            first_ready < 6,
            "the call must be ready before the second block starts"
        );

        let calls = ready_calls(&batches);
        assert_eq!(calls.len(), 2, "one ready event per call: {calls:?}");
        assert_eq!(calls[0].id, "toolu_1");
        assert_eq!(
            calls[0].arguments,
            json!({"path": "a.rs"}),
            "arguments must be complete at the stop"
        );
        assert_eq!(calls[1].id, "toolu_2");
        assert_eq!(calls[1].arguments, json!({"path": "b.rs"}));
    }

    #[test]
    fn openai_new_index_emits_the_previous_call_once() {
        let d = OpenAiDialect::new();
        let frames = [
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_a\",\"function\":{\"name\":\"view_file\",\"arguments\":\"{\\\"path\\\":\"}}]}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"\\\"a.rs\\\"}\"}}]}}]}\n\n",
            // A new index proves index 0's arguments are complete.
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":1,\"id\":\"call_b\",\"function\":{\"name\":\"list_dir\",\"arguments\":\"{\\\"path\\\":\\\"src\\\"}\"}}]}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n",
            // No further ready events may come from the sentinel.
            "data: [DONE]\n\n",
        ];
        let batches = feed_frames(&d, &frames);

        let first_ready = ready_at(&batches, "call_a").expect("call_a must become ready");
        assert_eq!(
            first_ready, 2,
            "call_a must be emitted on the frame that starts index 1"
        );
        let second_ready = ready_at(&batches, "call_b").expect("call_b must become ready");
        assert_eq!(
            second_ready, 3,
            "the last call is emitted when finish_reason arrives"
        );

        let calls = ready_calls(&batches);
        assert_eq!(
            calls.len(),
            2,
            "no duplicates at finish or [DONE]: {calls:?}"
        );
        assert_eq!(calls[0].id, "call_a");
        assert_eq!(calls[0].arguments, json!({"path": "a.rs"}));
        assert_eq!(calls[1].id, "call_b");
        assert_eq!(calls[1].name, "list_dir");
        assert_eq!(calls[1].arguments, json!({"path": "src"}));
    }

    #[test]
    fn openai_finish_reports_only_unannounced_calls() {
        // With a single call the new-index signal never fires, so readiness
        // has to come from finish_reason - exactly once.
        let d = OpenAiDialect::new();
        let frames = [
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_a\",\"function\":{\"name\":\"view_file\",\"arguments\":\"{\\\"path\\\":\\\"a.rs\\\"}\"}}]}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n",
            "data: [DONE]\n\n",
        ];
        let batches = feed_frames(&d, &frames);
        let calls = ready_calls(&batches);
        assert_eq!(calls.len(), 1, "finish must not re-emit: {calls:?}");
        assert_eq!(calls[0].id, "call_a");
        assert_eq!(calls[0].arguments, json!({"path": "a.rs"}));
    }

    #[test]
    fn gemini_function_call_part_emits_ready_on_the_parsed_chunk() {
        let d = GeminiDialect::new();
        let frames = [
            "data: {\"candidates\":[{\"content\":{\"parts\":[{\"functionCall\":{\"name\":\"grep_search\",\"args\":{\"pattern\":\"TODO\"}}}]}}]}\n\n",
            "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"done\"}]},\"finishReason\":\"STOP\"}]}\n\n",
        ];
        let batches = feed_frames(&d, &frames);

        let ready = ready_at(&batches, "call_0").expect("functionCall must become ready");
        assert_eq!(ready, 0, "Gemini sends complete args in the part itself");
        let calls = ready_calls(&batches);
        assert_eq!(calls.len(), 1, "no duplicate at finish: {calls:?}");
        assert_eq!(calls[0].name, "grep_search");
        assert_eq!(calls[0].arguments, json!({"pattern": "TODO"}));
    }

    #[test]
    fn replayed_reasoning_details_replace_the_text_trace() {
        let req = LlmRequest::new("iceman-contributor-free", "").with_messages(vec![LlmMessage {
            role: Role::Assistant,
            content: MessageContent::Parts(vec![ContentPart::Thinking("plan".into())]),
            tool_calls: vec![ToolCall::new(
                "call_1",
                "lookup",
                json!({"query": "status"}),
            )],
            tool_call_id: None,
            is_error: false,
        }]);
        let details = json!([{
            "type": "reasoning.text",
            "text": "plan",
            "signature": "sig-1",
        }]);

        let replayed = openai_messages_with(&req, |message| {
            let first = message.tool_calls.first().map(|call| call.id.as_str());
            (first == Some("call_1")).then(|| details.clone())
        });
        assert_eq!(replayed[0]["reasoning_details"], details);
        assert!(
            replayed[0].get("reasoning_content").is_none(),
            "both fields would sign the same turn twice: {}",
            replayed[0]
        );

        // With nothing cached the text trace is unchanged.
        let plain = openai_messages(&req);
        assert_eq!(plain[0]["reasoning_content"], "plan");
        assert!(plain[0].get("reasoning_details").is_none());
    }
}
