//! Native bridge for the desktop Aleph Cloud (Mode B) surface.
//!
//! The webview never holds the Aleph access token and never chooses an origin.
//! Every request goes through the fixed trusted dashboard origin
//! (`https://aleph.aethlon.xyz`), carries the session token only in the
//! `Authorization` header, and is built from a closed allowlist of the routes
//! the cloud Agent Window actually uses:
//!
//! - `GET    /api/cloud/threads`
//! - `GET    /api/cloud/threads/{id}`
//! - `POST   /api/cloud/threads`
//! - `POST   /api/cloud/threads/{id}/messages`
//! - `POST   /api/cloud/runs/{id}/cancel`
//! - `POST   /api/cloud/approvals/{id}/decide`
//! - `GET    /api/cloud/bots`
//! - `GET    /api/cloud/status`
//! - `GET    /api/cloud/automations`
//! - `POST   /api/cloud/automations`
//! - `PATCH  /api/cloud/automations/{id}`
//! - `POST   /api/cloud/automations/{id}/run`
//! - `DELETE /api/cloud/automations/{id}`
//!
//! and one event stream, `GET /api/cloud/events?bus=run.event`, opened natively
//! with the same bearer header and forwarded to the webview as
//! `haru:aleph-cloud-event`. There is no token query parameter, no arbitrary
//! URL/path/method/header forwarding, and no credential ever crosses into the
//! renderer, an error string, or a log line.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use futures::StreamExt;
use lazy_static::lazy_static;
use reqwest::redirect::Policy;
use reqwest::Method;
use serde::Serialize;
use serde_json::{Map, Value};
use tauri::{AppHandle, Emitter};

/// Trusted production dashboard origin (same origin as `aleph_theme`).
const DASHBOARD_BASE_URL: &str = "https://aleph.aethlon.xyz";

/// Release builds always talk to the trusted production dashboard origin.
/// Debug builds may opt into the local loopback dashboard for development.
#[cfg(any(debug_assertions, test))]
const DEBUG_BASE_URL_ENV: &str = "HARU_ALEPH_CLOUD_BASE_URL";

fn parse_debug_loopback_origin(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_end_matches('/');
    match trimmed {
        "http://127.0.0.1:3000" | "http://localhost:3000" => Some(trimmed.to_string()),
        _ => None,
    }
}

fn dashboard_base_url() -> String {
    #[cfg(any(debug_assertions, test))]
    {
        if let Ok(raw) = std::env::var(DEBUG_BASE_URL_ENV) {
            if let Some(origin) = parse_debug_loopback_origin(&raw) {
                return origin;
            }
        }
    }
    DASHBOARD_BASE_URL.to_string()
}
const EVENTS_PATH: &str = "/api/cloud/events";
const ALLOWED_EVENT_BUS: &str = "run.event";
/// Tauri event carrying one parsed cloud event frame.
pub const CLOUD_EVENT_NAME: &str = "haru:aleph-cloud-event";

const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
const STREAM_HEADER_TIMEOUT: Duration = Duration::from_secs(20);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const STREAM_RETRY_DELAY: Duration = Duration::from_secs(3);
const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
const MAX_ERROR_CHARS: usize = 300;
const MAX_ID_BYTES: usize = 128;
const MAX_TITLE_CHARS: usize = 200;
const MAX_CONTENT_CHARS: usize = 64_000;
const MAX_AUTOMATION_NAME_CHARS: usize = 200;
const MAX_AUTOMATION_PROMPT_CHARS: usize = 20_000;
const MIN_AUTOMATION_INTERVAL_MINUTES: u64 = 15;
const MAX_AUTOMATION_INTERVAL_MINUTES: u64 = 60 * 24 * 366;
const MAX_SSE_LINE_BYTES: usize = 64 * 1024;
const MAX_SSE_DATA_LINES: usize = 256;

lazy_static! {
    static ref EVENT_STREAMS: Mutex<HashMap<String, Arc<AtomicBool>>> = Mutex::new(HashMap::new());
}

fn event_streams() -> std::sync::MutexGuard<'static, HashMap<String, Arc<AtomicBool>>> {
    EVENT_STREAMS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/* ------------------------------------------------------------------------- */
/* Allowlisted request construction                                           */
/* ------------------------------------------------------------------------- */

#[derive(Debug, Clone, PartialEq)]
struct CloudRequest {
    method: Method,
    path: String,
    body: Option<Value>,
}

impl CloudRequest {
    fn get(path: impl Into<String>) -> Self {
        Self {
            method: Method::GET,
            path: path.into(),
            body: None,
        }
    }

    fn post(path: impl Into<String>, body: Option<Value>) -> Self {
        Self {
            method: Method::POST,
            path: path.into(),
            body,
        }
    }

    fn patch(path: impl Into<String>, body: Option<Value>) -> Self {
        Self {
            method: Method::PATCH,
            path: path.into(),
            body,
        }
    }

    fn delete(path: impl Into<String>) -> Self {
        Self {
            method: Method::DELETE,
            path: path.into(),
            body: None,
        }
    }
}

fn validate_id(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > MAX_ID_BYTES
        || !trimmed
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
    {
        return Err("Invalid cloud request id.".to_string());
    }
    Ok(trimmed.to_string())
}

fn validate_subscription_id(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.len() < 8
        || trimmed.len() > 64
        || !trimmed
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
    {
        return Err("Invalid cloud subscription id.".to_string());
    }
    Ok(trimmed.to_string())
}

fn validate_bus(bus: &str) -> Result<&'static str, String> {
    if bus == ALLOWED_EVENT_BUS {
        Ok(ALLOWED_EVENT_BUS)
    } else {
        Err("This cloud event stream is not allowed.".to_string())
    }
}

fn validate_mode(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > 64
        || !trimmed
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
    {
        return Err("Invalid cloud thread mode.".to_string());
    }
    Ok(trimmed.to_string())
}

fn first_id(args: &Map<String, Value>, keys: &[&str]) -> Result<String, String> {
    for key in keys {
        match args.get(*key) {
            None | Some(Value::Null) => continue,
            Some(Value::String(text)) => return validate_id(text),
            Some(_) => return Err("Invalid cloud request id.".to_string()),
        }
    }
    Err("Missing cloud request id.".to_string())
}

fn optional_id(args: &Map<String, Value>, key: &str) -> Result<Option<String>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) if text.trim().is_empty() => Ok(None),
        Some(Value::String(text)) => validate_id(text).map(Some),
        Some(_) => Err("Invalid cloud request id.".to_string()),
    }
}

fn required_string<'a>(args: &'a Map<String, Value>, keys: &[&str]) -> Result<&'a str, String> {
    for key in keys {
        match args.get(*key) {
            None | Some(Value::Null) => continue,
            Some(Value::String(text)) => return Ok(text),
            Some(_) => return Err("Invalid cloud request field.".to_string()),
        }
    }
    Err("Missing cloud request field.".to_string())
}

fn thread_create_body(input: &Map<String, Value>) -> Result<Value, String> {
    let mut body = Map::new();

    if let Some(value) = input.get("title") {
        match value {
            Value::Null => {}
            Value::String(text) => {
                let trimmed = text.trim();
                if trimmed.chars().count() > MAX_TITLE_CHARS {
                    return Err("Invalid cloud thread title.".to_string());
                }
                body.insert("title".to_string(), Value::String(trimmed.to_string()));
            }
            _ => return Err("Invalid cloud thread title.".to_string()),
        }
    }
    if let Some(bot_id) = optional_id(input, "botId")? {
        body.insert("botId".to_string(), Value::String(bot_id));
    }
    if let Some(value) = input.get("mode") {
        match value {
            Value::Null => {}
            Value::String(text) if text.trim().is_empty() => {}
            Value::String(text) => {
                body.insert("mode".to_string(), Value::String(validate_mode(text)?));
            }
            _ => return Err("Invalid cloud thread mode.".to_string()),
        }
    }
    if let Some(project_id) = optional_id(input, "projectId")? {
        body.insert("projectId".to_string(), Value::String(project_id));
    }
    if let Some(workspace_id) = optional_id(input, "workspaceId")? {
        body.insert("workspaceId".to_string(), Value::String(workspace_id));
    }
    if let Some(value) = input.get("executor") {
        match value {
            Value::Null => {}
            Value::String(text) => match text.trim() {
                "cloud" => {
                    body.insert("executor".to_string(), Value::String("cloud".to_string()));
                }
                "desktop" => {
                    body.insert("executor".to_string(), Value::String("desktop".to_string()));
                }
                _ => return Err("Invalid cloud thread executor.".to_string()),
            },
            _ => return Err("Invalid cloud thread executor.".to_string()),
        }
    }

    Ok(Value::Object(body))
}

fn validate_uuid(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    let bytes = trimmed.as_bytes();
    let valid = bytes.len() == 36
        && bytes.iter().enumerate().all(|(index, byte)| {
            if matches!(index, 8 | 13 | 18 | 23) {
                *byte == b'-'
            } else {
                byte.is_ascii_hexdigit()
            }
        });
    if !valid {
        return Err("Invalid cloud automation request id.".to_string());
    }
    Ok(trimmed.to_string())
}

fn automation_field<'a>(input: &'a Map<String, Value>, keys: &[&str]) -> Option<&'a Value> {
    keys.iter().find_map(|key| input.get(*key))
}

fn automation_name(value: &Value) -> Result<String, String> {
    match value {
        Value::String(text) => {
            let trimmed = text.trim();
            if trimmed.is_empty() || trimmed.chars().count() > MAX_AUTOMATION_NAME_CHARS {
                return Err("Invalid cloud automation name.".to_string());
            }
            Ok(trimmed.to_string())
        }
        _ => Err("Invalid cloud automation name.".to_string()),
    }
}

fn automation_prompt(value: &Value) -> Result<String, String> {
    match value {
        Value::String(text) => {
            if text.trim().is_empty() || text.chars().count() > MAX_AUTOMATION_PROMPT_CHARS {
                return Err("Invalid cloud automation prompt.".to_string());
            }
            Ok(text.clone())
        }
        _ => Err("Invalid cloud automation prompt.".to_string()),
    }
}

fn automation_bot_id(value: &Value) -> Result<String, String> {
    match value {
        Value::String(text) => {
            validate_id(text).map_err(|_| "Invalid cloud automation bot id.".to_string())
        }
        _ => Err("Invalid cloud automation bot id.".to_string()),
    }
}

fn automation_interval_minutes(value: &Value) -> Result<Value, String> {
    match value {
        Value::Null => Ok(Value::Null),
        Value::Number(number) => match number.as_u64() {
            Some(minutes)
                if minutes >= MIN_AUTOMATION_INTERVAL_MINUTES
                    && minutes <= MAX_AUTOMATION_INTERVAL_MINUTES =>
            {
                Ok(Value::Number(minutes.into()))
            }
            _ => Err("Invalid cloud automation interval.".to_string()),
        },
        _ => Err("Invalid cloud automation interval.".to_string()),
    }
}

fn automation_enabled(value: &Value) -> Result<bool, String> {
    match value {
        Value::Bool(enabled) => Ok(*enabled),
        _ => Err("Invalid cloud automation enabled flag.".to_string()),
    }
}

fn automation_create_body(input: &Map<String, Value>) -> Result<Value, String> {
    let name = automation_name(
        input
            .get("name")
            .ok_or_else(|| "Missing cloud automation name.".to_string())?,
    )?;
    let prompt = automation_prompt(
        input
            .get("prompt")
            .ok_or_else(|| "Missing cloud automation prompt.".to_string())?,
    )?;
    let bot_id = automation_bot_id(
        automation_field(input, &["bot_id", "botId"])
            .ok_or_else(|| "Missing cloud automation bot id.".to_string())?,
    )?;
    let interval_minutes = automation_interval_minutes(
        automation_field(input, &["interval_minutes", "intervalMinutes"]).unwrap_or(&Value::Null),
    )?;
    let enabled = match input.get("enabled") {
        Some(value) => automation_enabled(value)?,
        None => true,
    };

    let mut body = Map::new();
    body.insert("name".to_string(), Value::String(name));
    body.insert("prompt".to_string(), Value::String(prompt));
    body.insert("bot_id".to_string(), Value::String(bot_id));
    body.insert("interval_minutes".to_string(), interval_minutes);
    body.insert("enabled".to_string(), Value::Bool(enabled));
    Ok(Value::Object(body))
}

fn automation_update_body(input: &Map<String, Value>) -> Result<Value, String> {
    let mut body = Map::new();

    if let Some(value) = input.get("name") {
        body.insert("name".to_string(), Value::String(automation_name(value)?));
    }
    if let Some(value) = input.get("prompt") {
        body.insert(
            "prompt".to_string(),
            Value::String(automation_prompt(value)?),
        );
    }
    if let Some(value) = automation_field(input, &["bot_id", "botId"]) {
        body.insert(
            "bot_id".to_string(),
            Value::String(automation_bot_id(value)?),
        );
    }
    if let Some(value) = automation_field(input, &["interval_minutes", "intervalMinutes"]) {
        body.insert(
            "interval_minutes".to_string(),
            automation_interval_minutes(value)?,
        );
    }
    if let Some(value) = input.get("enabled") {
        body.insert(
            "enabled".to_string(),
            Value::Bool(automation_enabled(value)?),
        );
    }

    if body.is_empty() {
        return Err("Missing cloud automation input.".to_string());
    }
    Ok(Value::Object(body))
}

fn parse_route(command: &str, args: &Value) -> Result<CloudRequest, String> {
    let empty = Map::new();
    let args = match args {
        Value::Null => &empty,
        Value::Object(map) => map,
        _ => return Err("Invalid cloud request arguments.".to_string()),
    };

    match command {
        "thread_list" => Ok(CloudRequest::get("/api/cloud/threads")),
        "bot_list" => Ok(CloudRequest::get("/api/cloud/bots")),
        "cloud_status" => Ok(CloudRequest::get("/api/cloud/status")),
        "automation_list" => Ok(CloudRequest::get("/api/cloud/automations")),
        "automation_create" => {
            let input = match args.get("input") {
                Some(Value::Object(map)) => map,
                _ => return Err("Missing cloud automation input.".to_string()),
            };
            Ok(CloudRequest::post(
                "/api/cloud/automations",
                Some(automation_create_body(input)?),
            ))
        }
        "automation_update" => {
            let id = first_id(args, &["automationId", "automation_id", "id"])?;
            let input = match args.get("input") {
                Some(Value::Object(map)) => map,
                _ => return Err("Missing cloud automation input.".to_string()),
            };
            Ok(CloudRequest::patch(
                format!("/api/cloud/automations/{id}"),
                Some(automation_update_body(input)?),
            ))
        }
        "automation_run" => {
            let id = first_id(args, &["automationId", "automation_id", "id"])?;
            let request_id = required_string(args, &["requestId", "request_id"])?;
            let request_id = validate_uuid(request_id)?;
            Ok(CloudRequest::post(
                format!("/api/cloud/automations/{id}/run"),
                Some(serde_json::json!({ "request_id": request_id })),
            ))
        }
        "automation_delete" => {
            let id = first_id(args, &["automationId", "automation_id", "id"])?;
            Ok(CloudRequest::delete(format!("/api/cloud/automations/{id}")))
        }
        "thread_get" => {
            let id = first_id(args, &["threadId", "id"])?;
            Ok(CloudRequest::get(format!("/api/cloud/threads/{id}")))
        }
        "thread_create" => {
            let input = match args.get("input") {
                Some(Value::Object(map)) => map,
                _ => return Err("Missing cloud thread input.".to_string()),
            };
            Ok(CloudRequest::post(
                "/api/cloud/threads",
                Some(thread_create_body(input)?),
            ))
        }
        "thread_message_send" => {
            let id = first_id(args, &["threadId", "id"])?;
            let content = required_string(args, &["content", "message"])?;
            if content.trim().is_empty() || content.chars().count() > MAX_CONTENT_CHARS {
                return Err("Invalid cloud message content.".to_string());
            }
            let mut body = Map::new();
            body.insert("content".to_string(), Value::String(content.to_string()));
            if let Some(bot_id) = optional_id(args, "botId")? {
                body.insert("botId".to_string(), Value::String(bot_id));
            }
            Ok(CloudRequest::post(
                format!("/api/cloud/threads/{id}/messages"),
                Some(Value::Object(body)),
            ))
        }
        "run_cancel" => {
            let id = first_id(args, &["runId", "id"])?;
            Ok(CloudRequest::post(
                format!("/api/cloud/runs/{id}/cancel"),
                None,
            ))
        }
        "evo_telemetry_batch" => {
            let payload = args
                .get("payload")
                .cloned()
                .ok_or_else(|| "Missing EVO telemetry payload.".to_string())?;
            Ok(CloudRequest::post(
                "/api/evo/telemetry/batch",
                Some(payload),
            ))
        }
        "evo_outcome_submit" => {
            let payload = args
                .get("payload")
                .cloned()
                .ok_or_else(|| "Missing EVO outcome payload.".to_string())?;
            Ok(CloudRequest::post("/api/evo/outcomes", Some(payload)))
        }
        "evo_feedback_submit" => {
            let payload = args
                .get("payload")
                .cloned()
                .ok_or_else(|| "Missing EVO feedback payload.".to_string())?;
            Ok(CloudRequest::post("/api/evo/feedback", Some(payload)))
        }
        "evo_strategies_fetch" => Ok(CloudRequest::get("/api/evo/strategies")),
        "evo_manifest_fetch" => Ok(CloudRequest::get("/api/evo/manifest")),
        "evo_telemetry_delete" => Ok(CloudRequest::delete("/api/evo/telemetry/me")),
        "approval_decide" => {
            let id = first_id(args, &["approvalId", "id"])?;
            let decision = match args.get("decision") {
                Some(Value::String(text)) => match text.as_str() {
                    "approved" => "approved",
                    "denied" => "denied",
                    _ => return Err("Invalid cloud approval decision.".to_string()),
                },
                None | Some(Value::Null) => match args.get("approved") {
                    Some(Value::Bool(true)) => "approved",
                    Some(Value::Bool(false)) => "denied",
                    _ => return Err("Missing cloud approval decision.".to_string()),
                },
                Some(_) => return Err("Invalid cloud approval decision.".to_string()),
            };
            Ok(CloudRequest::post(
                format!("/api/cloud/approvals/{id}/decide"),
                Some(serde_json::json!({ "decision": decision })),
            ))
        }
        _ => Err("This cloud command is not allowed.".to_string()),
    }
}

/* ------------------------------------------------------------------------- */
/* Fixed-origin HTTP client                                                   */
/* ------------------------------------------------------------------------- */

fn truncate_chars(value: &str, max: usize) -> String {
    if value.chars().count() <= max {
        value.to_string()
    } else {
        format!("{}...", value.chars().take(max).collect::<String>())
    }
}

fn redact_secret(value: &str, secret: &str) -> String {
    if secret.is_empty() {
        value.to_string()
    } else {
        value.replace(secret, "[redacted]")
    }
}

fn request_client() -> Result<&'static reqwest::Client, String> {
    static CLIENT: OnceLock<Result<reqwest::Client, ()>> = OnceLock::new();
    match CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            // Never follow a redirect with the bearer header attached.
            .redirect(Policy::none())
            .timeout(REQUEST_TIMEOUT)
            .connect_timeout(CONNECT_TIMEOUT)
            .user_agent(format!("haru-desktop/{}", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|_| ())
    }) {
        Ok(client) => Ok(client),
        Err(()) => Err("Could not create the Aleph cloud HTTP client.".to_string()),
    }
}

fn stream_client() -> Result<&'static reqwest::Client, String> {
    static CLIENT: OnceLock<Result<reqwest::Client, ()>> = OnceLock::new();
    match CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .redirect(Policy::none())
            // No total timeout: this client carries the long-lived SSE stream.
            .connect_timeout(CONNECT_TIMEOUT)
            .user_agent(format!("haru-desktop/{}", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|_| ())
    }) {
        Ok(client) => Ok(client),
        Err(()) => Err("Could not create the Aleph cloud event client.".to_string()),
    }
}

async fn read_limited_body(mut response: reqwest::Response) -> Result<Vec<u8>, String> {
    if let Some(length) = response.content_length() {
        if length > MAX_RESPONSE_BYTES as u64 {
            return Err("Cloud response was too large.".to_string());
        }
    }
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "Could not read the Aleph dashboard response.".to_string())?
    {
        if body.len().saturating_add(chunk.len()) > MAX_RESPONSE_BYTES {
            return Err("Cloud response was too large.".to_string());
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

fn dashboard_error(status: reqwest::StatusCode, payload: &Value, token: &str) -> String {
    let raw_message = payload
        .get("error")
        .or_else(|| payload.get("message"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|message| !message.is_empty());
    match raw_message {
        Some(message) => truncate_chars(&redact_secret(message, token), MAX_ERROR_CHARS),
        None => format!("Cloud request failed ({})", status.as_u16()),
    }
}

async fn send_request(
    base_url: &str,
    token: &str,
    request: &CloudRequest,
) -> Result<Value, String> {
    let client = request_client()?;
    let url = format!("{base_url}{}", request.path);
    let mut builder = match request.method {
        Method::GET => client.get(&url),
        Method::POST => client.post(&url),
        Method::PATCH => client.patch(&url),
        Method::DELETE => client.delete(&url),
        _ => return Err("This cloud request method is not allowed.".to_string()),
    };
    builder = builder
        .bearer_auth(token)
        .header(reqwest::header::ACCEPT, "application/json");
    if let Some(body) = request.body.as_ref() {
        builder = builder
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .json(body);
    }
    let response = builder
        .send()
        .await
        .map_err(|_| "Could not reach the Aleph dashboard.".to_string())?;
    let status = response.status();
    let bytes = read_limited_body(response).await?;
    let payload = if bytes.is_empty() {
        Value::Null
    } else {
        match serde_json::from_slice::<Value>(&bytes) {
            Ok(value) => value,
            Err(_) => Value::String(String::from_utf8_lossy(&bytes).into_owned()),
        }
    };
    if !status.is_success() {
        return Err(dashboard_error(status, &payload, token));
    }
    Ok(payload)
}

/* ------------------------------------------------------------------------- */
/* Native SSE bridge                                                          */
/* ------------------------------------------------------------------------- */

#[derive(Debug, Clone, PartialEq, Eq)]
struct SseFrame {
    event: String,
    data: String,
}

struct SseDecoder {
    line: Vec<u8>,
    line_overflow: bool,
    event: Option<String>,
    data: Vec<String>,
}

impl SseDecoder {
    fn new() -> Self {
        Self {
            line: Vec::new(),
            line_overflow: false,
            event: None,
            data: Vec::new(),
        }
    }

    fn push(&mut self, chunk: &[u8]) -> Vec<SseFrame> {
        let mut frames = Vec::new();
        for &byte in chunk {
            if byte == b'\n' {
                let mut line = std::mem::take(&mut self.line);
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
                let overflow = std::mem::replace(&mut self.line_overflow, false);
                if !overflow {
                    let text = String::from_utf8_lossy(&line).into_owned();
                    self.process_line(&text, &mut frames);
                }
            } else if !self.line_overflow {
                if self.line.len() < MAX_SSE_LINE_BYTES {
                    self.line.push(byte);
                } else {
                    self.line_overflow = true;
                }
            }
        }
        frames
    }

    fn process_line(&mut self, line: &str, frames: &mut Vec<SseFrame>) {
        if line.is_empty() {
            if !self.data.is_empty() {
                frames.push(SseFrame {
                    event: self.event.take().unwrap_or_else(|| "message".to_string()),
                    data: self.data.join("\n"),
                });
            } else {
                self.event = None;
            }
            self.data.clear();
            return;
        }
        if line.starts_with(':') {
            return;
        }
        let (field, value) = match line.split_once(':') {
            Some((field, value)) => (field, value.strip_prefix(' ').unwrap_or(value)),
            None => (line, ""),
        };
        match field {
            "event" => self.event = Some(value.to_string()),
            "data" => {
                if self.data.len() < MAX_SSE_DATA_LINES {
                    self.data.push(value.to_string());
                }
            }
            _ => {}
        }
    }
}

fn events_url(base_url: &str, bus: &str) -> Result<String, String> {
    let bus = validate_bus(bus)?;
    Ok(format!("{base_url}{EVENTS_PATH}?bus={bus}"))
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct CloudEventPayload {
    subscription_id: String,
    event: String,
    data: Value,
}

async fn wait_unless_stopped(stop: &AtomicBool, duration: Duration) -> bool {
    let deadline = tokio::time::Instant::now() + duration;
    loop {
        if stop.load(Ordering::SeqCst) {
            return false;
        }
        let now = tokio::time::Instant::now();
        if now >= deadline {
            return true;
        }
        let remaining = deadline - now;
        tokio::time::sleep(remaining.min(Duration::from_millis(100))).await;
    }
}

async fn run_event_stream(
    app: AppHandle,
    base_url: String,
    bus: String,
    subscription_id: String,
    stop: Arc<AtomicBool>,
) {
    let url = match events_url(&base_url, &bus) {
        Ok(url) => url,
        Err(_) => return,
    };
    let client = match stream_client() {
        Ok(client) => client,
        Err(_) => return,
    };

    loop {
        if stop.load(Ordering::SeqCst) {
            break;
        }
        let token = match crate::aleph_auth::access_token(&app).await {
            Ok(token) => token,
            Err(_) => break,
        };
        if stop.load(Ordering::SeqCst) {
            break;
        }
        let send = client
            .get(&url)
            .bearer_auth(&token)
            .header(reqwest::header::ACCEPT, "text/event-stream")
            .send();
        let response = match tokio::time::timeout(STREAM_HEADER_TIMEOUT, send).await {
            Ok(Ok(response)) => response,
            Ok(Err(_)) | Err(_) => {
                if !wait_unless_stopped(&stop, STREAM_RETRY_DELAY).await {
                    break;
                }
                continue;
            }
        };
        let status = response.status();
        if !status.is_success() {
            if matches!(status.as_u16(), 401 | 403) {
                break;
            }
            if !wait_unless_stopped(&stop, STREAM_RETRY_DELAY).await {
                break;
            }
            continue;
        }

        let mut stream = response.bytes_stream();
        let mut decoder = SseDecoder::new();
        while let Some(next) = stream.next().await {
            if stop.load(Ordering::SeqCst) {
                break;
            }
            match next {
                Ok(chunk) => {
                    for frame in decoder.push(&chunk) {
                        if frame.event == bus || frame.event == "message" {
                            let data = match serde_json::from_str::<Value>(&frame.data) {
                                Ok(value) => value,
                                Err(_) => Value::String(frame.data.clone()),
                            };
                            let _ = app.emit(
                                CLOUD_EVENT_NAME,
                                CloudEventPayload {
                                    subscription_id: subscription_id.clone(),
                                    event: frame.event,
                                    data,
                                },
                            );
                        }
                    }
                }
                Err(_) => break,
            }
        }
        if stop.load(Ordering::SeqCst) {
            break;
        }
        if !wait_unless_stopped(&stop, STREAM_RETRY_DELAY).await {
            break;
        }
    }
}

/* ------------------------------------------------------------------------- */
/* Tauri commands                                                             */
/* ------------------------------------------------------------------------- */

/// Execute one allowlisted Aleph Cloud request through the trusted dashboard.
#[tauri::command]
pub async fn aleph_cloud_request(
    app: AppHandle,
    command: String,
    args: Option<Value>,
) -> Result<Value, String> {
    let args = args.unwrap_or(Value::Null);
    let request = parse_route(&command, &args)?;
    let token = crate::aleph_auth::access_token(&app).await?;
    let base_url = dashboard_base_url();
    send_request(&base_url, &token, &request).await
}

/// Start the native SSE subscription for one allowlisted cloud event bus.
#[tauri::command]
pub async fn aleph_cloud_events_start(
    app: AppHandle,
    bus: String,
    subscription_id: String,
) -> Result<(), String> {
    let bus = validate_bus(&bus)?.to_string();
    let subscription_id = validate_subscription_id(&subscription_id)?;
    let stop = Arc::new(AtomicBool::new(false));
    {
        let mut active = event_streams();
        if let Some(previous) = active.insert(subscription_id.clone(), stop.clone()) {
            previous.store(true, Ordering::SeqCst);
        }
    }
    let base_url = dashboard_base_url();
    let task_stop = stop.clone();
    tauri::async_runtime::spawn(async move {
        run_event_stream(app, base_url, bus, subscription_id.clone(), task_stop).await;
        let mut active = event_streams();
        if active
            .get(&subscription_id)
            .is_some_and(|flag| Arc::ptr_eq(flag, &stop))
        {
            active.remove(&subscription_id);
        }
    });
    Ok(())
}

/// UI cleanup commands may arrive after the account gate has locked.
pub(crate) fn stop_all_streams() {
    for (_, stop) in event_streams().drain() {
        stop.store(true, Ordering::SeqCst);
    }
}

/// Stop a native SSE subscription. Idempotent.
#[tauri::command]
pub async fn aleph_cloud_events_stop(subscription_id: String) -> Result<(), String> {
    let subscription_id = validate_subscription_id(&subscription_id)?;
    let removed = event_streams().remove(&subscription_id);
    if let Some(stop) = removed {
        stop.store(true, Ordering::SeqCst);
    }
    Ok(())
}

/* ------------------------------------------------------------------------- */
/* Focused tests                                                              */
/* ------------------------------------------------------------------------- */

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::Arc as StdArc;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};

    fn route(command: &str, args: Value) -> CloudRequest {
        parse_route(command, &args).unwrap()
    }

    #[test]
    fn trusted_origin_is_the_dashboard() {
        assert_eq!(DASHBOARD_BASE_URL, "https://aleph.aethlon.xyz");
    }

    #[test]
    fn evo_routes_are_allowlisted() {
        assert_eq!(
            route("evo_manifest_fetch", json!({})),
            CloudRequest::get("/api/evo/manifest")
        );
        assert_eq!(
            route("evo_strategies_fetch", json!({})),
            CloudRequest::get("/api/evo/strategies")
        );
        assert_eq!(
            route("evo_telemetry_delete", json!({})),
            CloudRequest::delete("/api/evo/telemetry/me")
        );
        assert_eq!(
            route(
                "evo_telemetry_batch",
                json!({ "payload": { "batchId": "b1", "episodes": [] } })
            ),
            CloudRequest::post(
                "/api/evo/telemetry/batch",
                Some(json!({ "batchId": "b1", "episodes": [] }))
            )
        );
        assert_eq!(
            route(
                "evo_outcome_submit",
                json!({ "payload": { "outcomes": [] } })
            ),
            CloudRequest::post("/api/evo/outcomes", Some(json!({ "outcomes": [] })))
        );
        assert_eq!(
            route(
                "evo_feedback_submit",
                json!({ "payload": { "feedback": [] } })
            ),
            CloudRequest::post("/api/evo/feedback", Some(json!({ "feedback": [] })))
        );
        assert!(parse_route("evo_telemetry_batch", &json!({})).is_err());
        assert!(parse_route("evo_feedback_submit", &json!({})).is_err());
    }

    #[test]
    fn debug_loopback_origin_accepts_only_local_dashboard() {
        assert_eq!(
            parse_debug_loopback_origin("http://localhost:3000/"),
            Some("http://localhost:3000".to_string())
        );
        assert_eq!(
            parse_debug_loopback_origin("http://127.0.0.1:3000"),
            Some("http://127.0.0.1:3000".to_string())
        );
        assert_eq!(parse_debug_loopback_origin("https://evil.example"), None);
        assert_eq!(parse_debug_loopback_origin("http://localhost:4000"), None);
        assert_eq!(
            parse_debug_loopback_origin("http://localhost:3000.evil.example"),
            None
        );
    }

    #[test]
    fn route_allowlist_matches_cloud_agent_view() {
        assert_eq!(
            route("thread_list", json!({})),
            CloudRequest::get("/api/cloud/threads")
        );
        assert_eq!(
            route("bot_list", json!({})),
            CloudRequest::get("/api/cloud/bots")
        );
        assert_eq!(
            route("cloud_status", json!({})),
            CloudRequest::get("/api/cloud/status")
        );
        assert_eq!(
            route("thread_get", json!({ "threadId": "thread-1" })),
            CloudRequest::get("/api/cloud/threads/thread-1")
        );
        assert_eq!(
            route(
                "thread_create",
                json!({ "input": { "title": "New thread" } })
            ),
            CloudRequest::post("/api/cloud/threads", Some(json!({ "title": "New thread" })))
        );
        assert_eq!(
            route(
                "thread_message_send",
                json!({ "threadId": "thread-1", "content": "hello", "botId": "bot-1" })
            ),
            CloudRequest::post(
                "/api/cloud/threads/thread-1/messages",
                Some(json!({ "content": "hello", "botId": "bot-1" }))
            )
        );
        assert_eq!(
            route("run_cancel", json!({ "runId": "run-1" })),
            CloudRequest::post("/api/cloud/runs/run-1/cancel", None)
        );
        assert_eq!(
            route(
                "approval_decide",
                json!({ "approvalId": "approval-1", "decision": "approved" })
            ),
            CloudRequest::post(
                "/api/cloud/approvals/approval-1/decide",
                Some(json!({ "decision": "approved" }))
            )
        );
        assert_eq!(
            route("automation_list", json!({})),
            CloudRequest::get("/api/cloud/automations")
        );
        assert_eq!(
            route(
                "automation_create",
                json!({
                    "input": {
                        "name": "Daily triage",
                        "prompt": "Check the queue",
                        "bot_id": "bot-1",
                        "interval_minutes": 60,
                        "enabled": true
                    }
                })
            ),
            CloudRequest::post(
                "/api/cloud/automations",
                Some(json!({
                    "name": "Daily triage",
                    "prompt": "Check the queue",
                    "bot_id": "bot-1",
                    "interval_minutes": 60,
                    "enabled": true
                }))
            )
        );
        assert_eq!(
            route(
                "automation_update",
                json!({ "automationId": "automation-1", "input": { "enabled": false } })
            ),
            CloudRequest::patch(
                "/api/cloud/automations/automation-1",
                Some(json!({ "enabled": false }))
            )
        );
        assert_eq!(
            route(
                "automation_run",
                json!({
                    "automationId": "automation-1",
                    "requestId": "0f2c4f8e-6a7b-4b0e-9d4f-2f4b3c5d6e7f"
                })
            ),
            CloudRequest::post(
                "/api/cloud/automations/automation-1/run",
                Some(json!({ "request_id": "0f2c4f8e-6a7b-4b0e-9d4f-2f4b3c5d6e7f" }))
            )
        );
        assert_eq!(
            route(
                "automation_delete",
                json!({ "automationId": "automation-1" })
            ),
            CloudRequest::delete("/api/cloud/automations/automation-1")
        );
    }

    #[test]
    fn unknown_commands_are_not_forwarded() {
        for rejected in [
            "cloud_org_get",
            "bot_create",
            "bot_update",
            "bot_delete",
            "automation_get",
            "automation_delete_all",
            "scm_list_pull_requests",
            "scm_list_provider_connections",
            "scm_get_pull_request",
            "plugin:opener|open_path",
            "../api/cloud/threads",
            "GET /api/cloud/threads",
        ] {
            assert!(
                parse_route(rejected, &json!({})).is_err(),
                "expected {rejected:?} to be rejected"
            );
        }
    }

    #[test]
    fn ids_are_validated_and_cannot_change_the_path() {
        let long_id = "a".repeat(MAX_ID_BYTES + 1);
        for rejected in [
            "",
            "   ",
            "thread/../other",
            "thread?token=secret",
            "thread#frag",
            "thread with spaces",
            long_id.as_str(),
        ] {
            assert!(
                parse_route("thread_get", &json!({ "threadId": rejected })).is_err(),
                "expected {rejected:?} to be rejected"
            );
        }
        assert!(parse_route("thread_get", &json!({})).is_err());
        assert!(parse_route("run_cancel", &json!({ "runId": "../x" })).is_err());
        assert!(parse_route(
            "approval_decide",
            &json!({ "approvalId": "ok/../x", "decision": "approved" })
        )
        .is_err());

        let valid = route(
            "thread_get",
            json!({ "id": "0f2c4f8e-6a7b-4b0e-9d4f-2f4b3c5d6e7f" }),
        );
        assert_eq!(
            valid.path,
            "/api/cloud/threads/0f2c4f8e-6a7b-4b0e-9d4f-2f4b3c5d6e7f"
        );
    }

    #[test]
    fn thread_create_filters_to_allowlisted_fields() {
        let request = route(
            "thread_create",
            json!({
                "input": {
                    "title": "  Ship it  ",
                    "botId": "bot-1",
                    "mode": "work",
                    "projectId": "project-1",
                    "workspaceId": "workspace-1",
                    "executor": "cloud",
                    "admin": true,
                    "url": "https://evil.example"
                }
            }),
        );
        assert_eq!(
            request.body,
            Some(json!({
                "title": "Ship it",
                "botId": "bot-1",
                "mode": "work",
                "projectId": "project-1",
                "workspaceId": "workspace-1",
                "executor": "cloud"
            }))
        );

        assert!(parse_route("thread_create", &json!({})).is_err());
        assert!(parse_route(
            "thread_create",
            &json!({ "input": { "executor": "local" } })
        )
        .is_err());
        assert!(parse_route(
            "thread_create",
            &json!({ "input": { "title": "x".repeat(MAX_TITLE_CHARS + 1) } })
        )
        .is_err());
        assert!(parse_route(
            "thread_create",
            &json!({ "input": { "projectId": "../escape" } })
        )
        .is_err());
    }

    #[test]
    fn message_and_approval_inputs_are_constrained() {
        assert!(parse_route(
            "thread_message_send",
            &json!({ "threadId": "t1", "content": "   " })
        )
        .is_err());
        assert!(parse_route(
            "thread_message_send",
            &json!({ "threadId": "t1", "content": "hello", "botId": "../bot" })
        )
        .is_err());
        assert!(parse_route(
            "thread_message_send",
            &json!({ "threadId": "t1", "content": "x".repeat(MAX_CONTENT_CHARS + 1) })
        )
        .is_err());

        assert_eq!(
            route(
                "approval_decide",
                json!({ "id": "a1", "decision": "denied" })
            )
            .body,
            Some(json!({ "decision": "denied" }))
        );
        assert_eq!(
            route("approval_decide", json!({ "id": "a1", "approved": true })).body,
            Some(json!({ "decision": "approved" }))
        );
        assert!(parse_route(
            "approval_decide",
            &json!({ "id": "a1", "decision": "maybe" })
        )
        .is_err());
    }

    #[test]
    fn automation_create_filters_fields_and_validates_interval() {
        let request = route(
            "automation_create",
            json!({
                "input": {
                    "name": "  Daily triage  ",
                    "prompt": "Check the queue",
                    "botId": "bot-1",
                    "intervalMinutes": null,
                    "enabled": true,
                    "admin": true,
                    "url": "https://evil.example"
                }
            }),
        );
        assert_eq!(
            request.body,
            Some(json!({
                "name": "Daily triage",
                "prompt": "Check the queue",
                "bot_id": "bot-1",
                "interval_minutes": null,
                "enabled": true
            }))
        );

        assert_eq!(
            route(
                "automation_create",
                json!({
                    "input": {
                        "name": "Hourly",
                        "prompt": "Run",
                        "bot_id": "bot-1",
                        "interval_minutes": 60,
                        "enabled": false
                    }
                })
            )
            .body,
            Some(json!({
                "name": "Hourly",
                "prompt": "Run",
                "bot_id": "bot-1",
                "interval_minutes": 60,
                "enabled": false
            }))
        );

        for bad_input in [
            json!({}),
            json!({ "name": " ", "prompt": "p", "bot_id": "bot-1", "interval_minutes": null, "enabled": true }),
            json!({ "name": "n", "prompt": " ", "bot_id": "bot-1", "interval_minutes": null, "enabled": true }),
            json!({ "name": "n", "prompt": "p", "bot_id": "../bot", "interval_minutes": null, "enabled": true }),
            json!({ "name": "n", "prompt": "p", "bot_id": "bot-1", "interval_minutes": 0, "enabled": true }),
            json!({ "name": "n", "prompt": "p", "bot_id": "bot-1", "interval_minutes": 14, "enabled": true }),
            json!({ "name": "n", "prompt": "p", "bot_id": "bot-1", "interval_minutes": -5, "enabled": true }),
            json!({ "name": "n", "prompt": "x".repeat(MAX_AUTOMATION_PROMPT_CHARS + 1), "bot_id": "bot-1", "interval_minutes": null, "enabled": true }),
            json!({ "name": "n", "prompt": "p", "bot_id": "bot-1", "interval_minutes": 1.5, "enabled": true }),
            json!({ "name": "n", "prompt": "p", "bot_id": "bot-1", "interval_minutes": "60", "enabled": true }),
            json!({ "name": "n", "prompt": "p", "bot_id": "bot-1", "interval_minutes": null, "enabled": "yes" }),
            json!({ "name": "x".repeat(MAX_AUTOMATION_NAME_CHARS + 1), "prompt": "p", "bot_id": "bot-1", "interval_minutes": null, "enabled": true }),
        ] {
            assert!(
                parse_route("automation_create", &json!({ "input": bad_input.clone() })).is_err(),
                "expected invalid automation input to be rejected: {bad_input}"
            );
        }
    }

    #[test]
    fn automation_update_is_partial_and_run_requires_a_uuid() {
        assert_eq!(
            route(
                "automation_update",
                json!({
                    "id": "automation-1",
                    "input": { "intervalMinutes": null, "name": " Renamed ", "unknown": 1 }
                })
            ),
            CloudRequest::patch(
                "/api/cloud/automations/automation-1",
                Some(json!({ "name": "Renamed", "interval_minutes": null }))
            )
        );
        assert_eq!(
            route(
                "automation_update",
                json!({ "automationId": "automation-1", "input": { "prompt": "Updated" } })
            )
            .body,
            Some(json!({ "prompt": "Updated" }))
        );
        assert!(parse_route(
            "automation_update",
            &json!({ "id": "automation-1", "input": { "unknown": true } })
        )
        .is_err());
        assert!(parse_route(
            "automation_update",
            &json!({ "id": "automation-1", "input": { "enabled": false, "bot_id": "../bot" } })
        )
        .is_err());
        assert!(parse_route(
            "automation_update",
            &json!({ "id": "automation/../other", "input": { "enabled": false } })
        )
        .is_err());

        let uuid = "0f2c4f8e-6a7b-4b0e-9d4f-2f4b3c5d6e7f";
        assert_eq!(
            route(
                "automation_run",
                json!({ "id": "automation-1", "request_id": uuid })
            )
            .body,
            Some(json!({ "request_id": uuid }))
        );
        for rejected in [
            "",
            "not-a-uuid",
            "0f2c4f8e6a7b4b0e9d4f2f4b3c5d6e7f",
            "0f2c4f8e-6a7b-4b0e-9d4f-2f4b3c5d6e7g",
            "0f2c4f8e-6a7b-4b0e-9d4f-2f4b3c5d6e7f/../x",
        ] {
            assert!(
                parse_route(
                    "automation_run",
                    &json!({ "automationId": "automation-1", "requestId": rejected })
                )
                .is_err(),
                "expected {rejected:?} to be rejected"
            );
        }
        assert!(parse_route("automation_run", &json!({ "automationId": "automation-1" })).is_err());
    }

    #[test]
    fn automation_delete_validates_id_and_uses_delete_method() {
        assert_eq!(
            route("automation_delete", json!({ "id": "automation-1" })),
            CloudRequest::delete("/api/cloud/automations/automation-1")
        );
        assert_eq!(
            route(
                "automation_delete",
                json!({ "automation_id": "automation-2" })
            ),
            CloudRequest::delete("/api/cloud/automations/automation-2")
        );
        assert_eq!(
            route(
                "automation_delete",
                json!({ "automationId": "0f2c4f8e-6a7b-4b0e-9d4f-2f4b3c5d6e7f" })
            ),
            CloudRequest::delete("/api/cloud/automations/0f2c4f8e-6a7b-4b0e-9d4f-2f4b3c5d6e7f")
        );
        assert!(parse_route("automation_delete", &json!({})).is_err());
        for rejected in [
            "",
            "   ",
            "automation/../other",
            "automation?token=secret",
            "automation#frag",
            "automation with spaces",
            "automation-1/run",
        ] {
            assert!(
                parse_route("automation_delete", &json!({ "automationId": rejected })).is_err(),
                "expected {rejected:?} to be rejected"
            );
        }
    }

    #[test]
    fn events_allowlist_keeps_tokens_out_of_the_url() {
        assert_eq!(validate_bus("run.event").unwrap(), "run.event");
        for rejected in ["", "thread.updated", "run.event&token=secret", "../events"] {
            assert!(validate_bus(rejected).is_err());
        }
        let url = events_url("https://aleph.aethlon.xyz", "run.event").unwrap();
        assert_eq!(
            url,
            "https://aleph.aethlon.xyz/api/cloud/events?bus=run.event"
        );
        assert!(!url.contains("token="));

        assert!(validate_subscription_id("cloud-1234").is_ok());
        let long_subscription = "a".repeat(65);
        for rejected in [
            "short",
            "has space",
            "has/slash",
            long_subscription.as_str(),
        ] {
            assert!(validate_subscription_id(rejected).is_err());
        }
    }

    #[test]
    fn sse_decoder_handles_split_chunks_crlf_and_ignores_heartbeats() {
        let mut decoder = SseDecoder::new();
        let mut frames = Vec::new();
        let stream = b"event: connected\r\ndata: {\"ok\":true}\r\n\r\nevent: run.event\r\ndata: {\"id\":1,\"kind\":\"progress\"}\r\n\r\nevent: heartbeat\ndata: {\"at\":1}\n\n";
        for chunk in stream.chunks(7) {
            frames.extend(decoder.push(chunk));
        }
        assert_eq!(
            frames,
            vec![
                SseFrame {
                    event: "connected".to_string(),
                    data: "{\"ok\":true}".to_string()
                },
                SseFrame {
                    event: "run.event".to_string(),
                    data: "{\"id\":1,\"kind\":\"progress\"}".to_string()
                },
                SseFrame {
                    event: "heartbeat".to_string(),
                    data: "{\"at\":1}".to_string()
                },
            ]
        );

        let mut multiline = SseDecoder::new();
        let frames = multiline.push(b"data: line one\ndata: line two\n\n");
        assert_eq!(
            frames,
            vec![SseFrame {
                event: "message".to_string(),
                data: "line one\nline two".to_string()
            }]
        );
    }

    #[test]
    fn dashboard_errors_never_echo_the_access_token() {
        let token = "super-secret-token";
        let message = dashboard_error(
            reqwest::StatusCode::UNAUTHORIZED,
            &json!({ "error": format!("bad bearer {token}") }),
            token,
        );
        assert!(message.contains("[redacted]"));
        assert!(!message.contains(token));

        let long = dashboard_error(
            reqwest::StatusCode::BAD_REQUEST,
            &json!({ "error": "x".repeat(MAX_ERROR_CHARS + 50) }),
            token,
        );
        assert!(long.chars().count() <= MAX_ERROR_CHARS + 3);

        assert_eq!(
            dashboard_error(reqwest::StatusCode::BAD_GATEWAY, &Value::Null, token),
            "Cloud request failed (502)"
        );
    }

    #[derive(Debug, Clone)]
    struct CapturedRequest {
        method: String,
        path: String,
        authorization: Option<String>,
        content_type: Option<String>,
        body: String,
    }

    async fn read_http_request(socket: &mut TcpStream) -> Option<CapturedRequest> {
        let mut buffer = Vec::new();
        let mut chunk = [0u8; 2048];
        let header_end;
        loop {
            let read = socket.read(&mut chunk).await.ok()?;
            if read == 0 {
                return None;
            }
            buffer.extend_from_slice(&chunk[..read]);
            if let Some(position) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
                header_end = position + 4;
                break;
            }
            if buffer.len() > 64 * 1024 {
                return None;
            }
        }
        let head = String::from_utf8_lossy(&buffer[..header_end]).to_string();
        let mut lines = head.split("\r\n");
        let mut request_line = lines.next()?.split_whitespace();
        let method = request_line.next()?.to_string();
        let path = request_line.next()?.to_string();
        let mut content_length = 0usize;
        let mut authorization = None;
        let mut content_type = None;
        for line in lines {
            if let Some((name, value)) = line.split_once(':') {
                let name = name.trim().to_ascii_lowercase();
                let value = value.trim();
                match name.as_str() {
                    "content-length" => content_length = value.parse().ok()?,
                    "authorization" => authorization = Some(value.to_string()),
                    "content-type" => content_type = Some(value.to_string()),
                    _ => {}
                }
            }
        }
        while buffer.len() < header_end + content_length {
            let read = socket.read(&mut chunk).await.ok()?;
            if read == 0 {
                return None;
            }
            buffer.extend_from_slice(&chunk[..read]);
        }
        let body =
            String::from_utf8_lossy(&buffer[header_end..header_end + content_length]).to_string();
        Some(CapturedRequest {
            method,
            path,
            authorization,
            content_type,
            body,
        })
    }

    async fn start_http_mock(
        responses: Vec<(u16, String)>,
    ) -> (
        String,
        StdArc<Mutex<Vec<CapturedRequest>>>,
        tokio::task::JoinHandle<()>,
    ) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let captured = StdArc::new(Mutex::new(Vec::new()));
        let captured_by_server = captured.clone();
        let handle = tokio::spawn(async move {
            for (status, body) in responses {
                let (mut socket, _) = listener.accept().await.unwrap();
                let request = read_http_request(&mut socket).await.unwrap();
                captured_by_server
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .push(request);
                let reason = match status {
                    200 => "OK",
                    401 => "Unauthorized",
                    _ => "Error",
                };
                let response = format!(
                    "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                socket.write_all(response.as_bytes()).await.unwrap();
                let _ = socket.shutdown().await;
            }
        });
        (format!("http://{address}"), captured, handle)
    }

    #[tokio::test]
    async fn send_request_uses_bearer_header_and_never_a_token_query() {
        let (base_url, captured, server) = start_http_mock(vec![
            (200, "[]".to_string()),
            (200, r#"{"id":"thread-1"}"#.to_string()),
            (401, r#"{"error":"bad bearer secret-token"}"#.to_string()),
            (200, r#"{"automations":[]}"#.to_string()),
            (200, r#"{"ok":true}"#.to_string()),
        ])
        .await;

        let list = route("thread_list", json!({}));
        assert_eq!(
            send_request(&base_url, "secret-token", &list)
                .await
                .unwrap(),
            json!([])
        );

        let create = route(
            "thread_create",
            json!({ "input": { "title": "New thread", "executor": "cloud" } }),
        );
        assert_eq!(
            send_request(&base_url, "secret-token", &create)
                .await
                .unwrap(),
            json!({ "id": "thread-1" })
        );

        let error = send_request(&base_url, "secret-token", &list)
            .await
            .unwrap_err();
        assert!(error.contains("[redacted]"));
        assert!(!error.contains("secret-token"));

        let patch = route(
            "automation_update",
            json!({ "id": "automation-1", "input": { "enabled": false } }),
        );
        assert_eq!(
            send_request(&base_url, "secret-token", &patch)
                .await
                .unwrap(),
            json!({ "automations": [] })
        );

        let delete = route(
            "automation_delete",
            json!({ "automationId": "automation-1" }),
        );
        assert_eq!(
            send_request(&base_url, "secret-token", &delete)
                .await
                .unwrap(),
            json!({ "ok": true })
        );

        server.await.unwrap();
        let requests = captured
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        assert_eq!(requests.len(), 5);
        assert_eq!(requests[0].method, "GET");
        assert_eq!(requests[0].path, "/api/cloud/threads");
        assert_eq!(
            requests[0].authorization.as_deref(),
            Some("Bearer secret-token")
        );
        assert!(!requests[0].path.contains("token"));
        assert_eq!(requests[1].method, "POST");
        assert_eq!(requests[1].path, "/api/cloud/threads");
        assert_eq!(
            requests[1].authorization.as_deref(),
            Some("Bearer secret-token")
        );
        assert_eq!(
            requests[1].content_type.as_deref(),
            Some("application/json")
        );
        let body: Value = serde_json::from_str(&requests[1].body).unwrap();
        assert_eq!(body, json!({ "title": "New thread", "executor": "cloud" }));
        assert_eq!(requests[3].method, "PATCH");
        assert_eq!(requests[3].path, "/api/cloud/automations/automation-1");
        assert_eq!(
            requests[3].authorization.as_deref(),
            Some("Bearer secret-token")
        );
        assert_eq!(
            requests[3].content_type.as_deref(),
            Some("application/json")
        );
        let patch_body: Value = serde_json::from_str(&requests[3].body).unwrap();
        assert_eq!(patch_body, json!({ "enabled": false }));
        assert_eq!(requests[4].method, "DELETE");
        assert_eq!(requests[4].path, "/api/cloud/automations/automation-1");
        assert_eq!(
            requests[4].authorization.as_deref(),
            Some("Bearer secret-token")
        );
        assert_eq!(requests[4].content_type, None);
        assert_eq!(requests[4].body, "");
    }
}
