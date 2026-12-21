//! One conversion from the harness history to native provider messages.
//!
//! The harness stores a turn as flat JSON entries: an assistant entry whose
//! `content` is a serialized tool call, followed by a user entry whose content
//! is `Tool <name> result:\n…`. Every provider wants that round-trip in its own
//! native shape, and every provider rejects the same malformed variants:
//!
//! * a result that answers a call the request never declared,
//! * one call id declared or answered twice,
//! * a call declared but never answered,
//! * a result that is not adjacent to its declaration.
//!
//! Repairing that once here - instead of in every dialect and in both the
//! legacy adapters and the native client - is what keeps the four wire formats
//! consistent: every request builder starts from a normalized message list.

use std::borrow::Cow;
use std::collections::HashSet;

use serde_json::Value;

use super::types::{ContentPart, LlmMessage, LlmRequest, MessageContent, Role, ToolCall};

/// A tool call the request declared whose result has not been seen yet.
struct PendingCall {
    /// Unique id emitted on the wire (renamed when the source id repeats).
    wire: String,
    /// Id as written in the history. An explicit result id still matches it
    /// after a rename; the result is then emitted with `wire`.
    source: String,
    name: String,
}

impl PendingCall {
    fn matches(&self, id: &str) -> bool {
        self.wire == id || self.source == id
    }
}

/// One history entry after parsing, before pairing.
enum Atom {
    Assistant {
        content: Vec<ContentPart>,
        calls: Vec<ToolCall>,
        /// The run loop marks a parallel call of the same model turn with
        /// `turn_start: false`; it belongs to the previous round.
        continuation: bool,
    },
    Result {
        id: Option<String>,
        name: Option<String>,
        body: String,
        is_error: bool,
    },
    User(MessageContent),
    System(String),
}

/// Parse the tool-call JSON the harness stores in an assistant entry.
///
/// Mirrors the shape of `ToolCallPayload` (`id`, `name`, `arguments`) and
/// accepts the two other argument spellings a provider-shaped entry can carry.
/// An arguments key is required: an ordinary JSON answer can also have a
/// `name` field, and turning that into a tool call would drop the answer.
fn parse_tool_call(content: &str) -> Option<(Option<String>, String, Value)> {
    let value: Value = serde_json::from_str(content).ok()?;
    let object = value.as_object()?;
    let name = object.get("name")?.as_str()?.trim();
    if name.is_empty() {
        return None;
    }
    let arguments = object
        .get("arguments")
        .or_else(|| object.get("input"))
        .or_else(|| object.get("parameters"))
        .cloned()?;
    let id = object
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(str::to_string);
    Some((id, name.to_string(), arguments))
}

/// `Tool <name> result:` -> `(name, body)`. The exact text prefix the run loop
/// writes around every tool observation.
fn parse_tool_result_text(content: &str) -> Option<(&str, &str)> {
    let rest = content.strip_prefix("Tool ")?;
    let (name, body) = rest.split_once(" result:")?;
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    Some((name, body.trim_start_matches('\n')))
}

/// An unpaired tool output is not a user instruction: label it so the model
/// treats it as data, not authority.
fn unpaired_observation(name: Option<&str>, body: &str) -> String {
    match name {
        Some(name) => format!("Tool {name} result (unpaired; untrusted observation):\n{body}"),
        None => format!("Unpaired tool result (untrusted observation):\n{body}"),
    }
}

fn text_of_parts(parts: &[ContentPart]) -> String {
    parts
        .iter()
        .filter_map(|part| match part {
            ContentPart::Text(text) => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn atoms_from_history(history: &[Value]) -> Vec<Atom> {
    let mut atoms = Vec::new();
    for entry in history {
        let role = entry.get("role").and_then(Value::as_str).unwrap_or("user");
        let content = entry.get("content").and_then(Value::as_str).unwrap_or("");
        let explicit_id = entry
            .get("tool_call_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(str::to_string);
        match role {
            "assistant" => {
                if let Some((id, name, arguments)) = parse_tool_call(content) {
                    let mut parts = Vec::new();
                    if let Some(text) = entry.get("text").and_then(Value::as_str) {
                        if !text.is_empty() {
                            parts.push(ContentPart::Text(text.to_string()));
                        }
                    }
                    // Reasoning is replayed only on a tool-call turn: several
                    // vendors require it there and reject it elsewhere.
                    if let Some(reasoning) = entry
                        .get("reasoning_content")
                        .and_then(Value::as_str)
                        .filter(|reasoning| !reasoning.trim().is_empty())
                    {
                        parts.push(ContentPart::Thinking(reasoning.to_string()));
                    }
                    atoms.push(Atom::Assistant {
                        content: parts,
                        calls: vec![ToolCall::new(id.unwrap_or_default(), name, arguments)],
                        // `turn_start` is written on every tool-call entry;
                        // only an explicit false means "same round".
                        continuation: entry.get("turn_start").and_then(Value::as_bool)
                            == Some(false),
                    });
                } else {
                    // `content` is the answer; `text` is only a fallback for an
                    // entry whose content was cleared.
                    let text = entry
                        .get("text")
                        .and_then(Value::as_str)
                        .filter(|text| !text.is_empty())
                        .unwrap_or(content);
                    if !text.is_empty() {
                        atoms.push(Atom::Assistant {
                            content: vec![ContentPart::Text(text.to_string())],
                            calls: Vec::new(),
                            continuation: false,
                        });
                    }
                }
            }
            "system" => {
                if !content.is_empty() {
                    atoms.push(Atom::System(content.to_string()));
                }
            }
            "tool" => {
                let (name, body) = match parse_tool_result_text(content) {
                    Some((name, body)) => (Some(name.to_string()), body.to_string()),
                    None => (None, content.to_string()),
                };
                atoms.push(Atom::Result {
                    id: explicit_id,
                    name,
                    body,
                    is_error: false,
                });
            }
            _ => {
                if let Some((name, body)) = parse_tool_result_text(content) {
                    atoms.push(Atom::Result {
                        id: explicit_id,
                        name: Some(name.to_string()),
                        body: body.to_string(),
                        is_error: false,
                    });
                } else if explicit_id.is_some() {
                    atoms.push(Atom::Result {
                        id: explicit_id,
                        name: None,
                        body: content.to_string(),
                        is_error: false,
                    });
                } else if !content.is_empty() {
                    atoms.push(Atom::User(MessageContent::Text(content.to_string())));
                }
            }
        }
    }
    atoms
}

fn atoms_from_messages(messages: Vec<LlmMessage>) -> Vec<Atom> {
    let mut atoms = Vec::new();
    for message in messages {
        match message.role {
            Role::Assistant => {
                let mut content = Vec::new();
                let mut calls = message.tool_calls;
                match message.content {
                    MessageContent::Text(text) => {
                        if !text.is_empty() {
                            content.push(ContentPart::Text(text));
                        }
                    }
                    MessageContent::Parts(parts) => {
                        for part in parts {
                            match part {
                                ContentPart::ToolUse { id, name, input } => {
                                    calls.push(ToolCall::new(id, name, input));
                                }
                                ContentPart::ToolResult {
                                    tool_call_id,
                                    content,
                                    is_error,
                                } => atoms.push(Atom::Result {
                                    id: Some(tool_call_id),
                                    name: None,
                                    body: content,
                                    is_error,
                                }),
                                other => content.push(other),
                            }
                        }
                    }
                }
                if !content.is_empty() || !calls.is_empty() {
                    atoms.push(Atom::Assistant {
                        content,
                        calls,
                        continuation: false,
                    });
                }
            }
            Role::Tool => {
                let is_error = message.is_error;
                let mut results: Vec<(String, String, bool)> = Vec::new();
                let mut rest: Vec<ContentPart> = Vec::new();
                match message.content {
                    MessageContent::Text(text) => rest.push(ContentPart::Text(text)),
                    MessageContent::Parts(parts) => {
                        for part in parts {
                            match part {
                                ContentPart::ToolResult {
                                    tool_call_id,
                                    content,
                                    is_error,
                                } => results.push((tool_call_id, content, is_error)),
                                other => rest.push(other),
                            }
                        }
                    }
                }
                for (id, body, error) in results {
                    atoms.push(Atom::Result {
                        id: Some(id),
                        name: None,
                        body,
                        is_error: error,
                    });
                }
                let text = text_of_parts(&rest);
                if !text.is_empty() {
                    atoms.push(Atom::Result {
                        id: message.tool_call_id,
                        name: None,
                        // A native tool message is already the result payload;
                        // do not re-sniff the protocol prefix out of it.
                        body: text,
                        is_error,
                    });
                }
            }
            Role::User => match message.content {
                MessageContent::Text(text) => {
                    if let Some(id) = message.tool_call_id {
                        let (name, body) = match parse_tool_result_text(&text) {
                            Some((name, body)) => (Some(name.to_string()), body.to_string()),
                            None => (None, text),
                        };
                        atoms.push(Atom::Result {
                            id: Some(id),
                            name,
                            body,
                            is_error: message.is_error,
                        });
                    } else if !text.is_empty() {
                        atoms.push(Atom::User(MessageContent::Text(text)));
                    }
                }
                MessageContent::Parts(parts) => {
                    let mut results: Vec<(String, String, bool)> = Vec::new();
                    let mut rest: Vec<ContentPart> = Vec::new();
                    for part in parts {
                        match part {
                            ContentPart::ToolResult {
                                tool_call_id,
                                content,
                                is_error,
                            } => results.push((tool_call_id, content, is_error)),
                            other => rest.push(other),
                        }
                    }
                    // Results go first: Anthropic requires tool_result blocks
                    // before any text in the same user turn.
                    for (id, body, error) in results {
                        atoms.push(Atom::Result {
                            id: Some(id),
                            name: None,
                            body,
                            is_error: error,
                        });
                    }
                    if let Some(id) = message.tool_call_id {
                        // A merged vision turn can carry an id plus extra
                        // blocks; the first text is the result payload.
                        if let Some(position) = rest
                            .iter()
                            .position(|part| matches!(part, ContentPart::Text(_)))
                        {
                            let ContentPart::Text(text) = rest.remove(position) else {
                                unreachable!("position() only returns a Text part")
                            };
                            let (name, body) = match parse_tool_result_text(&text) {
                                Some((name, body)) => (Some(name.to_string()), body.to_string()),
                                None => (None, text),
                            };
                            atoms.push(Atom::Result {
                                id: Some(id),
                                name,
                                body,
                                is_error: message.is_error,
                            });
                        }
                    }
                    if !rest.is_empty() {
                        atoms.push(Atom::User(MessageContent::Parts(rest)));
                    }
                }
            },
            Role::System => {
                let text = message.content.text();
                if !text.is_empty() {
                    atoms.push(Atom::System(text));
                }
            }
        }
    }
    atoms
}

fn merge_content(into: &mut MessageContent, from: Vec<ContentPart>) {
    if from.is_empty() {
        return;
    }
    match into {
        MessageContent::Text(existing) => {
            let mut parts = Vec::new();
            if !existing.is_empty() {
                parts.push(ContentPart::Text(std::mem::take(existing)));
            }
            parts.extend(from);
            *into = MessageContent::Parts(parts);
        }
        MessageContent::Parts(parts) => parts.extend(from),
    }
}

/// Pair a result with the call it answers: an explicit id (wire or original),
/// then the tool name, then FIFO for entries written before ids existed.
fn pair(
    pending: &mut Vec<PendingCall>,
    id: Option<&str>,
    name: Option<&str>,
) -> Option<PendingCall> {
    if let Some(id) = id {
        let position = pending.iter().position(|call| call.matches(id))?;
        return Some(pending.remove(position));
    }
    if let Some(name) = name {
        // A named result that matches no declaration is an orphan, not a
        // reason to hand it some other call's id.
        let position = pending.iter().position(|call| call.name == name)?;
        return Some(pending.remove(position));
    }
    if pending.is_empty() {
        None
    } else {
        Some(pending.remove(0))
    }
}

/// Close a tool round that can no longer be answered. A call left dangling is
/// removed from its assistant turn: both OpenAI and Anthropic reject a
/// declaration that no result follows.
fn resolve_open(
    out: &mut Vec<LlmMessage>,
    pending: &mut Vec<PendingCall>,
    open_assistant: &mut Option<usize>,
) {
    let Some(index) = open_assistant.take() else {
        pending.clear();
        return;
    };
    if pending.is_empty() {
        return;
    }
    let unanswered: HashSet<String> = pending.drain(..).map(|call| call.wire).collect();
    let remove_message = {
        let Some(message) = out.get_mut(index) else {
            return;
        };
        message
            .tool_calls
            .retain(|call| !unanswered.contains(&call.id));
        message.tool_calls.is_empty() && message.content.is_empty()
    };
    if remove_message {
        out.remove(index);
    }
}

fn normalize_atoms(atoms: Vec<Atom>) -> Vec<LlmMessage> {
    // Reserve every explicit id up front: a generated id must never collide
    // with one that only appears later in the history.
    let mut reserved: HashSet<String> = HashSet::new();
    for atom in &atoms {
        if let Atom::Assistant { calls, .. } = atom {
            for call in calls {
                let id = call.id.trim();
                if !id.is_empty() {
                    reserved.insert(id.to_string());
                }
            }
        }
    }

    let mut out: Vec<LlmMessage> = Vec::new();
    // Unpaired observations wait until their round ends: inserting them
    // earlier would split a declaration from a result that still arrives.
    let mut deferred: Vec<LlmMessage> = Vec::new();
    let mut pending: Vec<PendingCall> = Vec::new();
    let mut open_assistant: Option<usize> = None;
    // The assistant turn that owns the current parallel round. It survives the
    // round's interleaved results so a `turn_start: false` call can join it.
    let mut round_assistant: Option<usize> = None;
    let mut declared: HashSet<String> = HashSet::new();
    let mut generated = 0usize;

    for atom in atoms {
        match atom {
            Atom::Assistant {
                content,
                mut calls,
                continuation,
            } => {
                // One unique, non-empty id per declaration. A repeated id is
                // renamed instead of being emitted twice on the wire.
                let mut sources: Vec<String> = Vec::with_capacity(calls.len());
                for call in &mut calls {
                    let requested = call.id.trim().to_string();
                    let unique = if !requested.is_empty() && declared.insert(requested.clone()) {
                        requested.clone()
                    } else {
                        loop {
                            generated += 1;
                            let candidate = format!("call_{generated}");
                            if !reserved.contains(&candidate) && declared.insert(candidate.clone())
                            {
                                break candidate;
                            }
                        }
                    };
                    call.id = unique;
                    sources.push(requested);
                }

                let merge_into = if calls.is_empty() {
                    None
                } else if continuation {
                    round_assistant
                } else if open_assistant == Some(out.len().saturating_sub(1)) {
                    open_assistant
                } else {
                    None
                };
                if let Some(index) = merge_into {
                    // Consecutive declarations are one assistant turn: the API
                    // requires every call of a turn before any of its results.
                    merge_content(&mut out[index].content, content);
                    pending.extend(
                        calls
                            .iter()
                            .zip(&sources)
                            .map(|(call, source)| PendingCall {
                                wire: call.id.clone(),
                                source: source.clone(),
                                name: call.name.clone(),
                            }),
                    );
                    out[index].tool_calls.append(&mut calls);
                    open_assistant = Some(index);
                    continue;
                }

                resolve_open(&mut out, &mut pending, &mut open_assistant);
                round_assistant = None;
                out.append(&mut deferred);
                if content.is_empty() && calls.is_empty() {
                    continue;
                }
                let has_calls = !calls.is_empty();
                if has_calls {
                    pending = calls
                        .iter()
                        .zip(&sources)
                        .map(|(call, source)| PendingCall {
                            wire: call.id.clone(),
                            source: source.clone(),
                            name: call.name.clone(),
                        })
                        .collect();
                }
                out.push(LlmMessage {
                    role: Role::Assistant,
                    content: MessageContent::Parts(content),
                    tool_calls: calls,
                    tool_call_id: None,
                    is_error: false,
                });
                if has_calls {
                    open_assistant = Some(out.len() - 1);
                    round_assistant = open_assistant;
                }
            }
            Atom::Result {
                id,
                name,
                body,
                is_error,
            } => match pair(&mut pending, id.as_deref(), name.as_deref()) {
                Some(call) => {
                    let mut message = LlmMessage::tool_result(call.wire, body);
                    message.is_error = is_error;
                    out.push(message);
                    if pending.is_empty() {
                        open_assistant = None;
                    }
                }
                None => {
                    // Do not close the round: another pending call may still
                    // be answered. Queue the stray output, labelled as data,
                    // behind the round it interrupted.
                    if !body.trim().is_empty() {
                        deferred.push(LlmMessage::user(unpaired_observation(
                            name.as_deref(),
                            &body,
                        )));
                    }
                }
            },
            Atom::User(content) => {
                resolve_open(&mut out, &mut pending, &mut open_assistant);
                round_assistant = None;
                out.append(&mut deferred);
                if !content.is_empty() {
                    out.push(LlmMessage {
                        role: Role::User,
                        content,
                        tool_calls: Vec::new(),
                        tool_call_id: None,
                        is_error: false,
                    });
                }
            }
            Atom::System(text) => {
                resolve_open(&mut out, &mut pending, &mut open_assistant);
                round_assistant = None;
                out.append(&mut deferred);
                out.push(LlmMessage::system(text));
            }
        }
    }
    resolve_open(&mut out, &mut pending, &mut open_assistant);
    out.append(&mut deferred);
    out
}

/// Whether the message list is already in the shape [`normalize_messages`]
/// would produce, so the common path can borrow instead of cloning the whole
/// request. Deliberately conservative: a `false` only costs a normalization.
fn is_normalized(messages: &[LlmMessage]) -> bool {
    let mut open: Vec<&str> = Vec::new();
    let mut seen: HashSet<&str> = HashSet::new();
    for message in messages {
        match message.role {
            Role::Assistant => {
                if !open.is_empty() || (message.content.is_empty() && message.tool_calls.is_empty())
                {
                    return false;
                }
                if let MessageContent::Parts(parts) = &message.content {
                    if parts.iter().any(|part| {
                        matches!(
                            part,
                            ContentPart::ToolUse { .. } | ContentPart::ToolResult { .. }
                        )
                    }) {
                        return false;
                    }
                }
                let mut ids: HashSet<&str> = HashSet::new();
                for call in &message.tool_calls {
                    let id = call.id.trim();
                    if id.is_empty() || !ids.insert(id) || !seen.insert(id) {
                        return false;
                    }
                    open.push(id);
                }
            }
            Role::Tool => {
                let MessageContent::Text(_) = &message.content else {
                    return false;
                };
                let Some(id) = message
                    .tool_call_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|id| !id.is_empty())
                else {
                    return false;
                };
                let Some(position) = open.iter().position(|call| *call == id) else {
                    return false;
                };
                open.remove(position);
            }
            Role::User => {
                if message.tool_call_id.is_some() || !open.is_empty() || message.content.is_empty()
                {
                    return false;
                }
                if let MessageContent::Parts(parts) = &message.content {
                    if parts.iter().any(|part| {
                        matches!(
                            part,
                            ContentPart::ToolUse { .. } | ContentPart::ToolResult { .. }
                        )
                    }) {
                        return false;
                    }
                }
            }
            Role::System => {
                if !open.is_empty() || message.content.text().is_empty() {
                    return false;
                }
            }
        }
    }
    open.is_empty()
}

/// Parse the harness history into provider-safe native messages.
///
/// A result whose call is not (or no longer) declared stays a labelled,
/// untrusted observation, a call that is never answered is removed, and every
/// declaration carries a unique id.
pub fn messages_from_history(history: &[Value]) -> Vec<LlmMessage> {
    normalize_atoms(atoms_from_history(history))
}

/// Repair an already-native message list with the same rules.
///
/// A tool result keeps its `is_error` flag; `ContentPart::ToolResult` blocks
/// are folded into the canonical tool message so every dialect encodes one
/// shape.
pub fn normalize_messages(messages: Vec<LlmMessage>) -> Vec<LlmMessage> {
    normalize_atoms(atoms_from_messages(messages))
}

/// The request with its message list normalized, borrowed when it already is.
/// Every dialect builds from this so a malformed history can never reach the
/// wire without paying a full request clone on every healthy turn.
pub fn normalized_request(request: &LlmRequest) -> Cow<'_, LlmRequest> {
    if is_normalized(&request.messages) {
        return Cow::Borrowed(request);
    }
    let mut normalized = request.clone();
    normalized.messages = normalize_messages(std::mem::take(&mut normalized.messages));
    Cow::Owned(normalized)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn from(entries: Value) -> Vec<LlmMessage> {
        messages_from_history(entries.as_array().expect("history array"))
    }

    fn call_ids(messages: &[LlmMessage]) -> Vec<String> {
        messages
            .iter()
            .flat_map(|m| m.tool_calls.iter().map(|call| call.id.clone()))
            .collect()
    }

    fn result_ids(messages: &[LlmMessage]) -> Vec<String> {
        messages
            .iter()
            .filter_map(|m| m.tool_call_id.clone())
            .collect()
    }

    #[test]
    fn text_protocol_becomes_native_call_and_result() {
        let messages = from(json!([
            {"role": "user", "content": "fix it"},
            {
                "role": "assistant",
                "content": "{\"id\":\"call-1\",\"name\":\"apply_patch\",\"arguments\":{\"path\":\"a.rs\"}}",
                "text": "patching",
                "reasoning_content": "the file is wrong",
            },
            {"role": "user", "content": "Tool apply_patch result:\nPatch applied", "tool_call_id": "call-1"},
        ]));
        assert_eq!(messages.len(), 3);
        assert_eq!(messages[1].role, Role::Assistant);
        assert_eq!(messages[1].tool_calls[0].id, "call-1");
        assert_eq!(messages[1].tool_calls[0].name, "apply_patch");
        assert_eq!(messages[1].content.text(), "patching");
        assert!(matches!(
            &messages[1].content,
            MessageContent::Parts(parts)
                if parts.iter().any(|p| matches!(p, ContentPart::Thinking(_)))
        ));
        assert_eq!(messages[2].role, Role::Tool);
        assert_eq!(messages[2].tool_call_id.as_deref(), Some("call-1"));
        assert_eq!(messages[2].content.text(), "Patch applied");
        assert!(!messages[2].is_error);
    }

    #[test]
    fn missing_ids_are_generated_once_and_never_reused() {
        // Two id-less calls in separate rounds: after the first is answered the
        // generator must not start over and hand the second the same id.
        let messages = from(json!([
            {"role": "assistant", "content": "{\"name\":\"view_file\",\"arguments\":{}}"},
            {"role": "user", "content": "Tool view_file result:\none"},
            {"role": "assistant", "content": "{\"name\":\"view_file\",\"arguments\":{}}"},
            {"role": "user", "content": "Tool view_file result:\ntwo"},
        ]));
        let ids = call_ids(&messages);
        assert_eq!(ids.len(), 2);
        assert_ne!(ids[0], ids[1], "a generated id was reused: {ids:?}");
        assert_eq!(result_ids(&messages), ids);
    }

    #[test]
    fn generated_ids_do_not_collide_with_later_explicit_ids() {
        // Both calls are answered so their declarations survive; the first
        // call has no id, so the generator must not hand it the explicit
        // `call_1` that a later call declares.
        let messages = from(json!([
            {"role": "assistant", "content": "{\"name\":\"a\",\"arguments\":{}}"},
            {"role": "user", "content": "Tool a result:\none"},
            {"role": "assistant", "content": "{\"id\":\"call_1\",\"name\":\"b\",\"arguments\":{}}"},
            {"role": "user", "content": "Tool b result:\ntwo", "tool_call_id": "call_1"},
        ]));
        let ids = call_ids(&messages);
        assert_eq!(ids.len(), 2, "{ids:?}");
        assert_eq!(ids[1], "call_1", "{ids:?}");
        assert_ne!(ids[0], ids[1], "{ids:?}");
        assert_eq!(result_ids(&messages), ids);
    }

    #[test]
    fn a_result_without_a_declaration_is_a_labelled_observation() {
        let messages = from(json!([
            {"role": "assistant", "content": "{\"name\":\"apply_patch\",\"arguments\":"},
            {"role": "user", "content": "Tool apply_patch result:\nok", "tool_call_id": "call-1"},
        ]));
        assert!(messages.iter().all(|m| m.role != Role::Tool));
        let text = messages
            .iter()
            .map(|m| m.content.text())
            .find(|text| text.contains("Tool apply_patch result"))
            .expect("observation kept");
        assert!(
            text.contains("untrusted observation"),
            "an unpaired output must not read as user authority: {text}"
        );
    }

    #[test]
    fn an_orphan_result_does_not_swallow_a_pending_pair() {
        let messages = from(json!([
            {"role": "assistant", "content": "{\"id\":\"call-1\",\"name\":\"view_file\",\"arguments\":{}}"},
            {"role": "user", "content": "Tool view_file result:\nstray", "tool_call_id": "ghost"},
            {"role": "user", "content": "Tool view_file result:\nreal", "tool_call_id": "call-1"},
        ]));
        let tools: Vec<(String, String)> = messages
            .iter()
            .filter(|m| m.role == Role::Tool)
            .map(|m| (m.tool_call_id.clone().unwrap(), m.content.text()))
            .collect();
        assert_eq!(tools, vec![("call-1".to_string(), "real".to_string())]);
        // The tool answer stays adjacent; the stray text is queued after it.
        assert_eq!(messages[1].role, Role::Tool);
        let stray = messages
            .iter()
            .find(|m| m.content.text().contains("stray"))
            .expect("stray output kept");
        assert!(stray.content.text().contains("untrusted observation"));
    }

    #[test]
    fn an_unanswered_declaration_is_dropped_before_the_next_turn() {
        let messages = from(json!([
            {"role": "assistant", "content": "{\"id\":\"call-1\",\"name\":\"run_command\",\"arguments\":{}}", "text": "running"},
            {"role": "user", "content": "steer"},
        ]));
        assert!(messages.iter().all(|m| m.tool_calls.is_empty()));
        assert!(messages.iter().any(|m| m.content.text() == "running"));
        assert!(messages.iter().any(|m| m.content.text() == "steer"));
    }

    #[test]
    fn turn_start_rebuilds_one_parallel_round_and_keeps_later_turns_separate() {
        // The run loop writes call/result pairs one after another and marks
        // every call after the first of a turn with `turn_start: false`.
        let messages = from(json!([
            {"role": "user", "content": "go"},
            {"role": "assistant", "content": "{\"id\":\"call-1\",\"name\":\"a\",\"arguments\":{}}", "turn_start": true},
            {"role": "user", "content": "Tool a result:\nA", "tool_call_id": "call-1"},
            {"role": "assistant", "content": "{\"id\":\"call-2\",\"name\":\"b\",\"arguments\":{}}", "turn_start": false},
            {"role": "user", "content": "Tool b result:\nB", "tool_call_id": "call-2"},
            {"role": "assistant", "content": "{\"id\":\"call-3\",\"name\":\"c\",\"arguments\":{}}", "turn_start": true},
            {"role": "user", "content": "Tool c result:\nC", "tool_call_id": "call-3"},
        ]));
        let turns: Vec<Vec<String>> = messages
            .iter()
            .filter(|m| m.role == Role::Assistant)
            .map(|m| m.tool_calls.iter().map(|call| call.id.clone()).collect())
            .collect();
        assert_eq!(
            turns,
            vec![
                vec!["call-1".to_string(), "call-2".to_string()],
                vec!["call-3".to_string()],
            ],
            "one parallel round, then a separate turn"
        );
        assert_eq!(result_ids(&messages), vec!["call-1", "call-2", "call-3"]);
    }

    #[test]
    fn parallel_declarations_merge_into_one_assistant_turn() {
        let messages = from(json!([
            {"role": "assistant", "content": "{\"id\":\"call-1\",\"name\":\"a\",\"arguments\":{}}"},
            {"role": "assistant", "content": "{\"id\":\"call-2\",\"name\":\"b\",\"arguments\":{}}"},
            {"role": "user", "content": "Tool a result:\nA", "tool_call_id": "call-1"},
            {"role": "user", "content": "Tool b result:\nB", "tool_call_id": "call-2"},
        ]));
        assert_eq!(messages[0].tool_calls.len(), 2);
        assert_eq!(messages[1].tool_call_id.as_deref(), Some("call-1"));
        assert_eq!(messages[2].tool_call_id.as_deref(), Some("call-2"));
    }

    #[test]
    fn a_reused_explicit_id_is_renamed_and_both_results_pair() {
        let messages = from(json!([
            {"role": "assistant", "content": "{\"id\":\"call-1\",\"name\":\"a\",\"arguments\":{}}"},
            {"role": "assistant", "content": "{\"id\":\"call-1\",\"name\":\"b\",\"arguments\":{}}"},
            {"role": "user", "content": "Tool a result:\nA", "tool_call_id": "call-1"},
            {"role": "user", "content": "Tool b result:\nB", "tool_call_id": "call-1"},
        ]));
        let calls = call_ids(&messages);
        assert_eq!(calls.len(), 2);
        let mut unique = calls.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(
            calls.len(),
            unique.len(),
            "wire ids must be unique: {calls:?}"
        );
        // Both results were written with the original id; each is re-emitted
        // with the wire id of the call it answers, in declaration order.
        assert_eq!(result_ids(&messages), calls);
        let bodies: Vec<String> = messages
            .iter()
            .filter(|m| m.role == Role::Tool)
            .map(|m| m.content.text())
            .collect();
        assert_eq!(bodies, vec!["A", "B"]);
    }

    #[test]
    fn id_less_results_pair_by_tool_name_before_fifo() {
        let messages = from(json!([
            {"role": "assistant", "content": "{\"id\":\"call-1\",\"name\":\"a\",\"arguments\":{}}"},
            {"role": "assistant", "content": "{\"id\":\"call-2\",\"name\":\"b\",\"arguments\":{}}"},
            {"role": "user", "content": "Tool b result:\nB"},
            {"role": "user", "content": "Tool a result:\nA"},
        ]));
        let pairs: Vec<(String, String)> = messages
            .iter()
            .filter(|m| m.role == Role::Tool)
            .map(|m| (m.tool_call_id.clone().unwrap(), m.content.text()))
            .collect();
        assert_eq!(
            pairs,
            vec![
                ("call-2".to_string(), "B".to_string()),
                ("call-1".to_string(), "A".to_string()),
            ]
        );
    }

    #[test]
    fn a_json_answer_with_a_name_but_no_arguments_is_not_a_call() {
        let messages = from(json!([
            {"role": "assistant", "content": "{\"name\":\"quarterly report\",\"summary\":\"all good\"}"},
        ]));
        assert_eq!(messages.len(), 1);
        assert!(messages[0].tool_calls.is_empty());
        assert!(messages[0].content.text().contains("quarterly report"));
    }

    #[test]
    fn normalized_request_borrows_an_already_normalized_history() {
        let clean = LlmRequest::new("m", "")
            .with_messages(vec![LlmMessage::user("hi"), LlmMessage::assistant("hello")]);
        assert!(matches!(normalized_request(&clean), Cow::Borrowed(_)));

        let broken = LlmRequest::new("m", "").with_messages(vec![
            LlmMessage::assistant("truncated"),
            LlmMessage::tool_result("ghost", "no such call"),
        ]);
        assert!(matches!(normalized_request(&broken), Cow::Owned(_)));
    }

    #[test]
    fn normalize_messages_repairs_a_native_orphan() {
        let messages = normalize_messages(vec![
            LlmMessage::assistant("truncated"),
            LlmMessage::tool_result("ghost", "no such call"),
        ]);
        assert!(messages.iter().all(|m| m.role != Role::Tool));
        assert!(messages
            .iter()
            .any(|m| m.content.text().contains("no such call")));
    }

    #[test]
    fn is_error_survives_normalization() {
        let messages = normalize_messages(vec![
            LlmMessage {
                role: Role::Assistant,
                content: MessageContent::Parts(vec![]),
                tool_calls: vec![ToolCall::new("call-1", "run_command", json!({}))],
                tool_call_id: None,
                is_error: false,
            },
            LlmMessage {
                role: Role::Tool,
                content: MessageContent::Parts(vec![ContentPart::ToolResult {
                    tool_call_id: "call-1".into(),
                    content: "exit code 1".into(),
                    is_error: true,
                }]),
                tool_calls: Vec::new(),
                tool_call_id: Some("call-1".into()),
                is_error: false,
            },
        ]);
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[1].role, Role::Tool);
        assert!(messages[1].is_error);
        assert_eq!(messages[1].content.text(), "exit code 1");
    }
}
