//! Wire protocol shared with the Go relay. See `docs/PROTOCOL.md`.

use serde::{Deserialize, Serialize};

pub const PROTOCOL_VERSION: u8 = 1;
pub const PROTOCOL_HEADER: &str = "X-Aethlon-Protocol";

pub const KIND_DATA: u8 = 1;
pub const KIND_END: u8 = 2;
pub const KIND_WS_TEXT: u8 = 3;
pub const KIND_WS_BINARY: u8 = 4;
pub const KIND_WS_CLOSE: u8 = 5;
pub const MAX_CLOSE_REASON: usize = 123;

/// A header is serialized as a two-element JSON array `[name, value]`.
pub type HeaderPair = (String, String);

/// Public tunnel metadata returned by the relay and cached locally.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct TunnelInfo {
    pub id: String,
    #[serde(default)]
    pub device_id: String,
    #[serde(default)]
    pub user_id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub service: String,
    pub local_port: u16,
    #[serde(default)]
    pub local_destination: String,
    #[serde(default = "default_access")]
    pub access: String,
    #[serde(default)]
    pub visibility: String,
    pub url: String,
    #[serde(default)]
    pub endpoint: String,
    #[serde(default)]
    pub host_endpoint: String,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub revoked_at: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ServiceInfo {
    pub name: String,
    #[serde(default = "default_protocol")]
    pub protocol: String,
    pub local_port: u16,
    #[serde(default = "default_access")]
    pub visibility: String,
    #[serde(default)]
    pub destination: String,
    #[serde(default)]
    pub state: String,
}

fn default_protocol() -> String {
    "http".to_string()
}

fn default_access() -> String {
    "private".to_string()
}

impl TunnelInfo {
    /// Local destination string shown in CLI output.
    pub fn local_destination(&self) -> String {
        if self.local_destination.is_empty() {
            format!("127.0.0.1:{}", self.local_port)
        } else {
            self.local_destination.clone()
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum StreamMode {
    Http,
    Ws,
}

/// Messages sent by the relay on the control WebSocket.
///
/// This type intentionally does not implement `Debug`: `Request` carries a
/// single-use ticket that must never be logged.
#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerControl {
    Hello {
        protocol: u8,
        device_id: String,
        heartbeat_interval_ms: u64,
        #[serde(default)]
        server_time: String,
        #[serde(default)]
        probe: bool,
        #[serde(default)]
        tunnels: Vec<TunnelInfo>,
        #[serde(default)]
        services: Vec<ServiceInfo>,
    },
    Request {
        request_id: String,
        tunnel_id: String,
        ticket: String,
        mode: StreamMode,
        #[serde(default)]
        method: Option<String>,
        #[serde(default)]
        path: Option<String>,
        #[serde(default)]
        scheme: Option<String>,
        #[serde(default)]
        remote_addr: Option<String>,
        #[serde(default)]
        headers: Vec<HeaderPair>,
    },
    Cancel {
        request_id: String,
    },
    TunnelClosed {
        tunnel_id: String,
        #[serde(default)]
        reason: Option<String>,
    },
    TunnelCreated {
        tunnel_id: String,
        #[serde(default)]
        service: String,
        local_port: u16,
        #[serde(default)]
        url: String,
    },
    ServiceRequest {
        request_id: String,
        service: String,
        #[serde(default)]
        visibility: String,
    },
    Ping {
        #[serde(default)]
        ts: u64,
    },
    Error {
        code: String,
        message: String,
    },
}

/// Messages sent by the connector on the control WebSocket.
#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientControl {
    Hello {
        protocol: u8,
        connector_version: String,
        device_name: String,
        os: String,
        arch: String,
    },
    Pong {
        ts: u64,
    },
    ServiceAck {
        request_id: String,
        service: String,
        local_port: u16,
        protocol: String,
    },
    ServiceReject {
        request_id: String,
        code: String,
        message: String,
    },
    Status {
        state: String,
    },
    RequestRejected {
        request_id: String,
        status: u16,
        code: String,
        message: String,
    },
    Error {
        code: String,
        message: String,
    },
}

/// First JSON message the relay sends on a data WebSocket.
#[derive(Debug, Deserialize)]
pub struct OpenMessage {
    #[serde(rename = "type")]
    pub kind: String,
    pub request_id: String,
    #[serde(default)]
    pub mode: String,
}

/// JSON metadata messages sent by the connector on a data WebSocket.
#[derive(Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum StreamMessage {
    Response {
        status: u16,
        headers: Vec<HeaderPair>,
    },
    WsReady {
        status: u16,
        headers: Vec<HeaderPair>,
    },
    Error {
        status: u16,
        code: String,
        message: String,
    },
}

/// Build a binary HTTP DATA frame.
pub fn data_frame(payload: &[u8]) -> Vec<u8> {
    let mut frame = Vec::with_capacity(payload.len() + 1);
    frame.push(KIND_DATA);
    frame.extend_from_slice(payload);
    frame
}

/// Build a binary HTTP END frame.
pub fn end_frame() -> Vec<u8> {
    vec![KIND_END]
}

/// Build a WebSocket text/binary frame.
pub fn ws_frame(kind: u8, payload: &[u8]) -> Vec<u8> {
    let mut frame = Vec::with_capacity(payload.len() + 1);
    frame.push(kind);
    frame.extend_from_slice(payload);
    frame
}

/// Build a WebSocket close frame carrying a 16-bit code and UTF-8 reason.
pub fn ws_close_frame(code: u16, reason: &str) -> Vec<u8> {
    let mut reason_bytes = reason.as_bytes();
    if reason_bytes.len() > MAX_CLOSE_REASON {
        let mut n = MAX_CLOSE_REASON;
        while n > 0 && !reason.is_char_boundary(n) {
            n -= 1;
        }
        reason_bytes = &reason_bytes[..n];
    }
    let mut frame = Vec::with_capacity(3 + reason_bytes.len());
    frame.push(KIND_WS_CLOSE);
    frame.extend_from_slice(&code.to_be_bytes());
    frame.extend_from_slice(reason_bytes);
    frame
}

/// Parse a WebSocket close payload (`[u16 code][reason]`).
pub fn parse_ws_close(payload: &[u8]) -> (u16, String) {
    if payload.len() < 2 {
        return (1000, String::new());
    }
    let code = u16::from_be_bytes([payload[0], payload[1]]);
    let reason = String::from_utf8_lossy(&payload[2..]).to_string();
    (code, reason)
}

/// Parse the JSON metadata type without deserializing sensitive payloads.
#[derive(Deserialize)]
pub struct MessageType {
    #[serde(rename = "type")]
    pub kind: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_control_parses_request_with_tuple_headers() {
        let raw = r#"{"type":"request","request_id":"req_1","tunnel_id":"abcd-efgh","ticket":"act_x","mode":"http","method":"POST","path":"/a?b=1","headers":[["Content-Type","text/plain"]]}"#;
        let msg: ServerControl = serde_json::from_str(raw).unwrap();
        match msg {
            ServerControl::Request {
                request_id,
                mode,
                method,
                headers,
                ..
            } => {
                assert_eq!(request_id, "req_1");
                assert_eq!(mode, StreamMode::Http);
                assert_eq!(method.as_deref(), Some("POST"));
                assert_eq!(headers[0], ("Content-Type".into(), "text/plain".into()));
            }
            _ => panic!("wrong variant"),
        }
    }

    #[test]
    fn stream_messages_match_relay_contract() {
        let ready = serde_json::to_value(StreamMessage::WsReady {
            status: 101,
            headers: vec![("Sec-WebSocket-Protocol".into(), "chat".into())],
        })
        .unwrap();
        assert_eq!(ready["type"], "ws_ready");
        assert_eq!(ready["headers"][0][0], "Sec-WebSocket-Protocol");
        let err = serde_json::to_value(StreamMessage::Error {
            status: 502,
            code: "upstream_unreachable".into(),
            message: "unavailable".into(),
        })
        .unwrap();
        assert_eq!(err["type"], "error");
    }

    #[test]
    fn close_frames_round_trip() {
        let frame = ws_close_frame(1001, "going away");
        assert_eq!(frame[0], KIND_WS_CLOSE);
        let (code, reason) = parse_ws_close(&frame[1..]);
        assert_eq!(code, 1001);
        assert_eq!(reason, "going away");
    }
}
