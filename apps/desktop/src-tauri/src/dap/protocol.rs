//! DAP wire protocol: `Content-Length` framing (same family as LSP), message
//! classification, and the two transports (stdio child pipes / TCP socket).

use serde_json::Value;
use std::io::{BufRead, BufReader, Read, Write};

/// Sanity cap so a corrupt length header can't OOM us.
pub const MAX_FRAME_BYTES: usize = 256 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportKind {
    Stdio,
    Tcp,
}

impl TransportKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            TransportKind::Stdio => "stdio",
            TransportKind::Tcp => "tcp",
        }
    }
}

/// Encode a JSON message into a framed byte buffer (header + body).
pub fn encode_frame(msg: &Value) -> Result<Vec<u8>, String> {
    let raw = serde_json::to_vec(msg).map_err(|e| e.to_string())?;
    let header = format!("Content-Length: {}\r\n\r\n", raw.len());
    let mut out = header.into_bytes();
    out.extend_from_slice(&raw);
    Ok(out)
}

/// Write one framed message and flush.
pub fn write_frame(writer: &mut impl Write, msg: &Value) -> Result<(), String> {
    let bytes = encode_frame(msg)?;
    writer.write_all(&bytes).map_err(|e| e.to_string())?;
    writer.flush().map_err(|e| e.to_string())
}

/// Read one framed message.
///
/// * `Ok(None)` — clean EOF; the adapter closed the stream.
/// * `Err(FrameError)` — the byte stream is desynchronised (oversize length or
///   a truncated body) and no further frame can be trusted.
/// * A body that is not valid JSON is *not* an error: the length header already
///   told us how many bytes to consume, so the frame is logged and skipped and
///   decoding continues with the next one. One garbage frame must never take
///   down the DAP thread - that poisons IPC for the whole session.
pub fn read_frame(reader: &mut BufReader<impl Read>) -> Result<Option<Value>, FrameError> {
    let mut content_length: Option<usize> = None;
    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line).map_err(FrameError::Io)?;
        if n == 0 {
            // Clean EOF - never spin.
            return Ok(None);
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            match content_length.take() {
                Some(len) if len <= MAX_FRAME_BYTES => {
                    let mut buf = vec![0u8; len];
                    reader.read_exact(&mut buf).map_err(FrameError::Io)?;
                    return match serde_json::from_slice(&buf) {
                        Ok(v) => Ok(Some(v)),
                        Err(e) => {
                            tracing::warn!(error = %e, "dap: skipping non-JSON frame body");
                            continue;
                        }
                    };
                }
                Some(len) => {
                    return Err(FrameError::Framing(format!(
                        "Content-Length {} exceeds cap {}",
                        len, MAX_FRAME_BYTES
                    )))
                }
                None => continue,
            }
        }
        if let Some(colon) = trimmed.find(':') {
            let key = &trimmed[..colon];
            let val = trimmed[colon + 1..].trim();
            if key.eq_ignore_ascii_case("content-length") {
                if let Ok(n) = val.parse::<usize>() {
                    content_length = Some(n);
                }
            }
        }
    }
}

/// A frame that could not be read at all. Recoverable only by restarting the
/// transport, which is why it is distinct from a merely unclassifiable frame.
#[derive(Debug)]
pub enum FrameError {
    Io(std::io::Error),
    Framing(String),
}

impl std::fmt::Display for FrameError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FrameError::Io(e) => write!(f, "dap frame read failed: {}", e),
            FrameError::Framing(m) => write!(f, "dap frame framing error: {}", m),
        }
    }
}

/// A classified inbound DAP message.
#[derive(Debug, Clone, PartialEq)]
pub enum Incoming {
    Response {
        request_seq: i64,
        success: bool,
        message: Option<String>,
        body: Value,
    },
    Request {
        request_seq: i64,
        command: String,
        arguments: Value,
    },
    Event {
        name: String,
        body: Value,
    },
}

/// Why a well-framed message is not a usable DAP message. Every variant is
/// recoverable: the caller logs it and skips the frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClassifyError {
    /// `type` absent or not a string.
    MissingType,
    /// A `type` outside the DAP spec (request/response/event).
    UnknownType(String),
    /// A known `type` missing a field the routing table needs.
    Malformed { kind: &'static str, detail: String },
}

impl std::fmt::Display for ClassifyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ClassifyError::MissingType => write!(f, "message has no string 'type' field"),
            ClassifyError::UnknownType(t) => write!(f, "unsupported DAP message type '{}'", t),
            ClassifyError::Malformed { kind, detail } => {
                write!(f, "malformed DAP {} frame: {}", kind, detail)
            }
        }
    }
}

fn seq_of(msg: &Value, key: &str) -> Option<i64> {
    match msg.get(key)? {
        Value::Number(n) => n.as_i64(),
        Value::String(s) => s.parse::<i64>().ok(),
        _ => None,
    }
}

/// Classify a decoded frame into response / (reverse) request / event.
///
/// Returns `Err` for anything the router cannot use. Callers MUST log and
/// continue: panicking here killed the DAP pump thread on a single unexpected
/// frame and left the session wedged.
pub fn classify(msg: &Value) -> Result<Incoming, ClassifyError> {
    let Some(kind) = msg.get("type").and_then(|t| t.as_str()) else {
        return Err(ClassifyError::MissingType);
    };
    match kind {
        "response" => {
            let Some(request_seq) = seq_of(msg, "request_seq") else {
                return Err(ClassifyError::Malformed {
                    kind: "response",
                    detail: "missing or non-numeric 'request_seq'".into(),
                });
            };
            Ok(Incoming::Response {
                request_seq,
                success: msg.get("success").and_then(|s| s.as_bool()).unwrap_or(true),
                message: msg
                    .get("message")
                    .and_then(|m| m.as_str())
                    .map(|s| s.to_string()),
                body: msg.get("body").cloned().unwrap_or(Value::Null),
            })
        }
        "request" => {
            let Some(request_seq) = seq_of(msg, "seq") else {
                return Err(ClassifyError::Malformed {
                    kind: "request",
                    detail: "missing or non-numeric 'seq'".into(),
                });
            };
            let Some(command) = msg.get("command").and_then(|c| c.as_str()) else {
                return Err(ClassifyError::Malformed {
                    kind: "request",
                    detail: "missing 'command'".into(),
                });
            };
            Ok(Incoming::Request {
                request_seq,
                command: command.to_string(),
                arguments: msg.get("arguments").cloned().unwrap_or(Value::Null),
            })
        }
        "event" => {
            let Some(name) = msg.get("event").and_then(|e| e.as_str()) else {
                return Err(ClassifyError::Malformed {
                    kind: "event",
                    detail: "missing 'event'".into(),
                });
            };
            Ok(Incoming::Event {
                name: name.to_string(),
                body: msg.get("body").cloned().unwrap_or(Value::Null),
            })
        }
        other => Err(ClassifyError::UnknownType(other.to_string())),
    }
}

pub struct TransportWriter(pub Box<dyn Write + Send>);

impl Write for TransportWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.write(buf)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.0.flush()
    }
}

pub struct TransportReader(pub Box<dyn Read + Send>);

impl Read for TransportReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.0.read(buf)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::Cursor;

    #[test]
    fn frame_encode_decode_roundtrip() {
        let msg = json!({"seq": 1, "type": "request", "command": "initialize"});
        let bytes = encode_frame(&msg).unwrap();
        let text = String::from_utf8(bytes.clone()).unwrap();
        assert!(text.starts_with("Content-Length: "));
        assert!(text.contains("\r\n\r\n"));

        let mut reader = BufReader::new(Cursor::new(bytes));
        let decoded = read_frame(&mut reader).unwrap().unwrap();
        assert_eq!(decoded, msg);
    }

    #[test]
    fn frame_concatenated_stream_decodes_in_order() {
        let a = json!({"seq": 1, "type": "event", "event": "output"});
        let b = json!({"seq": 2, "type": "response", "request_seq": 9, "success": true});
        let mut bytes = encode_frame(&a).unwrap();
        bytes.extend_from_slice(&encode_frame(&b).unwrap());

        let mut reader = BufReader::new(Cursor::new(bytes));
        assert_eq!(read_frame(&mut reader).unwrap().unwrap(), a);
        assert_eq!(read_frame(&mut reader).unwrap().unwrap(), b);
        assert!(read_frame(&mut reader).unwrap().is_none());
    }

    #[test]
    fn frame_header_is_case_insensitive() {
        let body = br#"{"seq":1}"#;
        let raw = format!("content-length: {}\r\n\r\n", body.len());
        let mut bytes = raw.into_bytes();
        bytes.extend_from_slice(body);
        let mut reader = BufReader::new(Cursor::new(bytes));
        let decoded = read_frame(&mut reader).unwrap().unwrap();
        assert_eq!(decoded["seq"], 1);
    }

    /// A garbage body must be skipped, not fatal: the next frame still decodes.
    #[test]
    fn non_json_body_is_skipped_and_stream_continues() {
        let bad = b"<<<not json>>>";
        let good = json!({"seq": 5, "type": "event", "event": "stopped"});
        let mut bytes = format!("Content-Length: {}\r\n\r\n", bad.len()).into_bytes();
        bytes.extend_from_slice(bad);
        bytes.extend_from_slice(&encode_frame(&good).unwrap());

        let mut reader = BufReader::new(Cursor::new(bytes));
        assert_eq!(read_frame(&mut reader).unwrap().unwrap(), good);
        assert!(read_frame(&mut reader).unwrap().is_none());
    }

    /// An oversize Content-Length desynchronises the stream: that IS fatal, but
    /// it is reported as an error rather than silently looking like EOF.
    #[test]
    fn oversize_content_length_is_a_framing_error() {
        let raw = format!("Content-Length: {}\r\n\r\n", MAX_FRAME_BYTES + 1);
        let mut reader = BufReader::new(Cursor::new(raw.into_bytes()));
        match read_frame(&mut reader) {
            Err(FrameError::Framing(msg)) => assert!(msg.contains("exceeds cap")),
            other => panic!("expected framing error, got {:?}", other.is_ok()),
        }
    }

    /// A truncated body cannot be resynchronised ? error, not a hang.
    #[test]
    fn truncated_body_is_an_io_error() {
        let raw = b"Content-Length: 40\r\n\r\nshort";
        let mut reader = BufReader::new(Cursor::new(raw.to_vec()));
        assert!(matches!(read_frame(&mut reader), Err(FrameError::Io(_))));
    }

    #[test]
    fn classify_routes_message_kinds() {
        let req =
            classify(&json!({"seq":1,"type":"request","command":"launch","arguments":{"a":1}}))
                .unwrap();
        match req {
            Incoming::Request {
                request_seq,
                command,
                arguments,
            } => {
                assert_eq!((request_seq, command.as_str()), (1, "launch"));
                assert_eq!(arguments["a"], 1);
            }
            other => panic!("expected request, got {:?}", other),
        }

        let resp = classify(&json!({
            "seq":2,"type":"response","request_seq":1,"success":false,
            "message":"boom","body":{"x":2}
        }))
        .unwrap();
        match resp {
            Incoming::Response {
                request_seq,
                success,
                message,
                body,
            } => {
                assert_eq!(request_seq, 1);
                assert!(!success);
                assert_eq!(message.as_deref(), Some("boom"));
                assert_eq!(body["x"], 2);
            }
            other => panic!("expected response, got {:?}", other),
        }

        let ev =
            classify(&json!({"seq":3,"type":"event","event":"stopped","body":{"reason":"step"}}))
                .unwrap();
        match ev {
            Incoming::Event { name, body } => {
                assert_eq!(name, "stopped");
                assert_eq!(body["reason"], "step");
            }
            other => panic!("expected event, got {:?}", other),
        }
    }

    /// Every unusable frame is an `Err`, never a panic - the pump logs and
    /// keeps reading.
    #[test]
    fn unusable_frames_are_recoverable_errors() {
        assert_eq!(
            classify(&json!({"type": "mystery"})),
            Err(ClassifyError::UnknownType("mystery".into()))
        );
        assert_eq!(
            classify(&json!({"type": 7})),
            Err(ClassifyError::MissingType)
        );
        assert_eq!(classify(&json!({})), Err(ClassifyError::MissingType));
        assert_eq!(classify(&json!([1, 2, 3])), Err(ClassifyError::MissingType));
        assert_eq!(
            classify(&json!({"type":"response"})),
            Err(ClassifyError::Malformed {
                kind: "response",
                detail: "missing or non-numeric 'request_seq'".into()
            })
        );
        assert_eq!(
            classify(&json!({"type":"request","seq":1})),
            Err(ClassifyError::Malformed {
                kind: "request",
                detail: "missing 'command'".into()
            })
        );
        assert_eq!(
            classify(&json!({"type":"request","command":"x"})),
            Err(ClassifyError::Malformed {
                kind: "request",
                detail: "missing or non-numeric 'seq'".into()
            })
        );
        assert_eq!(
            classify(&json!({"type":"event"})),
            Err(ClassifyError::Malformed {
                kind: "event",
                detail: "missing 'event'".into()
            })
        );
    }

    #[test]
    fn classify_errors_render_readable_messages() {
        assert!(ClassifyError::MissingType
            .to_string()
            .contains("no string 'type'"));
        assert!(ClassifyError::UnknownType("weird".into())
            .to_string()
            .contains("weird"));
        assert!(ClassifyError::Malformed {
            kind: "event",
            detail: "missing 'event'".into()
        }
        .to_string()
        .contains("malformed DAP event frame"));
    }

    /// A frame whose `type` is a non-string must not be mistaken for a
    /// classifiable message (the old `Option`-based decoder conflated the two).
    #[test]
    fn string_typed_seq_is_accepted() {
        let resp = classify(&json!({"type":"response","request_seq":"4","success":true})).unwrap();
        match resp {
            Incoming::Response { request_seq, .. } => assert_eq!(request_seq, 4),
            other => panic!("expected response, got {:?}", other),
        }
    }
}
