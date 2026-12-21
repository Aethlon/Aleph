//! Bridges the harness's existing turn types onto the provider-agnostic
//! client in this module.
//!
//! Why this exists: `agent/run_loop.rs` speaks `TurnCallArgs` / `TurnResult`
//! (`swarm/llm.rs`), which is a *harness* protocol — `explanation`, `done`,
//! tool calls, usage. The provider layer speaks `LlmRequest` / `LlmResponse`,
//! which is a *wire* protocol. Rather than rewrite the run loop's control flow
//! to learn a new shape, this module translates at the boundary.
//!
//! What the harness gains by going through here:
//!
//! * all 26 catalogued providers, including the local ones (Ollama, LM
//!   Studio, llama.cpp) that used to collapse into `custom`;
//! * the real provider id reaches the wire instead of being re-guessed from a
//!   URL substring at every call site;
//! * `TurnResult` gains per-model pricing downstream, because `Usage` carries
//!   cached-input and reasoning token counts the old shape discarded.
//!
//! What it deliberately does not change: the history format. The run loop
//! stores tool results as `"Tool <name> result:\n…"` text with an optional
//! `tool_call_id`, so the shared conversion in [`super::history`] reconstructs
//! native tool round-trips from it exactly once for every dialect and every
//! transport (this adapter and the legacy `swarm::llm` builders).

use super::error::LlmError;
use super::types::{
    ContentPart, FinishReason, ImageInput, ImageSource, LlmEvent, LlmMessage, LlmRequest,
    LlmResponse, MessageContent, Role, ToolCall, ToolSpec, Usage,
};
use super::Client;
use crate::swarm::llm::{FindingPayload, ToolCallPayload, TurnResult, TurnToolHooks, UsagePayload};
use serde_json::Value;

/// Build an `LlmRequest` from the harness's turn arguments.
///
/// `history` is converted by [`super::history`]: tool calls, their results,
/// ids and reasoning metadata are reconstructed once, so this adapter and the
/// legacy `swarm::llm` builders share the same message semantics.
#[allow(clippy::too_many_arguments)]
pub fn build_request(
    model: &str,
    system_prompt: &str,
    history: &[Value],
    prompt: &str,
    max_tokens: Option<u32>,
    temperature: Option<f64>,
    thinking: Option<&serde_json::Map<String, Value>>,
    tools: Option<&[Value]>,
) -> LlmRequest {
    build_request_with_images(
        model,
        system_prompt,
        history,
        prompt,
        max_tokens,
        temperature,
        thinking,
        tools,
        &[],
    )
}

/// Like [`build_request`], but the final user turn carries images.
///
/// The harness passes validated, base64-encoded images from
/// `agent::attachments`; each dialect turns them into its own vision shape
/// (OpenAI `image_url`, Anthropic base64 `image` blocks, Gemini `inlineData`).
#[allow(clippy::too_many_arguments)]
pub fn build_request_with_images(
    model: &str,
    system_prompt: &str,
    history: &[Value],
    prompt: &str,
    max_tokens: Option<u32>,
    temperature: Option<f64>,
    thinking: Option<&serde_json::Map<String, Value>>,
    tools: Option<&[Value]>,
    images: &[ImageInput],
) -> LlmRequest {
    let mut messages: Vec<LlmMessage> = super::history::messages_from_history(history);

    if !images.is_empty() {
        let mut parts = Vec::with_capacity(images.len() + 1);
        if !prompt.is_empty() {
            parts.push(ContentPart::Text(prompt.to_string()));
        }
        for image in images {
            parts.push(ContentPart::Image {
                media_type: image.media_type.clone(),
                data: image.data.clone(),
                source: ImageSource::Base64,
            });
        }
        // When the caller already appended the user prompt into `history` and
        // passed an empty trailing `prompt`, merge vision images directly onto
        // that last plain User message instead of adding an extra empty user
        // turn. Tool-result messages are Role::Tool (or carry tool_call_id) and
        // must not receive the user's image blocks.
        if prompt.is_empty() {
            if let Some(last_msg) = messages
                .iter_mut()
                .rev()
                .find(|m| m.role == Role::User && m.tool_call_id.is_none())
            {
                let existing = match &last_msg.content {
                    MessageContent::Text(t) if !t.is_empty() => vec![ContentPart::Text(t.clone())],
                    MessageContent::Parts(existing_parts) => existing_parts.clone(),
                    _ => Vec::new(),
                };
                let mut combined = existing;
                combined.extend(parts);
                last_msg.content = MessageContent::Parts(combined);
            } else {
                messages.push(LlmMessage::parts(Role::User, parts));
            }
        } else {
            messages.push(LlmMessage::parts(Role::User, parts));
        }
    } else if !prompt.is_empty() {
        messages.push(LlmMessage::user(prompt));
    }

    LlmRequest {
        model: model.to_string(),
        system: system_prompt.to_string(),
        messages,
        tools: tools.map(to_tool_specs).unwrap_or_default(),
        max_output_tokens: max_tokens,
        temperature: temperature.map(|t| t as f32),
        thinking: None,
        stop: Vec::new(),
        stream: false,
        timeout_ms: None,
        // The harness builds provider-native thinking params with
        // `provider_models::thinking_to_params`; pass them through untouched
        // rather than re-deriving them here.
        extra: match thinking {
            Some(map) if !map.is_empty() => Value::Object(map.clone()),
            _ => Value::Object(serde_json::Map::new()),
        },
    }
}

/// Convert the harness's tool schema shape into `ToolSpec`.
///
/// The harness publishes `{"name", "description", "input_schema"}`; MCP
/// servers send `inputSchema`. Both are accepted, and a schema-less tool gets
/// an empty object rather than being dropped — a tool with no declared
/// parameters is still callable.
fn to_tool_specs(tools: &[Value]) -> Vec<ToolSpec> {
    tools
        .iter()
        .filter_map(|t| {
            let name = t.get("name")?.as_str()?.to_string();
            if name.is_empty() {
                return None;
            }
            Some(ToolSpec {
                description: t
                    .get("description")
                    .and_then(|d| d.as_str())
                    .unwrap_or("")
                    .to_string(),
                parameters: t
                    .get("input_schema")
                    .or_else(|| t.get("inputSchema"))
                    .or_else(|| t.get("parameters"))
                    .cloned()
                    .unwrap_or_else(|| serde_json::json!({ "type": "object" })),
                name,
            })
        })
        .collect()
}

fn strip_code_fences(text: &str) -> &str {
    let trimmed = text.trim();
    if let Some(after_first_line) = trimmed
        .strip_prefix("```json")
        .or_else(|| trimmed.strip_prefix("```"))
        .and_then(|rest| rest.find('\n').map(|i| &rest[i + 1..]))
    {
        after_first_line
            .trim_end()
            .strip_suffix("```")
            .unwrap_or(after_first_line)
            .trim()
    } else {
        trimmed
    }
}

/// The prompt asks for a JSON envelope (`explanation`, `summary`, `findings`,
/// `done`). Providers with native tool calls put that envelope in the text of
/// the final turn; without unwrapping it the UI shows raw JSON and
/// `last_summary` becomes an escaped blob.
fn parse_json_object(text: &str) -> Option<Value> {
    let candidate = strip_code_fences(text);
    let start = candidate.find('{')?;
    let end = candidate.rfind('}')?;
    if end <= start {
        return None;
    }
    let value: Value = serde_json::from_str(&candidate[start..=end]).ok()?;
    value.is_object().then_some(value)
}

/// Every top-level JSON object in a text block, in order.
///
/// Providers occasionally concatenate a `{"tool_call": ...}` envelope with a
/// bare `{"id":..., "name":..., "arguments":...}` call and no separator. A
/// single `from_str` rejects that, which used to look like an ordinary final
/// answer and silently ended the run before the tools ran.
fn parse_json_objects(text: &str) -> Vec<Value> {
    let candidate = strip_code_fences(text);
    let mut out = Vec::new();
    for value in serde_json::Deserializer::from_str(candidate).into_iter::<Value>() {
        match value {
            Ok(value) if value.is_object() => out.push(value),
            Ok(_) => {}
            // Prose before the JSON (or a malformed tail) stops the stream;
            // the brace-slice fallback below still handles one embedded object.
            Err(_) => break,
        }
    }
    if out.is_empty() {
        if let Some(value) = parse_json_object(candidate) {
            out.push(value);
        }
    }
    out
}

fn has_envelope_key(value: &Value) -> bool {
    ["explanation", "summary", "findings", "tool_call", "done"]
        .iter()
        .any(|key| value.get(*key).is_some())
}

fn tool_call_payload(value: &Value) -> Option<ToolCallPayload> {
    let object = value.as_object()?;
    let name = object.get("name")?.as_str()?.trim();
    if name.is_empty() {
        return None;
    }
    let arguments = object
        .get("arguments")
        .or_else(|| object.get("input"))
        .or_else(|| object.get("parameters"))
        .cloned()
        .unwrap_or_else(|| serde_json::json!({}));
    Some(ToolCallPayload {
        id: object
            .get("id")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        name: name.to_string(),
        arguments,
    })
}

fn parse_findings(value: Option<&Value>) -> Vec<FindingPayload> {
    let Some(items) = value.and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            if let Some(text) = item.as_str() {
                return Some(FindingPayload {
                    finding_type: None,
                    description: text.to_string(),
                    file: None,
                    details: None,
                });
            }
            let object = item.as_object()?;
            Some(FindingPayload {
                finding_type: object
                    .get("type")
                    .and_then(|v| v.as_str())
                    .map(str::to_string),
                description: object
                    .get("description")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_string(),
                file: object
                    .get("file")
                    .and_then(|v| v.as_str())
                    .map(str::to_string),
                details: object
                    .get("details")
                    .and_then(|v| v.as_str())
                    .map(str::to_string),
            })
        })
        .collect()
}

/// Fold a provider response back into the harness's `TurnResult`.
///
/// `done` is derived from the finish reason rather than trusted from the
/// provider: a turn is done when the model stopped asking for tools, and
/// `FinishReason::ToolUse` is the only case where it is not.
pub fn to_turn_result(resp: &LlmResponse) -> TurnResult {
    let mut tool_calls: Vec<ToolCallPayload> = resp
        .tool_calls
        .iter()
        .map(|tc: &ToolCall| ToolCallPayload {
            id: Some(tc.id.clone()).filter(|s| !s.is_empty()),
            name: tc.name.clone(),
            arguments: tc.arguments.clone(),
        })
        .collect();

    let objects = parse_json_objects(&resp.text);
    let envelope = objects.iter().find(|value| has_envelope_key(value));

    // Some providers occasionally return tool calls as text instead of a
    // native `tool_calls` block, and may concatenate several JSON objects with
    // no separator. Recover every call before deciding the turn is done.
    if tool_calls.is_empty() {
        let mut recovered: Vec<ToolCallPayload> = Vec::new();
        for object in &objects {
            if let Some(call) = object.get("tool_call").and_then(tool_call_payload) {
                recovered.push(call);
            }
            if let Some(calls) = object.get("tool_calls").and_then(Value::as_array) {
                for call in calls {
                    if let Some(call) = tool_call_payload(call) {
                        recovered.push(call);
                    }
                }
            }
            if object.get("name").is_some() {
                if let Some(call) = tool_call_payload(object) {
                    recovered.push(call);
                }
            }
        }
        let mut seen = std::collections::HashSet::new();
        for call in recovered {
            let key = format!(
                "{}|{}|{}",
                call.name,
                call.arguments,
                call.id.clone().unwrap_or_default()
            );
            if seen.insert(key) {
                tool_calls.push(call);
            }
        }
    }

    // A truncated/concatenated tool envelope that the parser cannot recover must
    // not be accepted as a final answer: the run would end with the tool never
    // executed and no result for the model. Similarly, `FinishReason::Length`
    // (truncated output) or a thinking-only turn with empty explanation and no
    // tool calls must continue rather than exiting silently.
    let unparsed_tool_text = tool_calls.is_empty()
        && resp.text.trim_start().starts_with('{')
        && resp.text.contains("\"tool_call\"");

    let explanation = envelope
        .and_then(|e| e.get("explanation"))
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .unwrap_or_else(|| resp.text.clone());
    let summary = envelope
        .and_then(|e| e.get("summary"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string);
    let findings = parse_findings(envelope.and_then(|e| e.get("findings")));
    let has_visible_output = !explanation.trim().is_empty() || summary.is_some();
    let done = (matches!(resp.finish_reason, FinishReason::Stop)
        || matches!(resp.finish_reason, FinishReason::Refusal))
        && tool_calls.is_empty()
        && !unparsed_tool_text
        && has_visible_output;

    TurnResult {
        explanation,
        tool_calls,
        done,
        summary,
        findings,
        usage: Some(to_usage_payload(&resp.usage)),
        reasoning_content: resp.reasoning.clone().filter(|r| !r.trim().is_empty()),
        sources: crate::swarm::llm::extract_sources(&resp.raw),
        truncated: matches!(resp.finish_reason, FinishReason::Length),
    }
}

fn to_usage_payload(u: &Usage) -> UsagePayload {
    UsagePayload {
        prompt_tokens: u.input_tokens as u64,
        completion_tokens: u.output_tokens as u64,
        // Cached input is still input the provider counted. Keeping it as a
        // separate field lets the harness report the cache hit rate without
        // changing the total the vendor billed.
        total_tokens: (u.input_tokens + u.output_tokens) as u64,
        cached_tokens: u.cached_input_tokens as u64,
    }
}

/// Bridge a `LlmEvent` onto the harness's text/reasoning delta hooks.
///
/// Text and reasoning fragments stream as they arrive. Tool readiness is
/// delivered through [`forward_event_with_tool_hooks`]; this entry point keeps
/// its original signature because the agent run loop calls it directly for
/// the live text hooks.
pub fn forward_event(event: &LlmEvent, hooks: &crate::swarm::llm::TurnStreamHooks) {
    forward_event_with_tool_hooks(event, hooks, None);
}

/// As [`forward_event`], plus the early tool-call readiness hook.
///
/// A [`LlmEvent::ToolCallReady`] is converted to the harness's
/// [`ToolCallPayload`] and handed to [`TurnToolHooks::on_tool_call`]. The
/// dialects emit that event exactly once per call when its arguments are
/// complete, so the hook fires exactly once per call. Usage, fragments, `Done`
/// and `Error` are accumulated into the final `TurnResult` by the client;
/// none of the hooks see them.
pub fn forward_event_with_tool_hooks(
    event: &LlmEvent,
    hooks: &crate::swarm::llm::TurnStreamHooks,
    tool_hooks: Option<&TurnToolHooks>,
) {
    match event {
        LlmEvent::TextDelta(chunk) => {
            if let Some(cb) = &hooks.on_text_delta {
                cb(chunk);
            }
        }
        LlmEvent::ReasoningDelta(chunk) => {
            if let Some(cb) = &hooks.on_reasoning_delta {
                cb(chunk);
            }
        }
        LlmEvent::ToolCallReady(call) => {
            if let Some(cb) = tool_hooks.and_then(|h| h.on_tool_call.as_ref()) {
                cb(&ToolCallPayload {
                    id: Some(call.id.clone()).filter(|s| !s.is_empty()),
                    name: call.name.clone(),
                    arguments: call.arguments.clone(),
                });
            }
        }
        // Usage, tool-call fragments and Done are accumulated into the final
        // `TurnResult` by the client; the hooks only stream text + readiness.
        _ => {}
    }
}

/// One harness turn through the provider-agnostic client.
///
/// `provider_id` should be the catalog id the caller already resolved — passing
/// it explicitly is the whole point, because URL sniffing is what made Ollama
/// and OpenRouter undetectable before.
#[allow(clippy::too_many_arguments)]
pub async fn turn_call(
    client: &Client,
    provider_id: &str,
    api_key: Option<&str>,
    model: &str,
    system_prompt: &str,
    history: &[Value],
    prompt: &str,
    max_tokens: Option<u32>,
    temperature: Option<f64>,
    thinking: Option<&serde_json::Map<String, Value>>,
    tools: Option<&[Value]>,
    hooks: Option<&crate::swarm::llm::TurnStreamHooks>,
) -> Result<TurnResult, String> {
    turn_call_with_tool_hooks(
        client,
        provider_id,
        api_key,
        model,
        system_prompt,
        history,
        prompt,
        max_tokens,
        temperature,
        thinking,
        tools,
        hooks,
        None,
    )
    .await
}

/// One native-provider turn, in one struct.
///
/// The legacy client has a long argument list (history, images, thinking,
/// tools, hooks, headers); grouping them keeps the entry point readable and
/// lets callers that do not use a field leave it at its empty default.
pub struct NativeTurn<'a> {
    pub client: &'a Client,
    pub provider_id: &'a str,
    pub api_key: Option<&'a str>,
    pub model: &'a str,
    pub system_prompt: &'a str,
    pub history: &'a [Value],
    pub prompt: &'a str,
    pub max_tokens: Option<u32>,
    pub temperature: Option<f64>,
    pub thinking: Option<&'a serde_json::Map<String, Value>>,
    pub tools: Option<&'a [Value]>,
    pub images: &'a [ImageInput],
    pub hooks: Option<&'a crate::swarm::llm::TurnStreamHooks>,
    pub tool_hooks: Option<&'a TurnToolHooks>,
    pub extra_headers: &'a [(String, String)],
    /// Stream even without hooks (the caller explicitly asked for SSE).
    pub force_stream: bool,
}

/// Run one turn through the provider-agnostic client.
///
/// Readiness is only observable through the streaming path, so a tool hook or
/// `force_stream` streams even when no text hooks were supplied. The returned
/// [`TurnResult`] is unchanged either way.
pub async fn turn_call_native(turn: NativeTurn<'_>) -> Result<TurnResult, String> {
    let req = build_request_with_images(
        turn.model,
        turn.system_prompt,
        turn.history,
        turn.prompt,
        turn.max_tokens,
        turn.temperature,
        turn.thinking,
        turn.tools,
        turn.images,
    );

    let streaming = turn.force_stream || turn.hooks.is_some() || turn.tool_hooks.is_some();
    let resp = if streaming {
        let text_hooks = turn.hooks.cloned().unwrap_or_default();
        let mut on_event =
            |event: LlmEvent| forward_event_with_tool_hooks(&event, &text_hooks, turn.tool_hooks);
        turn.client
            .stream_with_headers(
                &req,
                turn.provider_id,
                turn.api_key,
                turn.extra_headers,
                &mut on_event,
            )
            .await
    } else {
        turn.client
            .generate_with_headers(&req, turn.provider_id, turn.api_key, turn.extra_headers)
            .await
    }
    .map_err(|e: LlmError| e.to_string())?;

    Ok(to_turn_result(&resp))
}

/// As [`turn_call`], with the early tool-call readiness hook.
#[allow(clippy::too_many_arguments)]
pub async fn turn_call_with_tool_hooks(
    client: &Client,
    provider_id: &str,
    api_key: Option<&str>,
    model: &str,
    system_prompt: &str,
    history: &[Value],
    prompt: &str,
    max_tokens: Option<u32>,
    temperature: Option<f64>,
    thinking: Option<&serde_json::Map<String, Value>>,
    tools: Option<&[Value]>,
    hooks: Option<&crate::swarm::llm::TurnStreamHooks>,
    tool_hooks: Option<&TurnToolHooks>,
) -> Result<TurnResult, String> {
    turn_call_native(NativeTurn {
        client,
        provider_id,
        api_key,
        model,
        system_prompt,
        history,
        prompt,
        max_tokens,
        temperature,
        thinking,
        tools,
        images: &[],
        hooks,
        tool_hooks,
        extra_headers: &[],
        force_stream: false,
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn history_becomes_messages_and_prompt_is_last() {
        let history = vec![
            json!({ "role": "user", "content": "first" }),
            json!({ "role": "assistant", "content": "second" }),
            json!({ "role": "user", "content": "third" }),
        ];
        let req = build_request("m", "sys", &history, "now", None, None, None, None);
        assert_eq!(req.messages.len(), 4);
        assert_eq!(req.system, "sys");
        assert_eq!(req.messages[0].role, Role::User);
        assert_eq!(req.messages[1].role, Role::Assistant);
        // The prompt is always the final user turn.
        assert_eq!(req.messages[3].role, Role::User);
    }

    #[test]
    fn images_turn_the_prompt_into_a_parts_message() {
        let images = vec![ImageInput {
            media_type: "image/png".to_string(),
            data: "AAAA".to_string(),
        }];
        let req = build_request_with_images("m", "", &[], "look", None, None, None, None, &images);
        assert_eq!(req.messages.len(), 1);
        let MessageContent::Parts(parts) = &req.messages[0].content else {
            panic!("an image turn must be a parts message");
        };
        assert!(matches!(&parts[0], ContentPart::Text(text) if text == "look"));
        assert!(matches!(
            &parts[1],
            ContentPart::Image { media_type, data, source }
                if media_type == "image/png" && data == "AAAA" && *source == ImageSource::Base64
        ));
    }

    #[test]
    fn empty_history_entries_are_dropped() {
        // A tool result with no text should not become an empty user turn —
        // several providers reject empty content.
        let history = vec![json!({ "role": "user", "content": "" }), json!({})];
        let req = build_request("m", "", &history, "hi", None, None, None, None);
        assert_eq!(req.messages.len(), 1);
        assert_eq!(req.messages[0].role, Role::User);
    }

    #[test]
    fn tool_schemas_accept_both_dialects() {
        let tools = vec![
            json!({ "name": "a", "description": "A", "input_schema": { "type": "object" } }),
            json!({ "name": "b", "inputSchema": { "type": "object", "x": 1 } }),
            json!({ "name": "c" }),
            json!({ "description": "no name" }),
        ];
        let specs = to_tool_specs(&tools);
        // The unnamed one is dropped; the nameless-schema one survives.
        assert_eq!(specs.len(), 3);
        assert_eq!(specs[0].parameters["type"], "object");
        assert_eq!(specs[1].parameters["x"], 1);
        assert_eq!(specs[2].parameters["type"], "object");
    }

    #[test]
    fn finish_reason_drives_done_not_the_tool_list() {
        let resp = LlmResponse {
            text: "hi".into(),
            finish_reason: FinishReason::Stop,
            ..Default::default()
        };
        assert!(to_turn_result(&resp).done);

        let resp = LlmResponse {
            text: String::new(),
            finish_reason: FinishReason::ToolUse,
            tool_calls: vec![ToolCall {
                id: "1".into(),
                name: "view_file".into(),
                arguments: json!({}),
            }],
            ..Default::default()
        };
        let turn = to_turn_result(&resp);
        assert!(!turn.done, "a turn calling a tool is not done");
        assert_eq!(turn.tool_calls.len(), 1);
        assert_eq!(turn.tool_calls[0].id.as_deref(), Some("1"));

        // Some providers report `stop` on a turn that also carries tool calls.
        // The tools still have to run before the session can finish.
        let resp = LlmResponse {
            text: String::new(),
            finish_reason: FinishReason::Stop,
            tool_calls: vec![ToolCall {
                id: "2".into(),
                name: "run_command".into(),
                arguments: json!({}),
            }],
            ..Default::default()
        };
        assert!(!to_turn_result(&resp).done);
    }

    #[test]
    fn a_json_envelope_is_unwrapped_into_explanation_summary_and_findings() {
        let resp = LlmResponse {
            text: "```json\n{\n  \"explanation\": \"Fixed the bug.\",\n  \"summary\": \"One-line fix.\",\n  \"findings\": [\"calc.py used subtraction\", {\"description\": \"tests pass\", \"file\": \"calc.py\"}],\n  \"done\": true\n}\n```"
                .into(),
            finish_reason: FinishReason::Stop,
            ..Default::default()
        };
        let turn = to_turn_result(&resp);
        assert_eq!(turn.explanation, "Fixed the bug.");
        assert_eq!(turn.summary.as_deref(), Some("One-line fix."));
        assert_eq!(turn.findings.len(), 2);
        assert_eq!(turn.findings[0].description, "calc.py used subtraction");
        assert_eq!(turn.findings[1].file.as_deref(), Some("calc.py"));
        assert!(turn.done);
    }

    #[test]
    fn concatenated_text_tool_calls_are_all_recovered() {
        // The real failure mode: one envelope with a tool_call, immediately
        // followed by a bare call object, with no separator and no native
        // tool_calls. Missing either one silently skipped the write.
        let resp = LlmResponse {
            text: concat!(
                r#"{"explanation":"write both","tool_call":{"name":"write_to_file","arguments":{"path":"a.py"}}}"#,
                r#"{"id":"call_2","name":"write_to_file","arguments":{"path":"b.py"}}"#
            )
            .into(),
            finish_reason: FinishReason::Stop,
            ..Default::default()
        };
        let turn = to_turn_result(&resp);
        assert!(!turn.done, "text-form tool calls must run before finishing");
        assert_eq!(turn.tool_calls.len(), 2);
        assert_eq!(turn.tool_calls[0].name, "write_to_file");
        assert_eq!(turn.tool_calls[0].arguments["path"], "a.py");
        assert_eq!(turn.tool_calls[1].id.as_deref(), Some("call_2"));
        assert_eq!(turn.tool_calls[1].arguments["path"], "b.py");
        assert_eq!(turn.explanation, "write both");
    }

    #[test]
    fn a_broken_tool_envelope_does_not_finish_the_run() {
        let resp = LlmResponse {
            text: r#"{"tool_call":{"name":"write_to_file","arguments":{"path":"a.py"}"#.into(),
            finish_reason: FinishReason::Stop,
            ..Default::default()
        };
        let turn = to_turn_result(&resp);
        assert!(
            !turn.done,
            "a truncated tool envelope must continue, not end the session"
        );
        assert!(turn.tool_calls.is_empty());
    }

    #[test]
    fn ordinary_markdown_stays_the_explanation() {
        let resp = LlmResponse {
            text: "Here is the answer.\n\n- one\n- two".into(),
            finish_reason: FinishReason::Stop,
            ..Default::default()
        };
        let turn = to_turn_result(&resp);
        assert_eq!(turn.explanation, "Here is the answer.\n\n- one\n- two");
        assert!(turn.summary.is_none());
        assert!(turn.findings.is_empty());
    }

    #[test]
    fn a_tool_call_serialized_as_text_is_executed_not_finished() {
        let resp = LlmResponse {
            text: r#"{"id":"call_1","name":"stage","arguments":{"stage":"reflect"}}"#.into(),
            finish_reason: FinishReason::Stop,
            ..Default::default()
        };
        let turn = to_turn_result(&resp);
        assert!(
            !turn.done,
            "a text-form tool call must run before finishing"
        );
        assert_eq!(turn.tool_calls.len(), 1);
        assert_eq!(turn.tool_calls[0].name, "stage");
        assert_eq!(turn.tool_calls[0].arguments["stage"], "reflect");
    }

    #[test]
    fn a_prompt_envelope_tool_call_is_recovered() {
        let resp = LlmResponse {
            text: r#"{"explanation":"Checking the file.","tool_call":{"name":"view_file","arguments":{"path":"calc.py"}},"findings":[],"done":false}"#.into(),
            finish_reason: FinishReason::Stop,
            ..Default::default()
        };
        let turn = to_turn_result(&resp);
        assert_eq!(turn.explanation, "Checking the file.");
        assert!(!turn.done);
        assert_eq!(turn.tool_calls.len(), 1);
        assert_eq!(turn.tool_calls[0].name, "view_file");
    }

    #[test]
    fn usage_survives_the_translation() {
        let resp = LlmResponse {
            usage: Usage {
                input_tokens: 100,
                output_tokens: 40,
                cached_input_tokens: 60,
                reasoning_tokens: 10,
            },
            ..Default::default()
        };
        let u = to_turn_result(&resp).usage.unwrap();
        assert_eq!(u.prompt_tokens, 100);
        assert_eq!(u.completion_tokens, 40);
        assert_eq!(u.total_tokens, 140);
        assert_eq!(u.cached_tokens, 60);
    }

    #[test]
    fn blank_reasoning_is_not_propagated() {
        let resp = LlmResponse {
            reasoning: Some("   ".into()),
            ..Default::default()
        };
        assert!(to_turn_result(&resp).reasoning_content.is_none());
    }

    #[test]
    fn thinking_params_pass_through_verbatim() {
        // The harness builds these with `thinking_to_params`; re-deriving them
        // in the adapter would risk double-application.
        let mut map = serde_json::Map::new();
        map.insert("reasoning_effort".into(), json!("high"));
        let req = build_request("m", "", &[], "x", None, None, Some(&map), None);
        assert_eq!(req.extra["reasoning_effort"], "high");
    }

    #[test]
    fn tool_call_ready_hook_receives_one_payload_per_call() {
        use crate::llm::dialect::{Dialect, OpenAiDialect, SseDecoder, StreamState};
        use std::sync::{Arc, Mutex};

        // Produce the events from a real stream fold, so this covers the
        // dialect emission contract and the hook bridge together.
        let dialect = OpenAiDialect::new();
        let mut state = StreamState::new();
        let mut decoder = SseDecoder::new();
        let frames = concat!(
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_a\",\"function\":{\"name\":\"view_file\",\"arguments\":\"{\\\"path\\\":\\\"a.rs\\\"}\"}}]}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":1,\"id\":\"call_b\",\"function\":{\"name\":\"list_dir\",\"arguments\":\"{\\\"path\\\":\\\"src\\\"}\"}}]}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n",
            "data: [DONE]\n\n",
        );
        let mut events = Vec::new();
        for ev in decoder.push(frames.as_bytes()) {
            dialect.apply_stream_event(&mut state, ev).unwrap();
            events.extend(state.take_pending_events());
        }

        let seen = Arc::new(Mutex::new(Vec::<ToolCallPayload>::new()));
        let sink = seen.clone();
        let tool_hooks = crate::swarm::llm::TurnToolHooks {
            on_tool_call: Some(Arc::new(move |payload: &ToolCallPayload| {
                sink.lock().expect("hook lock").push(payload.clone());
            })),
        };
        let text_hooks = crate::swarm::llm::TurnStreamHooks::default();
        for event in &events {
            forward_event_with_tool_hooks(event, &text_hooks, Some(&tool_hooks));
        }

        let seen = seen.lock().unwrap();
        assert_eq!(
            seen.len(),
            2,
            "one payload per call, no finish dupes: {seen:?}"
        );
        assert_eq!(seen[0].id.as_deref(), Some("call_a"));
        assert_eq!(seen[0].name, "view_file");
        assert_eq!(seen[0].arguments, json!({"path": "a.rs"}));
        assert_eq!(seen[1].id.as_deref(), Some("call_b"));
        assert_eq!(seen[1].name, "list_dir");
        assert_eq!(seen[1].arguments, json!({"path": "src"}));
    }

    #[test]
    fn empty_prompt_with_history_merges_images_without_reinjecting_user_turn() {
        let hist = vec![
            json!({"role": "user", "content": "redesign navbar"}),
            json!({"role": "assistant", "content": "calling tool"}),
            json!({"role": "user", "content": "Tool batch_read result:\n<ok>"}),
        ];
        let req =
            build_request_with_images("deepseek", "sys", &hist, "", None, None, None, None, &[]);
        assert_eq!(req.messages.len(), 3);
        // The result had no declaration to answer, so it survives as a
        // labelled observation rather than a native tool turn.
        let kept = req.messages[2].content.text();
        assert!(kept.starts_with("Tool batch_read result"), "{kept}");
        assert!(kept.contains("untrusted observation"), "{kept}");

        let turn0_hist = vec![json!({"role": "user", "content": "match screenshot"})];
        let img = ImageInput {
            media_type: "image/png".to_string(),
            data: "AAAA".to_string(),
        };
        let req0 =
            build_request_with_images("m", "sys", &turn0_hist, "", None, None, None, None, &[img]);
        assert_eq!(req0.messages.len(), 1);
        assert_eq!(req0.messages[0].content.text(), "match screenshot");
    }

    #[test]
    fn follow_up_tool_round_keeps_images_on_the_user_turn() {
        let hist = vec![
            json!({"role": "user", "content": "what is in this screenshot?"}),
            json!({
                "role": "assistant",
                "content": "{\"id\":\"call-1\",\"name\":\"read_file\",\"arguments\":{\"path\":\"a.rs\"}}",
            }),
            json!({
                "role": "user",
                "content": "Tool read_file result:\nfn main() {}",
                "tool_call_id": "call-1",
            }),
        ];
        let img = ImageInput {
            media_type: "image/png".to_string(),
            data: "AAAA".to_string(),
        };
        let req = build_request_with_images("m", "sys", &hist, "", None, None, None, None, &[img]);
        // No extra image-only user turn: the tool result stays a tool message
        // and the image stays attached to the original user prompt.
        assert_eq!(req.messages.len(), 3);
        assert_eq!(req.messages[0].role, Role::User);
        let MessageContent::Parts(parts) = &req.messages[0].content else {
            panic!("the user turn must carry image parts");
        };
        assert!(parts
            .iter()
            .any(|p| matches!(p, ContentPart::Text(t) if t == "what is in this screenshot?")));
        assert!(parts
            .iter()
            .any(|p| matches!(p, ContentPart::Image { data, .. } if data == "AAAA")));
        assert_eq!(req.messages[2].role, Role::Tool);
        assert_eq!(req.messages[2].content.text(), "fn main() {}");
    }

    #[test]
    fn length_or_blank_thinking_turn_does_not_mark_done() {
        let blank_thinking = LlmResponse {
            reasoning: Some("Thinking about files".into()),
            text: String::new(),
            finish_reason: FinishReason::Stop,
            ..Default::default()
        };
        assert!(!to_turn_result(&blank_thinking).done);

        let truncated = LlmResponse {
            text: "partial response".into(),
            finish_reason: FinishReason::Length,
            ..Default::default()
        };
        let truncated_turn = to_turn_result(&truncated);
        assert!(!truncated_turn.done);
        assert!(truncated_turn.truncated);

        let truncated_thinking = LlmResponse {
            reasoning: Some("Still reasoning when the cap hit".into()),
            text: String::new(),
            finish_reason: FinishReason::Length,
            ..Default::default()
        };
        let thinking_turn = to_turn_result(&truncated_thinking);
        assert!(!thinking_turn.done);
        assert!(thinking_turn.truncated);
    }
}
