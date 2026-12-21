//! The provider-agnostic LLM contract.
//!
//! One request shape, one response shape, one event stream shape. Every wire
//! format is produced from these types by a [`Dialect`](super::dialect::Dialect)
//! and folded back into them, so the harness never sees a provider id in a
//! payload.
//!
//! What changed versus the old `swarm/llm.rs` contract:
//!   * `Usage` splits input / output / **cached input** / reasoning. The old
//!     `UsagePayload` had three lumped counters, which is why
//!     `agent/run_loop.rs` had to price everything at a flat rate.
//!   * `LlmMessage` carries native `tool_calls` / `tool_call_id` instead of
//!     the "assistant wrote a JSON string, user wrote `Tool x result:`" text
//!     convention that the old history mappers had to re-parse.
//!   * `ContentPart` models Anthropic/Gemini multi-block turns, including
//!     tool_use / tool_result / thinking / image.

use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::catalog::AuthStyle;

/// HTTP verb for a prepared request. Local enum rather than `http::Method` so
/// this module stays dependency-free.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Method {
    Get,
    Post,
}

impl Method {
    pub fn as_str(&self) -> &'static str {
        match self {
            Method::Get => "GET",
            Method::Post => "POST",
        }
    }
}

impl fmt::Display for Method {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Authoring intent for extended thinking / reasoning.
///
/// Dialects translate this into whatever their vendor accepts
/// (`reasoning_effort`, `thinking.budget_tokens`, `thinkingConfig`, …); the
/// caller never writes vendor JSON.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThinkingMode {
    /// Let the provider choose; the parameter is omitted entirely.
    #[default]
    Auto,
    /// Explicitly off. Emits the provider's "disabled" form rather than
    /// omitting the parameter, because several vendors default to thinking
    /// on for their reasoning models.
    Off,
    /// On with an explicit token budget (Anthropic requires a number).
    On { budget_tokens: u32 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    System,
    User,
    Assistant,
    Tool,
}

impl Role {
    pub fn from_wire(s: &str) -> Role {
        match s.trim().to_ascii_lowercase().as_str() {
            "system" | "developer" => Role::System,
            "assistant" | "model" => Role::Assistant,
            "tool" | "function" => Role::Tool,
            _ => Role::User,
        }
    }
}

impl fmt::Display for Role {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Role::System => "system",
            Role::User => "user",
            Role::Assistant => "assistant",
            Role::Tool => "tool",
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImageSource {
    /// `data` holds base64 bytes and `media_type` the MIME type.
    Base64,
    /// `data` holds a URL that the provider fetches.
    Url,
}

/// One image attached to a user turn, before a dialect encodes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageInput {
    /// `image/png`, `image/jpeg`, `image/webp`, `image/gif`.
    pub media_type: String,
    /// Raw base64 bytes, without a `data:` prefix.
    pub data: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ContentPart {
    Text(String),
    ToolUse {
        id: String,
        name: String,
        input: Value,
    },
    ToolResult {
        tool_call_id: String,
        content: String,
        #[serde(default)]
        is_error: bool,
    },
    Thinking(String),
    Image {
        media_type: String,
        data: String,
        source: ImageSource,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageContent {
    /// Single-block text. Every dialect can express this; the cheap path.
    Text(String),
    /// Multi-block turn. Required for Anthropic/Gemini tool round-trips.
    Parts(Vec<ContentPart>),
}

impl MessageContent {
    pub fn text(&self) -> String {
        match self {
            MessageContent::Text(t) => t.clone(),
            MessageContent::Parts(parts) => parts
                .iter()
                .filter_map(|p| match p {
                    ContentPart::Text(t) => Some(t.as_str()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("\n"),
        }
    }

    pub fn is_empty(&self) -> bool {
        match self {
            MessageContent::Text(t) => t.is_empty(),
            MessageContent::Parts(p) => p.is_empty(),
        }
    }

    /// Every `tool_result` id referenced by this message, in order. Used to
    /// stitch a parallel tool round-trip back together.
    pub fn tool_result_ids(&self) -> Vec<String> {
        match self {
            MessageContent::Text(_) => Vec::new(),
            MessageContent::Parts(parts) => parts
                .iter()
                .filter_map(|p| match p {
                    ContentPart::ToolResult { tool_call_id, .. } => Some(tool_call_id.clone()),
                    _ => None,
                })
                .collect(),
        }
    }
}

impl From<String> for MessageContent {
    fn from(s: String) -> Self {
        MessageContent::Text(s)
    }
}

impl From<&str> for MessageContent {
    fn from(s: &str) -> Self {
        MessageContent::Text(s.to_string())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: Value,
}

impl ToolCall {
    pub fn new(id: impl Into<String>, name: impl Into<String>, arguments: Value) -> Self {
        ToolCall {
            id: id.into(),
            name: name.into(),
            arguments,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LlmMessage {
    pub role: Role,
    pub content: MessageContent,
    /// Tool calls the assistant emitted in this message (round-tripped back
    /// to the provider so the next turn can answer them).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<ToolCall>,
    /// Set on `Role::Tool` messages: the call being answered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    /// Set when the tool failed. Anthropic's `tool_result` has an `is_error`
    /// field; the other wire formats have no equivalent and ignore it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub is_error: bool,
}

fn is_false(value: &bool) -> bool {
    !*value
}

impl LlmMessage {
    pub fn text(role: Role, text: impl Into<String>) -> Self {
        LlmMessage {
            role,
            content: MessageContent::Text(text.into()),
            tool_calls: Vec::new(),
            tool_call_id: None,
            is_error: false,
        }
    }

    pub fn user(text: impl Into<String>) -> Self {
        Self::text(Role::User, text)
    }

    pub fn system(text: impl Into<String>) -> Self {
        Self::text(Role::System, text)
    }

    pub fn assistant(text: impl Into<String>) -> Self {
        Self::text(Role::Assistant, text)
    }

    /// A tool result turn. Anthropic wants this as a *user* message carrying
    /// `tool_result` blocks; `dialect` handles the role rewrite.
    pub fn tool_result(tool_call_id: impl Into<String>, content: impl Into<String>) -> Self {
        LlmMessage {
            role: Role::Tool,
            content: MessageContent::Text(content.into()),
            tool_calls: Vec::new(),
            tool_call_id: Some(tool_call_id.into()),
            is_error: false,
        }
    }

    /// Mark this tool result as a failure.
    pub fn with_error(mut self) -> Self {
        self.is_error = true;
        self
    }

    pub fn parts(role: Role, parts: Vec<ContentPart>) -> Self {
        LlmMessage {
            role,
            content: MessageContent::Parts(parts),
            tool_calls: Vec::new(),
            tool_call_id: None,
            is_error: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    /// JSON Schema. Each dialect renames the key to whatever its vendor wants
    /// (`parameters` for OpenAI/Gemini, `input_schema` for Anthropic).
    pub parameters: Value,
}

impl ToolSpec {
    pub fn new(name: impl Into<String>, description: impl Into<String>, parameters: Value) -> Self {
        ToolSpec {
            name: name.into(),
            description: description.into(),
            parameters,
        }
    }

    /// A no-argument tool; the common shape for `list_dir` / `stage` /
    /// `world_status`.
    pub fn no_args(name: impl Into<String>, description: impl Into<String>) -> Self {
        let mut schema = serde_json::json!({ "type": "object", "properties": {} });
        if let Some(obj) = schema.as_object_mut() {
            obj.insert("required".to_string(), serde_json::json!([]));
        }
        ToolSpec::new(name, description, schema)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Usage {
    #[serde(default)]
    pub input_tokens: u32,
    #[serde(default)]
    pub output_tokens: u32,
    /// Prompt tokens served from the provider's prompt cache. Typically ~10% of
    /// the input rate - the single biggest cost lever in an agent loop, and
    /// previously not tracked at all.
    #[serde(default)]
    pub cached_input_tokens: u32,
    /// Output tokens spent on reasoning (billed as output, tracked separately
    /// so reasoning-heavy models can be reported honestly).
    #[serde(default)]
    pub reasoning_tokens: u32,
}

impl Usage {
    pub fn total_tokens(&self) -> u32 {
        self.input_tokens
            .saturating_add(self.output_tokens)
            .saturating_add(self.reasoning_tokens)
    }

    /// Input tokens that were *not* cache hits, i.e. the ones actually billed
    /// at the full input rate.
    pub fn billable_input_tokens(&self) -> u32 {
        self.input_tokens
            .saturating_sub(self.cached_input_tokens.min(self.input_tokens))
    }

    pub fn is_empty(&self) -> bool {
        *self == Usage::default()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FinishReason {
    #[default]
    Stop,
    ToolUse,
    Length,
    Refusal,
    ContentFilter,
    Error,
    Other(String),
}

impl FinishReason {
    /// OpenAI `finish_reason`.
    pub fn from_openai(s: &str) -> FinishReason {
        match s.trim() {
            "stop" | "end_turn" | "stop_sequence" => FinishReason::Stop,
            "tool_calls" | "function_call" | "tool_use" => FinishReason::ToolUse,
            "length" | "max_tokens" => FinishReason::Length,
            "content_filter" => FinishReason::ContentFilter,
            "refusal" => FinishReason::Refusal,
            "" => FinishReason::Stop,
            other => FinishReason::Other(other.to_string()),
        }
    }

    /// Anthropic `stop_reason`.
    pub fn from_anthropic(s: &str) -> FinishReason {
        match s.trim() {
            "end_turn" | "stop_sequence" => FinishReason::Stop,
            "tool_use" => FinishReason::ToolUse,
            "max_tokens" => FinishReason::Length,
            "refusal" => FinishReason::Refusal,
            "pause_turn" => FinishReason::Other("pause_turn".to_string()),
            "" => FinishReason::Stop,
            other => FinishReason::Other(other.to_string()),
        }
    }

    /// Gemini `finishReason` (SCREAMING_SNAKE_CASE, sometimes a comma list).
    pub fn from_gemini(s: &str) -> FinishReason {
        let s = s.trim();
        if s.contains("SAFETY") || s.contains("PROHIBITED_CONTENT") || s.contains("BLOCKLIST") {
            return FinishReason::ContentFilter;
        }
        if s.contains("MAX_TOKENS") {
            return FinishReason::Length;
        }
        if s.contains("MALFORMED_FUNCTION_CALL") {
            return FinishReason::Refusal;
        }
        if s.is_empty() || s == "STOP" || s == "FINISH_REASON_UNSPECIFIED" {
            return FinishReason::Stop;
        }
        FinishReason::Other(s.to_string())
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LlmRequest {
    pub model: String,
    /// System prompt. Kept out of `messages` so every dialect can place it
    /// correctly (`system` message for OpenAI, top-level `system` for
    /// Anthropic, `systemInstruction` for Gemini).
    pub system: String,
    pub messages: Vec<LlmMessage>,
    pub tools: Vec<ToolSpec>,
    pub max_output_tokens: Option<u32>,
    pub temperature: Option<f32>,
    pub thinking: Option<ThinkingMode>,
    pub stop: Vec<String>,
    pub stream: bool,
    pub timeout_ms: Option<u64>,
    /// Merged verbatim into the request body *last*, so callers can inject
    /// vendor parameters without a dialect change (and so they can override
    /// anything a dialect guessed).
    pub extra: Value,
}

impl LlmRequest {
    pub fn new(model: impl Into<String>, prompt: impl Into<String>) -> Self {
        LlmRequest {
            model: model.into(),
            messages: vec![LlmMessage::user(prompt)],
            ..Default::default()
        }
    }

    pub fn with_system(mut self, system: impl Into<String>) -> Self {
        self.system = system.into();
        self
    }

    pub fn with_messages(mut self, messages: Vec<LlmMessage>) -> Self {
        self.messages = messages;
        self
    }

    pub fn with_tools(mut self, tools: Vec<ToolSpec>) -> Self {
        self.tools = tools;
        self
    }

    pub fn with_max_output_tokens(mut self, max: u32) -> Self {
        self.max_output_tokens = Some(max);
        self
    }

    pub fn with_temperature(mut self, t: f32) -> Self {
        self.temperature = Some(t);
        self
    }

    pub fn with_thinking(mut self, thinking: ThinkingMode) -> Self {
        self.thinking = Some(thinking);
        self
    }

    pub fn with_stream(mut self, stream: bool) -> Self {
        self.stream = stream;
        self
    }

    pub fn with_extra(mut self, extra: Value) -> Self {
        self.extra = extra;
        self
    }

    /// Same request with streaming forced on/off. `Client` uses this to fall
    /// back to a single request for dialects that cannot stream, instead of
    /// fake-chunking a completed response.
    pub fn with_stream_flag(&self, stream: bool) -> LlmRequest {
        let mut clone = self.clone();
        clone.stream = stream;
        clone
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LlmResponse {
    pub text: String,
    /// Chain-of-thought / extended thinking, when the provider exposes it.
    /// Must be echoed back on a tool-call turn for several vendors.
    pub reasoning: Option<String>,
    /// Exact provider `reasoning_details` JSON (opaque, provider-owned
    /// objects). Never rebuilt from text and never rendered: it is replayed
    /// verbatim to the provider that produced it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_details: Option<Value>,
    pub tool_calls: Vec<ToolCall>,
    pub usage: Usage,
    pub finish_reason: FinishReason,
    /// The provider's response body (or last streamed chunk). Kept for
    /// debugging and for callers that need vendor-only fields; never
    /// contains the API key.
    pub raw: Value,
}

impl Default for LlmResponse {
    fn default() -> Self {
        LlmResponse {
            text: String::new(),
            reasoning: None,
            reasoning_details: None,
            tool_calls: Vec::new(),
            usage: Usage::default(),
            finish_reason: FinishReason::Stop,
            raw: Value::Null,
        }
    }
}

impl LlmResponse {
    /// True when the model stopped to call tools (so the caller should run
    /// them and go around again).
    pub fn wants_tool_calls(&self) -> bool {
        !self.tool_calls.is_empty() || self.finish_reason == FinishReason::ToolUse
    }

    pub fn into_events(self) -> Vec<LlmEvent> {
        let mut out = Vec::new();
        if let Some(r) = self.reasoning {
            out.push(LlmEvent::ReasoningDelta(r));
        }
        if !self.text.is_empty() {
            out.push(LlmEvent::TextDelta(self.text.clone()));
        }
        for (i, tc) in self.tool_calls.iter().enumerate() {
            out.push(LlmEvent::ToolCallDelta {
                index: i,
                id: tc.id.clone(),
                name: tc.name.clone(),
                arguments_fragment: tc.arguments.to_string(),
            });
        }
        // A non-streaming response is already complete, so every call is
        // ready at once. Callers that buffer a stream get the same hook
        // signal the SSE path produces mid-turn.
        for tc in &self.tool_calls {
            out.push(LlmEvent::ToolCallReady(tc.clone()));
        }
        if !self.usage.is_empty() {
            out.push(LlmEvent::Usage(self.usage));
        }
        out.push(LlmEvent::Done(self.finish_reason));
        out
    }

    /// Fold an event sequence back into a response. Used by tests and by
    /// callers that buffer a stream instead of rendering it.
    pub fn from_events(events: Vec<LlmEvent>) -> LlmResponse {
        let mut text = String::new();
        let mut reasoning = String::new();
        let mut usage = Usage::default();
        let mut finish_reason = FinishReason::Stop;
        let mut stream_error: Option<String> = None;
        // Keyed by the emission index so parallel calls do not merge.
        let mut tools: Vec<(usize, ToolCallFrag)> = Vec::new();

        for ev in events {
            match ev {
                LlmEvent::TextDelta(t) => text.push_str(&t),
                LlmEvent::ReasoningDelta(t) => reasoning.push_str(&t),
                LlmEvent::ToolCallDelta {
                    index,
                    id,
                    name,
                    arguments_fragment,
                } => match tools.iter_mut().find(|(i, _)| *i == index) {
                    Some((_, tc)) => {
                        tc.arguments_raw.push_str(&arguments_fragment);
                    }
                    None => {
                        tools.push((
                            index,
                            ToolCallFrag {
                                id,
                                name,
                                arguments_raw: arguments_fragment,
                            },
                        ));
                    }
                },
                LlmEvent::Usage(u) => usage = u,
                LlmEvent::Done(fr) => finish_reason = fr,
                // Readiness is a notification, not accumulation: the matching
                // `ToolCallDelta` fragments already rebuilt the call above.
                LlmEvent::ToolCallReady(_) => {}
                LlmEvent::Error(e) => {
                    finish_reason = FinishReason::Error;
                    stream_error = Some(e);
                }
            }
        }

        tools.sort_by_key(|(i, _)| *i);
        let tool_calls = tools
            .into_iter()
            .map(|(_, tc)| ToolCall {
                id: tc.id,
                name: tc.name,
                arguments: parse_arguments(&tc.arguments_raw),
            })
            .collect();

        let raw = match stream_error {
            Some(msg) => serde_json::json!({ "stream_error": msg }),
            None => Value::Null,
        };

        LlmResponse {
            text,
            reasoning: if reasoning.trim().is_empty() {
                None
            } else {
                Some(reasoning)
            },
            // Detail entries are not events: they are accumulated by the
            // dialect's stream state and only ever read from the final
            // response, never rendered.
            reasoning_details: None,
            tool_calls,
            usage,
            finish_reason,
            raw,
        }
    }
}

struct ToolCallFrag {
    id: String,
    name: String,
    arguments_raw: String,
}

/// Parse accumulated tool-argument fragments. Providers stream JSON in
/// fragments, so the buffer is frequently truncated; an empty object is
/// correct (and matches the old behaviour) and a raw string is kept only when
/// there is nothing better to do.
pub(crate) fn parse_arguments(raw: &str) -> Value {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Value::Object(serde_json::Map::new());
    }
    match serde_json::from_str::<Value>(trimmed) {
        Ok(v) => v,
        Err(_) => Value::String(raw.to_string()),
    }
}

/// One item in a streaming turn. This is the only type a streaming consumer
/// has to handle.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind", content = "payload")]
pub enum LlmEvent {
    TextDelta(String),
    ReasoningDelta(String),
    ToolCallDelta {
        /// Stable across fragments of the same call (OpenAI `index`,
        /// Anthropic content-block index, Gemini emission order).
        index: usize,
        id: String,
        name: String,
        /// JSON fragment; concatenate per `index` then parse.
        arguments_fragment: String,
    },
    /// A tool call whose arguments are complete, emitted as early as the
    /// provider stream allows instead of at the end of the turn. Purely
    /// informational: [`LlmEvent::ToolCallDelta`] remains the accumulator, so
    /// folding a stream back into an [`LlmResponse`] ignores this variant and
    /// the call is never counted twice.
    ToolCallReady(ToolCall),
    Usage(Usage),
    Done(FinishReason),
    Error(String),
}

/// Per-call provider settings. The API key is supplied by the *caller* - this
/// module never reads a keyring, file, or store. That is the whole credential
/// boundary: the caller decides which key belongs to which provider.
pub struct ProviderConfig {
    /// Catalog provider id (`anthropic`, `ollama`, …).
    pub id: String,
    /// Overrides the catalog base URL when set.
    pub base_url: Option<String>,
    /// Caller-resolved credential. Omitted for local providers.
    pub api_key: Option<String>,
    /// Extra headers (Azure `api-version`, proxy headers, betas).
    pub headers: Vec<(String, String)>,
    /// Overrides the dialect's own auth style. Needed because the OpenAI
    /// dialect serves Azure/Foundry, which want `api-key` rather than
    /// `Authorization: Bearer`.
    pub auth: Option<AuthStyle>,
    /// Merged verbatim into the request body after the dialect builds it.
    pub extra: Value,
}

impl ProviderConfig {
    pub fn new(id: impl Into<String>) -> Self {
        ProviderConfig {
            id: id.into(),
            base_url: None,
            api_key: None,
            headers: Vec::new(),
            auth: None,
            extra: Value::Null,
        }
    }

    pub fn with_key(mut self, key: Option<String>) -> Self {
        self.api_key = key;
        self
    }

    pub fn with_base_url(mut self, url: impl Into<String>) -> Self {
        self.base_url = Some(url.into());
        self
    }

    pub fn with_header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }

    pub fn with_auth(mut self, auth: AuthStyle) -> Self {
        self.auth = Some(auth);
        self
    }
}

/// Manual `Debug` so a stray `{:?}` in a log statement can never print a
/// credential. Covered by a test.
impl fmt::Debug for ProviderConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProviderConfig")
            .field("id", &self.id)
            .field("base_url", &self.base_url)
            .field("api_key", &self.api_key.as_ref().map(|_| "***"))
            .field(
                "headers",
                &self
                    .headers
                    .iter()
                    .map(|(k, v)| {
                        (
                            k,
                            if super::error::is_sensitive_header(k) {
                                "***".to_string()
                            } else {
                                v.clone()
                            },
                        )
                    })
                    .collect::<Vec<_>>(),
            )
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usage_totals_and_billable_input() {
        let u = Usage {
            input_tokens: 100,
            output_tokens: 20,
            cached_input_tokens: 60,
            reasoning_tokens: 5,
        };
        assert_eq!(u.total_tokens(), 125);
        assert_eq!(u.billable_input_tokens(), 40);
    }

    #[test]
    fn from_events_folds_text_usage_and_parallel_tools() {
        let events = vec![
            LlmEvent::ReasoningDelta("think".to_string()),
            LlmEvent::TextDelta("hi ".to_string()),
            LlmEvent::TextDelta("there".to_string()),
            LlmEvent::ToolCallDelta {
                index: 0,
                id: "call_a".into(),
                name: "view_file".into(),
                arguments_fragment: "{\"path\":".into(),
            },
            LlmEvent::ToolCallDelta {
                index: 1,
                id: "call_b".into(),
                name: "list_dir".into(),
                arguments_fragment: "{\"path\":\"src\"}".into(),
            },
            LlmEvent::ToolCallDelta {
                index: 0,
                id: String::new(),
                name: String::new(),
                arguments_fragment: "\"a.rs\"}".into(),
            },
            LlmEvent::Usage(Usage {
                input_tokens: 9,
                output_tokens: 4,
                ..Default::default()
            }),
            LlmEvent::Done(FinishReason::ToolUse),
        ];
        let r = LlmResponse::from_events(events);
        assert_eq!(r.text, "hi there");
        assert_eq!(r.reasoning.as_deref(), Some("think"));
        assert_eq!(r.tool_calls.len(), 2);
        assert_eq!(r.tool_calls[0].id, "call_a");
        assert_eq!(
            r.tool_calls[0].arguments,
            serde_json::json!({"path": "a.rs"})
        );
        assert_eq!(r.tool_calls[1].name, "list_dir");
        assert_eq!(r.usage.input_tokens, 9);
        assert_eq!(r.finish_reason, FinishReason::ToolUse);
    }

    #[test]
    fn from_events_error_sets_finish_and_records_message() {
        let r = LlmResponse::from_events(vec![LlmEvent::Error("boom".into())]);
        assert_eq!(r.finish_reason, FinishReason::Error);
        assert_eq!(r.raw["stream_error"], "boom");
    }

    #[test]
    fn tool_call_ready_uses_the_shared_serde_shape_and_is_ignored_when_folding() {
        let call = ToolCall::new("call_1", "view_file", serde_json::json!({"path": "a.rs"}));
        let event = LlmEvent::ToolCallReady(call.clone());
        let wire = serde_json::to_value(&event).unwrap();
        assert_eq!(wire["kind"], "tool_call_ready");
        assert_eq!(wire["payload"]["name"], "view_file");
        assert_eq!(wire["payload"]["arguments"]["path"], "a.rs");

        // Folding must count the call exactly once: the delta accumulates,
        // the ready event only notifies.
        let resp = LlmResponse::from_events(vec![
            LlmEvent::ToolCallDelta {
                index: 0,
                id: "call_1".into(),
                name: "view_file".into(),
                arguments_fragment: "{\"path\":\"a.rs\"}".into(),
            },
            event,
            LlmEvent::Done(FinishReason::ToolUse),
        ]);
        assert_eq!(resp.tool_calls, vec![call]);
    }

    #[test]
    fn provider_config_debug_hides_key() {
        let cfg = ProviderConfig::new("openai").with_key(Some("sk-secret".into()));
        let dbg = format!("{cfg:?}");
        assert!(!dbg.contains("sk-secret"), "{dbg}");
        assert!(dbg.contains("\"***\""));
    }

    #[test]
    fn finish_reason_parsers() {
        assert_eq!(
            FinishReason::from_openai("tool_calls"),
            FinishReason::ToolUse
        );
        assert_eq!(
            FinishReason::from_anthropic("max_tokens"),
            FinishReason::Length
        );
        assert_eq!(
            FinishReason::from_gemini("SAFETY"),
            FinishReason::ContentFilter
        );
        assert_eq!(
            FinishReason::from_gemini("MAX_TOKENS"),
            FinishReason::Length
        );
        assert_eq!(FinishReason::from_gemini("STOP"), FinishReason::Stop);
    }

    #[test]
    fn message_content_text_concat() {
        let c = MessageContent::Parts(vec![
            ContentPart::Text("a".into()),
            ContentPart::Text("b".into()),
            ContentPart::ToolResult {
                tool_call_id: "t1".into(),
                content: "r".into(),
                is_error: false,
            },
        ]);
        assert_eq!(c.text(), "a\nb");
        assert_eq!(c.tool_result_ids(), vec!["t1".to_string()]);
    }
}
