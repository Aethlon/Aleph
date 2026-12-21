//! Server-sent events: an incremental decoder and the Crew event mapping.
//!
//! `EventSource` cannot send an Authorization header, so HARU's server accepts
//! the bearer token as `?token=` on its SSE routes and this module parses the
//! stream by hand. The decoder is byte-oriented on purpose: a chunk boundary
//! can fall in the middle of a line, a field, or a multi-byte UTF-8 character,
//! and every one of those must survive. It is pure and fully unit-tested -
//! [`crate::CrewClient`] only adds the HTTP request around it.

use serde_json::Value;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::types::CrewEvent;

/// One dispatched SSE frame (a block terminated by a blank line).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SseFrame {
    /// `id:` of this frame, when the server sent one.
    pub id: Option<String>,
    /// `event:` name, when the server sent one.
    pub event: Option<String>,
    /// All `data:` lines joined with `\n`.
    pub data: String,
    /// `retry:` reconnect hint in milliseconds.
    pub retry_ms: Option<u64>,
}

/// Incremental SSE parser: feed it bytes, get back complete frames.
#[derive(Debug, Default)]
pub struct SseDecoder {
    /// Bytes of an incomplete UTF-8 sequence carried between pushes.
    pending: Vec<u8>,
    /// Text of an incomplete line carried between pushes.
    line: String,
    data: Vec<String>,
    event: Option<String>,
    id: Option<String>,
    retry_ms: Option<u64>,
    last_event_id: Option<String>,
}

impl SseDecoder {
    pub fn new() -> Self {
        Self::default()
    }

    /// The last `id:` seen, for `Last-Event-ID` on reconnect.
    pub fn last_event_id(&self) -> Option<&str> {
        self.last_event_id.as_deref()
    }

    /// Feed raw bytes; returns every frame completed by them.
    pub fn push_bytes(&mut self, bytes: &[u8]) -> Vec<SseFrame> {
        self.pending.extend_from_slice(bytes);
        let mut out = Vec::new();
        loop {
            match std::str::from_utf8(&self.pending) {
                Ok(text) => {
                    let text = text.to_string();
                    self.pending.clear();
                    self.push_text(&text, &mut out);
                    break;
                }
                Err(error) => {
                    let valid = error.valid_up_to();
                    if valid > 0 {
                        // Safe: from_utf8 just proved this prefix is valid.
                        let text =
                            String::from_utf8(self.pending[..valid].to_vec()).unwrap_or_default();
                        self.pending.drain(..valid);
                        self.push_text(&text, &mut out);
                    }
                    match error.error_len() {
                        // Genuinely invalid bytes: consume them as replacement
                        // characters so the decoder cannot wedge forever.
                        Some(len) => {
                            let end = len.min(self.pending.len());
                            self.pending.drain(..end);
                            self.push_text("\u{FFFD}", &mut out);
                        }
                        // Incomplete tail: wait for the next push.
                        None => break,
                    }
                }
            }
        }
        out
    }

    /// Feed text directly (tests, or a stream already decoded upstream).
    pub fn push_str(&mut self, text: &str) -> Vec<SseFrame> {
        let mut out = Vec::new();
        self.push_text(text, &mut out);
        out
    }

    /// Dispatch any buffered trailing frame (the stream ended without a blank
    /// line). Comment-only blocks yield nothing.
    pub fn finish(&mut self) -> Vec<SseFrame> {
        let mut out = Vec::new();
        if !self.line.is_empty() {
            let line = std::mem::take(&mut self.line);
            self.process_line(&line, &mut out);
        }
        self.dispatch(&mut out);
        out
    }

    fn push_text(&mut self, text: &str, out: &mut Vec<SseFrame>) {
        for ch in text.chars() {
            if ch == '\n' {
                let line = std::mem::take(&mut self.line);
                self.process_line(&line, out);
            } else {
                self.line.push(ch);
            }
        }
    }

    fn process_line(&mut self, raw: &str, out: &mut Vec<SseFrame>) {
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        if line.is_empty() {
            self.dispatch(out);
            return;
        }
        // A line starting with ':' is a comment - the server's heartbeats.
        if line.starts_with(':') {
            return;
        }
        let (field, rest) = match line.find(':') {
            Some(index) => (&line[..index], &line[index + 1..]),
            None => (line, ""),
        };
        let value = rest.strip_prefix(' ').unwrap_or(rest);
        match field {
            "data" => self.data.push(value.to_string()),
            "event" => self.event = Some(value.trim().to_string()),
            "id" => {
                if !value.contains('\0') {
                    self.id = Some(value.trim().to_string());
                }
            }
            "retry" => {
                if let Ok(ms) = value.trim().parse::<u64>() {
                    self.retry_ms = Some(ms);
                }
            }
            _ => {}
        }
    }

    fn dispatch(&mut self, out: &mut Vec<SseFrame>) {
        if self.data.is_empty() && self.event.is_none() {
            return;
        }
        let data = std::mem::take(&mut self.data).join("\n");
        let id = self.id.take();
        match id.as_deref() {
            Some("") => self.last_event_id = None,
            Some(value) => self.last_event_id = Some(value.to_string()),
            None => {}
        }
        out.push(SseFrame {
            id,
            event: self.event.take(),
            data,
            retry_ms: self.retry_ms.take(),
        });
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

fn string_field(record: &serde_json::Map<String, Value>, keys: &[&str]) -> Option<String> {
    for key in keys {
        match record.get(*key) {
            Some(Value::String(text)) if !text.trim().is_empty() => return Some(text.clone()),
            Some(Value::Number(number)) => return Some(number.to_string()),
            _ => {}
        }
    }
    None
}

fn number_field(record: &serde_json::Map<String, Value>, keys: &[&str]) -> Option<u64> {
    for key in keys {
        match record.get(*key) {
            Some(Value::Number(number)) => return number.as_u64(),
            Some(Value::String(text)) => {
                if let Ok(value) = text.trim().parse::<u64>() {
                    return Some(value);
                }
            }
            _ => {}
        }
    }
    None
}

fn time_field(record: &serde_json::Map<String, Value>, keys: &[&str]) -> Option<i64> {
    for key in keys {
        match record.get(*key) {
            Some(Value::Number(number)) => {
                if let Some(value) = number.as_i64() {
                    return Some(value);
                }
            }
            Some(Value::String(text)) => {
                if let Ok(value) = text.trim().parse::<i64>() {
                    return Some(value);
                }
            }
            _ => {}
        }
    }
    None
}

/// Map one SSE frame onto the Crew event the UI renders.
///
/// Tolerant by design: the server's task events are `{seq, kind, message,
/// at_ms}` flattened next to `agent_id` / `task_id` / `global_seq`, but control
/// markers (`resync`, `lagged`) and future fields must not be dropped. A frame
/// whose data is not JSON still surfaces as a message, and an empty data block
/// yields `None`.
pub fn crew_event_from_frame(frame: &SseFrame) -> Option<CrewEvent> {
    let data = frame.data.trim();
    if data.is_empty() {
        return None;
    }
    let fallback_kind = frame.event.clone().unwrap_or_default();
    let parsed: Option<Value> = serde_json::from_str(data).ok();
    let mut event = CrewEvent {
        kind: if fallback_kind.is_empty() {
            "message".to_string()
        } else {
            fallback_kind
        },
        message: String::new(),
        at_ms: now_ms(),
        ..Default::default()
    };
    match parsed {
        Some(Value::Object(record)) => {
            if let Some(kind) = string_field(&record, &["kind", "type", "event"]) {
                event.kind = kind;
            }
            event.message =
                string_field(&record, &["message", "text", "summary", "detail", "reason"])
                    .unwrap_or_default();
            if let Some(at) = time_field(
                &record,
                &[
                    "at_ms",
                    "atMs",
                    "timestamp_ms",
                    "created_at_ms",
                    "timestamp",
                    "created_at",
                ],
            ) {
                event.at_ms = at;
            }
            event.agent_id = string_field(&record, &["agent_id", "agentId"]);
            event.task_id = string_field(&record, &["task_id", "taskId"]);
            event.global_seq = number_field(&record, &["global_seq", "globalSeq"]);
            event.seq = number_field(&record, &["seq"]);
            if let Some(dropped) = number_field(&record, &["dropped"]) {
                event.message =
                    format!("{dropped} events were dropped while Crew was not reading.");
            }
        }
        Some(Value::String(text)) => event.message = text,
        Some(other) => event.message = other.to_string(),
        None => event.message = data.to_string(),
    }
    Some(event)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frames(input: &str) -> Vec<SseFrame> {
        let mut decoder = SseDecoder::new();
        let mut out = decoder.push_str(input);
        out.extend(decoder.finish());
        out
    }

    #[test]
    fn parses_fields_comments_and_multi_line_data() {
        let out = frames(
            ": keep-alive\nid: 7\nevent: turn\ndata: {\"a\":1}\ndata: tail\n\n: ping\ndata: next\n\n",
        );
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].id.as_deref(), Some("7"));
        assert_eq!(out[0].event.as_deref(), Some("turn"));
        assert_eq!(out[0].data, "{\"a\":1}\ntail");
        assert_eq!(out[1].data, "next");
        assert_eq!(out[1].id, None);
    }

    #[test]
    fn survives_split_lines_and_split_utf8_across_chunks() {
        let text = "data: héllo\n\n";
        let bytes = text.as_bytes();
        // Split inside the two-byte é.
        let split = 8;
        let mut decoder = SseDecoder::new();
        let mut out = decoder.push_bytes(&bytes[..split]);
        assert!(out.is_empty(), "an incomplete line must not dispatch");
        out.extend(decoder.push_bytes(&bytes[split..]));
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].data, "héllo");
    }

    #[test]
    fn trailing_frame_is_dispatched_by_finish() {
        let mut decoder = SseDecoder::new();
        assert!(decoder.push_str("data: last").is_empty());
        let out = decoder.finish();
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].data, "last");
    }

    #[test]
    fn last_event_id_tracks_ids_and_resets_on_empty() {
        let mut decoder = SseDecoder::new();
        decoder.push_str("id: 4\ndata: a\n\n");
        assert_eq!(decoder.last_event_id(), Some("4"));
        decoder.push_str("id:\ndata: b\n\n");
        assert_eq!(decoder.last_event_id(), None);
    }

    #[test]
    fn event_mapping_normalizes_task_events() {
        let frame = SseFrame {
            event: Some("status".into()),
            data: r#"{"agent_id":"a-1","task_id":"t-1","global_seq":9,"seq":2,"kind":"turn","message":"reading files","at_ms":1700}"#
                .into(),
            ..Default::default()
        };
        let event = crew_event_from_frame(&frame).unwrap();
        assert_eq!(event.agent_id.as_deref(), Some("a-1"));
        assert_eq!(event.task_id.as_deref(), Some("t-1"));
        assert_eq!(event.global_seq, Some(9));
        assert_eq!(event.seq, Some(2));
        assert_eq!(event.kind, "turn");
        assert_eq!(event.message, "reading files");
        assert_eq!(event.at_ms, 1700);
    }

    #[test]
    fn event_mapping_falls_back_to_frame_event_and_raw_text() {
        let frame = SseFrame {
            event: Some("resync".into()),
            data: r#"{"reason":"tail evicted"}"#.into(),
            ..Default::default()
        };
        let event = crew_event_from_frame(&frame).unwrap();
        assert_eq!(event.kind, "resync");
        assert_eq!(event.message, "tail evicted");
        assert!(event.at_ms > 0);

        let raw = SseFrame {
            data: "not json".into(),
            ..Default::default()
        };
        let event = crew_event_from_frame(&raw).unwrap();
        assert_eq!(event.kind, "message");
        assert_eq!(event.message, "not json");

        let empty = SseFrame::default();
        assert!(crew_event_from_frame(&empty).is_none());
    }

    #[test]
    fn lagged_marker_reports_the_drop_count() {
        let frame = SseFrame {
            event: Some("lagged".into()),
            data: r#"{"dropped":12}"#.into(),
            ..Default::default()
        };
        let event = crew_event_from_frame(&frame).unwrap();
        assert_eq!(event.kind, "lagged");
        assert!(event.message.contains("12"));
    }
}
