//! The Crew API client: JSON endpoints plus the agent event stream.
//!
//! One client is cheap to build and holds exactly the two things every call
//! needs: the server's base URL and the bearer token. The token is never
//! serialized, never logged, and is scrubbed from every error message
//! ([`CrewError::redact`]) because the SSE request carries it in the query
//! string where a raw transport error would echo it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde::Serialize;
use serde_json::Value;

use crate::error::{normalize_base_url, CrewError};
use crate::sse::{crew_event_from_frame, SseDecoder};
use crate::types::{
    CrewAgent, CrewAgentDraft, CrewAgentPatch, CrewEvent, CrewFireResult, CrewServerStatus,
    CrewTask, CrewTaskAccepted, CrewTaskDraft, CrewTrigger, CrewTriggerDraft, CrewTriggerEnvelope,
    CrewTriggerPatch,
};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
/// Reconnect backoff for the event stream, in milliseconds.
const STREAM_BACKOFF_MS: [u64; 3] = [1_000, 2_000, 5_000];
/// Slice of a backoff sleep, so a stop request is honoured promptly.
const STOP_POLL_MS: u64 = 100;

/// What the event stream reports as it runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CrewStreamItem {
    /// The HTTP connection is open and the server accepted the token.
    Open,
    /// One parsed event.
    Event(CrewEvent),
    /// The stream failed; a retry may follow for retryable errors.
    Error(CrewError),
    /// The server closed the stream; a reconnect may follow.
    Closed,
}

/// A configured client for one HARU server.
#[derive(Clone)]
pub struct CrewClient {
    http: reqwest::Client,
    base_url: String,
    token: String,
}

impl std::fmt::Debug for CrewClient {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never print the token, even in a `{:?}` of the whole client.
        formatter
            .debug_struct("CrewClient")
            .field("base_url", &self.base_url)
            .field(
                "token",
                &if self.token.is_empty() {
                    "<none>"
                } else {
                    "<set>"
                },
            )
            .finish()
    }
}

impl CrewClient {
    /// Build a client. An empty base URL is [`CrewError::NotConfigured`]; an
    /// empty token is allowed (a loopback dev server may not require auth).
    pub fn new(base_url: &str, token: &str) -> Result<Self, CrewError> {
        let base_url = normalize_base_url(base_url)?;
        let http = reqwest::Client::builder()
            .timeout(REQUEST_TIMEOUT)
            .build()
            .map_err(|error| CrewError::Local {
                message: format!("Could not prepare the HTTP client: {error}"),
            })?;
        Ok(Self {
            http,
            base_url,
            token: token.trim().to_string(),
        })
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    /// True when a bearer token is configured. The token itself is never
    /// exposed by this type.
    pub fn has_token(&self) -> bool {
        !self.token.is_empty()
    }

    fn endpoint(&self, path: &str) -> String {
        format!("{}{}", self.base_url, path)
    }

    fn auth(&self, request: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        if self.token.is_empty() {
            request
        } else {
            request.bearer_auth(&self.token)
        }
    }

    fn transport_error(&self, error: reqwest::Error) -> CrewError {
        let message = if error.is_timeout() {
            "The HARU server did not answer in time."
        } else if error.is_connect() {
            "Could not reach the HARU server. Check the address and that the server is running."
        } else {
            "The connection to the HARU server failed."
        };
        CrewError::Unreachable {
            message: message.to_string(),
        }
        .redact(&self.token)
    }

    async fn send(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Value, CrewError> {
        let mut request = self.auth(self.http.request(method, self.endpoint(path)));
        if let Some(body) = body {
            request = request.json(body);
        }
        let response = request.send().await.map_err(|e| self.transport_error(e))?;
        let status = response.status();
        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            return Err(error_from_status(status.as_u16(), &body).redact(&self.token));
        }
        let text = response.text().await.map_err(|e| self.transport_error(e))?;
        if text.trim().is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_str(&text).map_err(|error| CrewError::Decode {
            message: error.to_string(),
        })
    }

    async fn get_value(&self, path: &str) -> Result<Value, CrewError> {
        self.send(reqwest::Method::GET, path, None).await
    }

    async fn post_json<T: Serialize>(&self, path: &str, body: &T) -> Result<Value, CrewError> {
        let body = serde_json::to_value(body).map_err(|error| CrewError::Local {
            message: format!("Could not encode the request: {error}"),
        })?;
        self.send(reqwest::Method::POST, path, Some(&body)).await
    }

    // -- agents --------------------------------------------------------------

    pub async fn list_agents(&self) -> Result<Vec<CrewAgent>, CrewError> {
        let value = self.get_value("/v1/agents").await?;
        Ok(unwrap_items(value, "agents")
            .into_iter()
            .filter_map(|item| serde_json::from_value::<CrewAgent>(item).ok())
            .filter(|agent| !agent.id.is_empty())
            .collect())
    }

    pub async fn create_agent(&self, draft: &CrewAgentDraft) -> Result<CrewAgent, CrewError> {
        let value = self.post_json("/v1/agents", draft).await?;
        decode_agent(value)
    }

    pub async fn get_agent(&self, id: &str) -> Result<CrewAgent, CrewError> {
        decode_agent(self.get_value(&agent_path(id)).await?)
    }

    pub async fn update_agent(
        &self,
        id: &str,
        patch: &CrewAgentPatch,
    ) -> Result<CrewAgent, CrewError> {
        if patch.is_empty() {
            return self.get_agent(id).await;
        }
        let body = serde_json::to_value(patch).map_err(|error| CrewError::Local {
            message: format!("Could not encode the patch: {error}"),
        })?;
        decode_agent(
            self.send(reqwest::Method::PATCH, &agent_path(id), Some(&body))
                .await?,
        )
    }

    pub async fn delete_agent(&self, id: &str) -> Result<bool, CrewError> {
        let value = self
            .send(reqwest::Method::DELETE, &agent_path(id), None)
            .await?;
        Ok(value
            .get("deleted")
            .and_then(Value::as_bool)
            .unwrap_or(value.is_null() || value.is_object()))
    }

    // -- tasks ---------------------------------------------------------------

    pub async fn list_tasks(&self, agent_id: &str) -> Result<Vec<CrewTask>, CrewError> {
        let value = self
            .get_value(&format!("{}/tasks", agent_path(agent_id)))
            .await?;
        Ok(unwrap_items(value, "tasks")
            .into_iter()
            .filter_map(|item| serde_json::from_value::<CrewTask>(item).ok())
            .filter(|task| !task.id.is_empty())
            .collect())
    }

    pub async fn create_task(
        &self,
        agent_id: &str,
        draft: &CrewTaskDraft,
    ) -> Result<CrewTaskAccepted, CrewError> {
        let value = self
            .post_json(&format!("{}/tasks", agent_path(agent_id)), draft)
            .await?;
        serde_json::from_value(value).map_err(|error| CrewError::Decode {
            message: error.to_string(),
        })
    }

    /// `POST /v1/tasks/:id/cancel` - the server's one cancel route.
    pub async fn cancel_task(&self, task_id: &str) -> Result<bool, CrewError> {
        let value = self
            .post_json(
                &format!("/v1/tasks/{}/cancel", encode_segment(task_id)),
                &(),
            )
            .await?;
        Ok(value
            .get("cancelled")
            .or_else(|| value.get("cancel_requested"))
            .and_then(Value::as_bool)
            .unwrap_or(true))
    }

    // -- triggers ------------------------------------------------------------

    pub async fn list_triggers(&self) -> Result<Vec<CrewTrigger>, CrewError> {
        // The list route answers with a bare array; older proxies wrapped it.
        let value = self.get_value("/v1/triggers").await?;
        Ok(unwrap_items(value, "triggers")
            .into_iter()
            .filter_map(|item| serde_json::from_value::<CrewTrigger>(item).ok())
            .filter(|trigger| !trigger.id.is_empty())
            .collect())
    }

    pub async fn create_trigger(
        &self,
        draft: &CrewTriggerDraft,
    ) -> Result<CrewTriggerEnvelope, CrewError> {
        decode_trigger_envelope(self.post_json("/v1/triggers", draft).await?)
    }

    pub async fn update_trigger(
        &self,
        id: &str,
        patch: &CrewTriggerPatch,
    ) -> Result<CrewTriggerEnvelope, CrewError> {
        let body = serde_json::to_value(patch).map_err(|error| CrewError::Local {
            message: format!("Could not encode the patch: {error}"),
        })?;
        decode_trigger_envelope(
            self.send(
                reqwest::Method::PUT,
                &format!("/v1/triggers/{}", encode_segment(id)),
                Some(&body),
            )
            .await?,
        )
    }

    pub async fn delete_trigger(&self, id: &str) -> Result<bool, CrewError> {
        let value = self
            .send(
                reqwest::Method::DELETE,
                &format!("/v1/triggers/{}", encode_segment(id)),
                None,
            )
            .await?;
        Ok(value
            .get("deleted")
            .and_then(Value::as_bool)
            .unwrap_or(true))
    }

    pub async fn fire_trigger(&self, id: &str) -> Result<CrewFireResult, CrewError> {
        let value = self
            .post_json(
                &format!("/v1/triggers/{}/fire", encode_segment(id)),
                &serde_json::json!({}),
            )
            .await?;
        let mut result =
            serde_json::from_value::<CrewFireResult>(value.clone()).unwrap_or_default();
        if result.trigger.is_empty() {
            result.trigger = id.to_string();
        }
        Ok(result)
    }

    /// Reachability probe for Settings: one authenticated list call.
    pub async fn server_status(&self) -> Result<CrewServerStatus, CrewError> {
        let agents = self.list_agents().await?;
        Ok(CrewServerStatus {
            configured: true,
            reachable: true,
            agent_count: agents.len(),
        })
    }

    // -- event stream --------------------------------------------------------

    /// Follow one agent's SSE stream until `stop` is set.
    ///
    /// Runs its own reconnect loop: a dropped connection or a retryable error
    /// backs off and resumes with `Last-Event-ID`, while a refused token or a
    /// missing agent ends the loop. Every state change is reported through
    /// `on_item`, so the Tauri layer only has to forward them as events.
    pub async fn stream_agent_events(
        &self,
        agent_id: &str,
        stop: &AtomicBool,
        mut on_item: impl FnMut(CrewStreamItem),
    ) {
        let mut backoff = 0usize;
        let mut cursor: Option<String> = None;
        while !stop.load(Ordering::SeqCst) {
            match self
                .stream_once(agent_id, &mut cursor, stop, &mut on_item)
                .await
            {
                Ok(()) => {
                    on_item(CrewStreamItem::Closed);
                    // A connection that opened resets the backoff even if it
                    // closed immediately after.
                    backoff = 0;
                }
                Err(error) => {
                    let retryable = error.retryable();
                    on_item(CrewStreamItem::Error(error));
                    if !retryable {
                        return;
                    }
                }
            }
            if stop.load(Ordering::SeqCst) {
                return;
            }
            let delay = STREAM_BACKOFF_MS[backoff.min(STREAM_BACKOFF_MS.len() - 1)];
            backoff = (backoff + 1).min(STREAM_BACKOFF_MS.len() - 1);
            if sleep_unless_stopped(delay, stop).await {
                return;
            }
        }
    }

    /// One connection attempt. `cursor` carries the last seen event id in and
    /// out, so a reconnect resumes instead of replaying the retained tail.
    async fn stream_once(
        &self,
        agent_id: &str,
        cursor: &mut Option<String>,
        stop: &AtomicBool,
        on_item: &mut impl FnMut(CrewStreamItem),
    ) -> Result<(), CrewError> {
        let mut url = reqwest::Url::parse(
            &self.endpoint(&format!("/v1/agents/{}/events", encode_segment(agent_id))),
        )
        .map_err(|error| CrewError::Unreachable {
            message: format!("The HARU server address is not a valid URL ({error})."),
        })?;
        if !self.token.is_empty() {
            url.query_pairs_mut().append_pair("token", &self.token);
        }
        let mut request = self
            .http
            .get(url)
            .header(reqwest::header::ACCEPT, "text/event-stream");
        if let Some(cursor) = cursor.as_deref() {
            if !cursor.is_empty() {
                request = request.header("Last-Event-ID", cursor);
            }
        }
        let response = request.send().await.map_err(|e| self.transport_error(e))?;
        let status = response.status();
        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            return Err(error_from_status(status.as_u16(), &body).redact(&self.token));
        }
        on_item(CrewStreamItem::Open);

        let mut decoder = SseDecoder::new();
        let mut response = response;
        loop {
            if stop.load(Ordering::SeqCst) {
                return Ok(());
            }
            let chunk = match response.chunk().await {
                Ok(chunk) => chunk,
                Err(error) => return Err(self.transport_error(error)),
            };
            let Some(chunk) = chunk else {
                return Ok(());
            };
            for frame in decoder.push_bytes(&chunk) {
                if let Some(event) = crew_event_from_frame(&frame) {
                    on_item(CrewStreamItem::Event(event));
                }
            }
            // Keep the cursor even when the connection dies: the next attempt
            // resumes instead of replaying the retained tail.
            if let Some(id) = decoder.last_event_id() {
                *cursor = Some(id.to_string());
            }
        }
    }
}

/// Sleep in slices; true when `stop` was set before the delay elapsed.
async fn sleep_unless_stopped(delay_ms: u64, stop: &AtomicBool) -> bool {
    let mut remaining = delay_ms;
    while remaining > 0 {
        if stop.load(Ordering::SeqCst) {
            return true;
        }
        let slice = remaining.min(STOP_POLL_MS);
        tokio::time::sleep(Duration::from_millis(slice)).await;
        remaining -= slice;
    }
    stop.load(Ordering::SeqCst)
}

fn agent_path(id: &str) -> String {
    format!("/v1/agents/{}", encode_segment(id))
}

/// Percent-encode one path segment (agent/task/trigger ids are opaque).
fn encode_segment(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                encoded.push(byte as char)
            }
            other => encoded.push_str(&format!("%{other:02X}")),
        }
    }
    encoded
}

fn decode_agent(value: Value) -> Result<CrewAgent, CrewError> {
    let value = unwrap_record(value, &["agent", "data"]);
    serde_json::from_value(value).map_err(|error| CrewError::Decode {
        message: error.to_string(),
    })
}

fn decode_trigger_envelope(value: Value) -> Result<CrewTriggerEnvelope, CrewError> {
    let envelope: CrewTriggerEnvelope =
        serde_json::from_value(value.clone()).map_err(|error| CrewError::Decode {
            message: error.to_string(),
        })?;
    if envelope.trigger.is_some() {
        return Ok(envelope);
    }
    // A bare trigger body (older servers do not wrap it).
    match serde_json::from_value::<CrewTrigger>(value) {
        Ok(trigger) => Ok(CrewTriggerEnvelope {
            trigger: Some(trigger),
            secret: envelope.secret,
        }),
        Err(_) => Ok(envelope),
    }
}

/// Accept `[...]`, `{key: [...]}` and `{data: [...]}`.
fn unwrap_items(value: Value, key: &str) -> Vec<Value> {
    match value {
        Value::Array(items) => items,
        Value::Object(mut record) => {
            for name in [key, "data", "items"] {
                if let Some(Value::Array(items)) = record.remove(name) {
                    return items;
                }
            }
            Vec::new()
        }
        _ => Vec::new(),
    }
}

/// Accept a bare record or `{key: record}`.
fn unwrap_record(value: Value, keys: &[&str]) -> Value {
    match value {
        Value::Object(mut record) => {
            for key in keys {
                if let Some(inner) = record.remove(*key) {
                    if inner.is_object() {
                        return inner;
                    }
                }
            }
            Value::Object(record)
        }
        other => other,
    }
}

/// Map an HTTP error status + body onto the typed error.
///
/// The server's two body shapes are `{error: string, code: string}` and
/// `{error: {code, message}}`; both are read, and plain-text bodies (the 401
/// route answers text) become the message.
pub fn error_from_status(status: u16, body: &str) -> CrewError {
    let (code, message) = parse_error_body(body);
    match status {
        401 => CrewError::Unauthorized,
        403 => CrewError::Forbidden,
        404 => CrewError::NotFound {
            message: message
                .unwrap_or_else(|| "That item no longer exists on the HARU server.".into()),
        },
        409 => CrewError::Conflict {
            code: code.unwrap_or_else(|| "conflict".into()),
            message: message.unwrap_or_else(|| "The HARU server refused the change.".into()),
        },
        _ => CrewError::Server {
            status,
            code: code.unwrap_or_else(|| format!("http_{status}")),
            message: message.unwrap_or_else(|| format!("The HARU server answered {status}.")),
        },
    }
}

fn parse_error_body(body: &str) -> (Option<String>, Option<String>) {
    let value: Value = match serde_json::from_str(body) {
        Ok(value) => value,
        Err(_) => {
            let text = body.trim();
            let message = (!text.is_empty()).then(|| truncate(text, 300));
            return (None, message);
        }
    };
    let record = value.as_object();
    let Some(record) = record else {
        return (None, Some(truncate(&value.to_string(), 300)));
    };
    let code = record
        .get("code")
        .and_then(Value::as_str)
        .map(str::to_string);
    match record.get("error") {
        Some(Value::Object(inner)) => (
            inner
                .get("code")
                .and_then(Value::as_str)
                .map(str::to_string)
                .or(code),
            inner
                .get("message")
                .and_then(Value::as_str)
                .map(|text| truncate(text, 300)),
        ),
        Some(Value::String(text)) => (code, Some(truncate(text, 300))),
        _ => (
            code,
            record
                .get("message")
                .and_then(Value::as_str)
                .map(|text| truncate(text, 300)),
        ),
    }
}

fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_mapping_covers_auth_missing_and_server() {
        assert_eq!(
            error_from_status(401, "missing or invalid bearer token"),
            CrewError::Unauthorized
        );
        assert_eq!(error_from_status(403, ""), CrewError::Forbidden);
        assert_eq!(
            error_from_status(404, r#"{"error":"agent 'a' not found","code":"not_found"}"#),
            CrewError::NotFound {
                message: "agent 'a' not found".into()
            }
        );
        assert_eq!(
            error_from_status(
                409,
                r#"{"error":{"code":"agent_busy","message":"agent is busy"}}"#
            ),
            CrewError::Conflict {
                code: "agent_busy".into(),
                message: "agent is busy".into()
            }
        );
        assert_eq!(
            error_from_status(503, ""),
            CrewError::Server {
                status: 503,
                code: "http_503".into(),
                message: "The HARU server answered 503.".into()
            }
        );
    }

    #[test]
    fn error_bodies_are_never_echoed_whole() {
        let long = "x".repeat(1_000);
        let error = error_from_status(500, &long);
        let text = error.to_string();
        assert!(text.chars().count() < 340);
    }

    #[test]
    fn response_shapes_are_unwrapped_tolerantly() {
        let wrapped = serde_json::json!({"agents":[{"id":"a"},{"id":"b"}],"count":2});
        assert_eq!(unwrap_items(wrapped, "agents").len(), 2);
        let bare = serde_json::json!([{"id":"a"}]);
        assert_eq!(unwrap_items(bare, "agents").len(), 1);
        let data = serde_json::json!({"data":[{"id":"a"}]});
        assert_eq!(unwrap_items(data, "agents").len(), 1);
        assert_eq!(
            unwrap_items(serde_json::json!({"agents":"nope"}), "agents").len(),
            0
        );

        let record = unwrap_record(
            serde_json::json!({"agent":{"id":"a","name":"n"}}),
            &["agent"],
        );
        assert_eq!(record["id"], "a");
    }

    #[test]
    fn trigger_envelope_accepts_wrapped_and_bare() {
        let wrapped = decode_trigger_envelope(serde_json::json!({
            "trigger": {"id":"t","agent_id":"a","kind":"manual"}, "secret": "s"
        }))
        .unwrap();
        assert_eq!(wrapped.trigger.unwrap().id, "t");
        assert_eq!(wrapped.secret.as_deref(), Some("s"));

        let bare = decode_trigger_envelope(
            serde_json::json!({"id":"t","agent_id":"a","kind":"schedule","schedule":{"type":"cron","expr":"0 9 * * *"}}),
        )
        .unwrap();
        assert_eq!(bare.trigger.unwrap().kind, "schedule");
    }

    #[test]
    fn client_requires_a_base_url_and_never_debug_prints_the_token() {
        assert_eq!(
            CrewClient::new("", "t").unwrap_err(),
            CrewError::NotConfigured
        );
        let client = CrewClient::new("http://127.0.0.1:9", "super-secret-token").unwrap();
        assert!(client.has_token());
        let debug = format!("{client:?}");
        assert!(!debug.contains("super-secret-token"));
        assert!(debug.contains("<set>"));
        assert_eq!(client.base_url(), "http://127.0.0.1:9");
        assert_eq!(
            client.endpoint("/v1/agents"),
            "http://127.0.0.1:9/v1/agents"
        );
    }

    #[test]
    fn path_segments_are_percent_encoded() {
        assert_eq!(encode_segment("agent-1"), "agent-1");
        assert_eq!(encode_segment("a/b c"), "a%2Fb%20c");
    }

    /// The stream against a hand-written HTTP server: proves the request line
    /// carries the query token, the frames are dispatched, and `stop` ends the
    /// reconnect loop.
    #[tokio::test]
    async fn stream_parses_frames_and_stops() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut request = [0u8; 2048];
            let read = socket.read(&mut request).unwrap_or(0);
            let request = String::from_utf8_lossy(&request[..read]).to_string();
            assert!(
                request.starts_with("GET /v1/agents/agent-1/events?token=test-token"),
                "{request}"
            );
            let body = "id: 1\nevent: status\ndata: {\"kind\":\"status\",\"message\":\"running\",\"at_ms\":5}\n\n";
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            socket.write_all(response.as_bytes()).unwrap();
            socket.flush().unwrap();
        });

        let client = CrewClient::new(&format!("http://{address}"), "test-token").unwrap();
        let stop = AtomicBool::new(false);
        let mut items = Vec::new();
        client
            .stream_agent_events("agent-1", &stop, |item| {
                if let CrewStreamItem::Event(event) = &item {
                    if event.kind == "status" {
                        stop.store(true, Ordering::SeqCst);
                    }
                }
                items.push(item);
            })
            .await;
        server.join().unwrap();
        assert!(matches!(items.first(), Some(CrewStreamItem::Open)));
        assert!(items.iter().any(|item| matches!(
            item,
            CrewStreamItem::Event(event) if event.message == "running"
        )));
    }

    #[tokio::test]
    async fn stream_reports_401_and_stops_without_retrying() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut request = [0u8; 2048];
            let _ = socket.read(&mut request);
            let body = "missing or invalid bearer token";
            let response = format!(
                "HTTP/1.1 401 Unauthorized\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            socket.write_all(response.as_bytes()).unwrap();
        });

        let client = CrewClient::new(&format!("http://{address}"), "bad-token").unwrap();
        let stop = AtomicBool::new(false);
        let mut items = Vec::new();
        client
            .stream_agent_events("agent-1", &stop, |item| items.push(item))
            .await;
        server.join().unwrap();
        assert!(matches!(
            items.first(),
            Some(CrewStreamItem::Error(CrewError::Unauthorized))
        ));
        assert_eq!(items.len(), 1, "a refused token must not retry: {items:?}");
    }
}
