//! Connector adapters: pure request builders (testable without network) plus
//! one bounded reqwest executor shared by every kind.

mod common;
mod composio;
mod email;
mod github;
mod http;
mod linear;
mod notion;
mod slack;
mod sms;
mod webhook;

use crate::connectors::net::{redact_secrets, MAX_RESPONSE_BYTES, REQUEST_TIMEOUT_SECS};
use once_cell::sync::Lazy;
use serde_json::Value;
use std::collections::BTreeMap;
use std::time::Duration;

pub type SecretMap = BTreeMap<String, String>;

#[derive(Debug, Clone, PartialEq)]
pub enum RequestBody {
    None,
    Json(Value),
    Form(Vec<(String, String)>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct RequestSpec {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: RequestBody,
}

#[derive(Debug, Clone)]
pub struct ExecutedResponse {
    pub status: u16,
    pub body: Value,
    pub truncated: bool,
    pub bytes: usize,
}

/// Validate an optional `headers` config value (object or JSON object string)
/// without sending anything. Used by connector config validation.
pub fn validate_headers_config(config: &Value) -> Result<(), String> {
    common::parse_config_headers(config).map(|_| ())
}

/// Build the HTTP request for one connector action. Pure: no network and no
/// secret logging. Adapter tests call this directly.
pub fn build_request(
    kind: &str,
    config: &Value,
    secrets: &SecretMap,
    action: &str,
    params: &Value,
) -> Result<RequestSpec, String> {
    let action = action.trim().to_ascii_lowercase();
    if action.is_empty() {
        return Err("Connector action is required.".to_string());
    }
    let empty = serde_json::json!({});
    let params = match params {
        Value::Null => &empty,
        Value::Object(_) => params,
        _ => return Err("Connector call params must be a JSON object.".to_string()),
    };
    match kind.trim().to_ascii_lowercase().as_str() {
        "github" => github::build(config, secrets, &action, params),
        "linear" => linear::build(config, secrets, &action, params),
        "notion" => notion::build(config, secrets, &action, params),
        "slack" => slack::build(config, secrets, &action, params),
        "email" => email::build(config, secrets, &action, params),
        "sms" => sms::build(config, secrets, &action, params),
        "webhook" => webhook::build(config, secrets, &action, params),
        "composio" => composio::build(config, secrets, &action, params),
        "http" => http::build(config, secrets, &action, params),
        other => Err(format!("Unknown connector kind '{other}'.")),
    }
}

static HTTP_CLIENT: Lazy<reqwest::Client> = Lazy::new(|| {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(REQUEST_TIMEOUT_SECS))
        // Redirects are not followed: a public URL must not be able to bounce
        // the request to a metadata/loopback address after our host check.
        .redirect(reqwest::redirect::Policy::none())
        .user_agent("Haru-Connectors/0.1")
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
});

fn secret_values(secrets: &SecretMap) -> Vec<String> {
    secrets.values().cloned().collect()
}

/// Execute a built request with the shared 20s timeout and 64 KiB response cap.
/// Errors are redacted so a stored secret can never leak through a transport
/// error or URL echo.
pub async fn execute_spec(
    spec: &RequestSpec,
    secrets: &SecretMap,
) -> Result<ExecutedResponse, String> {
    let values = secret_values(secrets);
    let method = reqwest::Method::from_bytes(spec.method.as_bytes())
        .map_err(|_| format!("Invalid HTTP method '{}'.", spec.method))?;
    let mut request = HTTP_CLIENT.request(method, &spec.url);
    for (name, value) in &spec.headers {
        request = request.header(name.as_str(), value.as_str());
    }
    match &spec.body {
        RequestBody::None => {}
        RequestBody::Json(value) => {
            request = request.json(value);
        }
        RequestBody::Form(pairs) => {
            request = request.form(pairs);
        }
    }
    let mut response = request
        .send()
        .await
        .map_err(|error| redact_secrets(&format!("Connector request failed: {error}"), &values))?;
    let status = response.status().as_u16();
    let mut bytes: Vec<u8> = Vec::new();
    let mut truncated = false;
    loop {
        match response.chunk().await {
            Ok(Some(chunk)) => {
                if bytes.len() >= MAX_RESPONSE_BYTES {
                    truncated = true;
                    break;
                }
                let remaining = MAX_RESPONSE_BYTES - bytes.len();
                if chunk.len() > remaining {
                    bytes.extend_from_slice(&chunk[..remaining]);
                    truncated = true;
                    break;
                }
                bytes.extend_from_slice(&chunk);
            }
            Ok(None) => break,
            Err(error) => {
                return Err(redact_secrets(
                    &format!("Could not read connector response: {error}"),
                    &values,
                ))
            }
        }
    }
    let byte_len = bytes.len();
    let text = String::from_utf8_lossy(&bytes).to_string();
    let body = if truncated {
        Value::String(text)
    } else if text.trim().is_empty() {
        Value::Null
    } else {
        serde_json::from_str::<Value>(&text).unwrap_or(Value::String(text))
    };
    Ok(ExecutedResponse {
        status,
        body,
        truncated,
        bytes: byte_len,
    })
}

fn extract_error_message(body: &Value) -> Option<String> {
    let text = match body {
        Value::Object(map) => {
            for key in ["message", "error_description", "detail", "error", "errors"] {
                match map.get(key) {
                    Some(Value::String(s)) if !s.trim().is_empty() => return Some(s.clone()),
                    Some(Value::Object(inner)) => {
                        if let Some(message) = inner.get("message").and_then(|v| v.as_str()) {
                            if !message.trim().is_empty() {
                                return Some(message.to_string());
                            }
                        }
                    }
                    Some(Value::Array(items)) => {
                        if let Some(first) = items.first() {
                            if let Some(message) = first.get("message").and_then(|v| v.as_str()) {
                                if !message.trim().is_empty() {
                                    return Some(message.to_string());
                                }
                            }
                            if let Some(s) = first.as_str() {
                                if !s.trim().is_empty() {
                                    return Some(s.to_string());
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
            None
        }
        Value::String(s) if !s.trim().is_empty() => Some(s.clone()),
        _ => None,
    }?;
    Some(crate::connectors::net::truncate_chars(text.trim(), 300))
}

/// Normalize a provider response into `(ok, error)`. HTTP non-2xx is always a
/// failure; Slack's `{ok:false}` and Linear's GraphQL `errors` array are also
/// surfaced as failures even on HTTP 200.
pub fn response_ok(kind: &str, status: u16, body: &Value) -> (bool, Option<String>) {
    let status_ok = (200..300).contains(&status);
    let mut ok = status_ok;
    let mut error = if status_ok {
        None
    } else {
        match extract_error_message(body) {
            Some(message) => Some(format!("HTTP {status}: {message}")),
            None => Some(format!("HTTP {status}")),
        }
    };
    match kind.trim().to_ascii_lowercase().as_str() {
        "slack" => {
            if body.get("ok").and_then(Value::as_bool) == Some(false) {
                ok = false;
                let detail = body
                    .get("error")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown error");
                error = Some(format!("Slack API error: {detail}"));
            }
        }
        "linear" => {
            if let Some(errors) = body.get("errors").and_then(Value::as_array) {
                if !errors.is_empty() {
                    ok = false;
                    let messages: Vec<String> = errors
                        .iter()
                        .filter_map(|item| {
                            item.get("message")
                                .and_then(Value::as_str)
                                .map(str::to_string)
                        })
                        .collect();
                    let detail = if messages.is_empty() {
                        "unknown error".to_string()
                    } else {
                        messages.join("; ")
                    };
                    error = Some(format!(
                        "Linear GraphQL error: {}",
                        crate::connectors::net::truncate_chars(&detail, 300)
                    ));
                }
            }
        }
        _ => {}
    }
    (ok, error)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn secrets(pairs: &[(&str, &str)]) -> SecretMap {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn response_ok_handles_http_slack_and_linear_errors() {
        assert_eq!(response_ok("github", 200, &json!({"id": 1})).0, true);
        let (ok, error) = response_ok("github", 404, &json!({"message": "Not Found"}));
        assert!(!ok);
        assert_eq!(error.as_deref(), Some("HTTP 404: Not Found"));

        let (ok, error) = response_ok(
            "slack",
            200,
            &json!({"ok": false, "error": "channel_not_found"}),
        );
        assert!(!ok);
        assert_eq!(error.as_deref(), Some("Slack API error: channel_not_found"));

        let (ok, error) = response_ok(
            "linear",
            200,
            &json!({"errors": [{"message": "Team not found"}]}),
        );
        assert!(!ok);
        assert_eq!(
            error.as_deref(),
            Some("Linear GraphQL error: Team not found")
        );
    }

    #[test]
    fn build_request_rejects_unknown_kind_and_non_object_params() {
        let config = json!({});
        let secrets = secrets(&[]);
        assert!(build_request("nope", &config, &secrets, "test", &json!({})).is_err());
        assert!(build_request("github", &config, &secrets, "test", &json!([1, 2])).is_err());
        assert!(build_request("github", &config, &secrets, " ", &json!({})).is_err());
    }
}
