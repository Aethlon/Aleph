//! Minimal JSON-RPC 2.0 envelopes for the Model Context Protocol wire format.
//!
//! MCP frames are newline-delimited JSON objects: one request, response, or
//! notification per line. Only the fields HARU needs are modelled - unknown
//! fields are ignored rather than rejected so a server may extend the protocol.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// A call that expects exactly one response with the same `id`.
#[derive(Debug, Serialize, Deserialize)]
pub struct JsonRpcRequest {
    pub jsonrpc: String,
    pub id: u64,
    pub method: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub params: Option<Value>,
}

impl JsonRpcRequest {
    pub fn new(id: u64, method: &str, params: Option<Value>) -> Self {
        Self {
            jsonrpc: "2.0".to_string(),
            id,
            method: method.to_string(),
            params,
        }
    }
}

/// A one-way message: no `id`, and the peer must not answer it.
#[derive(Debug, Serialize, Deserialize)]
pub struct JsonRpcNotification {
    pub jsonrpc: String,
    pub method: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub params: Option<Value>,
}

impl JsonRpcNotification {
    pub fn new(method: &str, params: Option<Value>) -> Self {
        Self {
            jsonrpc: "2.0".to_string(),
            method: method.to_string(),
            params,
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct JsonRpcError {
    pub code: i64,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct JsonRpcResponse {
    pub jsonrpc: String,
    /// `None` for server-initiated notifications, which arrive interleaved
    /// with responses on the same stream.
    pub id: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<JsonRpcError>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_serializes_with_newline_ready_payload() {
        let req = JsonRpcRequest::new(7, "tools/list", None);
        let text = serde_json::to_string(&req).unwrap();
        assert_eq!(text, r#"{"jsonrpc":"2.0","id":7,"method":"tools/list"}"#);
    }

    #[test]
    fn request_keeps_params_when_present() {
        let req = JsonRpcRequest::new(1, "tools/call", Some(serde_json::json!({"name": "read"})));
        let value: Value = serde_json::to_value(&req).unwrap();
        assert_eq!(value["params"]["name"], "read");
    }

    #[test]
    fn notification_never_carries_an_id() {
        let note = JsonRpcNotification::new("notifications/initialized", None);
        let value = serde_json::to_value(&note).unwrap();
        assert_eq!(value["jsonrpc"], "2.0");
        assert_eq!(value["method"], "notifications/initialized");
        assert!(value.get("id").is_none(), "notification must omit id");
        assert!(value.get("params").is_none(), "no params means no key");
    }

    #[test]
    fn response_without_id_is_read_as_a_notification() {
        let resp: JsonRpcResponse = serde_json::from_str(
            r#"{"jsonrpc":"2.0","method":"notifications/tools/list_changed"}"#,
        )
        .unwrap();
        assert!(resp.id.is_none());
        assert!(resp.result.is_none());
        assert!(resp.error.is_none());
    }

    #[test]
    fn error_response_round_trips() {
        let raw =
            r#"{"jsonrpc":"2.0","id":3,"error":{"code":-32601,"message":"Method not found"}}"#;
        let resp: JsonRpcResponse = serde_json::from_str(raw).unwrap();
        assert_eq!(resp.id, Some(3));
        let err = resp.error.expect("error payload");
        assert_eq!(err.code, -32601);
        assert_eq!(err.message, "Method not found");
        assert!(resp.result.is_none());
    }

    #[test]
    fn unknown_fields_are_tolerated() {
        let resp: JsonRpcResponse =
            serde_json::from_str(r#"{"jsonrpc":"2.0","id":1,"result":{},"meta":{"x":1}}"#).unwrap();
        assert_eq!(resp.id, Some(1));
    }
}
