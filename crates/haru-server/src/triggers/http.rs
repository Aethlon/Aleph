//! HTTP surface for triggers.
//!
//! Routes (all under the existing `/v1` API):
//! - `GET    /v1/triggers`            — bearer auth, list definitions
//! - `POST   /v1/triggers`            — bearer auth, create (201; a
//!   server-generated webhook `secret` is returned exactly once)
//! - `GET    /v1/triggers/:id`        — bearer auth
//! - `PUT    /v1/triggers/:id`        — bearer auth, patch/rotate secret
//! - `DELETE /v1/triggers/:id`        — bearer auth
//! - `POST   /v1/triggers/:id/fire`   — bearer auth, manual fire
//!   (optional JSON body: `{ "payload": {…} }` or a bare payload object)
//! - `POST   /v1/triggers/:id/webhook` — HMAC auth (no bearer): requires
//!   `X-Haru-Signature`, `X-Haru-Timestamp`, `X-Haru-Delivery-Id` headers;
//!   see [`super::security`] for the signing protocol.
//!
//! [`AppTaskCreator`] is the production [`super::service::TaskCreator`]:
//! it creates tasks through the exact machinery behind `POST /v1/tasks`
//! (same `TaskStore` insert, spawn of `run_task`, and durable snapshot),
//! so trigger-fired tasks are indistinguishable downstream.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{Path as AxumPath, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::Value;
use tokio::sync::broadcast;

use super::definition::{CreateTrigger, TriggerError, UpdateTrigger};
use super::service::{
    AgentResolver, FireOutcome, NewTask, ResolvedAgent, RosterAgentResolver, TaskCreator,
    TriggerService, WebhookRequest,
};

/// Production agent resolver: the persisted agent registry
/// (`crate::agents::AgentStore`, slice 1) first — `enabled` mirrors
/// `status == "active"` — with the orchestrator roster as fallback for
/// role ids (`byte`, `pip`, …) that predate declared agents.
pub struct AgentStoreResolver {
    store: Arc<crate::agents::AgentStore>,
}

impl AgentStoreResolver {
    pub fn new(store: Arc<crate::agents::AgentStore>) -> Self {
        Self { store }
    }
}

impl AgentResolver for AgentStoreResolver {
    fn resolve(&self, agent_id: &str) -> Option<ResolvedAgent> {
        if let Some(profile) = self.store.get(agent_id) {
            return Some(ResolvedAgent {
                id: profile.id,
                name: profile.name,
                enabled: profile.status == "active",
            });
        }
        RosterAgentResolver.resolve(agent_id)
    }
}

/// Bearer-auth predicate for the CRUD/manual routes. Production wiring
/// passes [`auth_from_config`]; tests pass a trivial closure.
pub type AuthChecker = Arc<dyn Fn(&HeaderMap) -> bool + Send + Sync>;

/// Auth checker backed by the server config (same rule as every other
/// `/v1` route: `HARU_API_TOKEN` bearer, plus the loopback dev exception).
pub fn auth_from_config(config: Arc<crate::Config>) -> AuthChecker {
    Arc::new(move |headers| crate::authorized_header_cfg(headers, &config))
}

#[derive(Clone)]
struct TriggerHttpState {
    service: Arc<TriggerService>,
    auth: AuthChecker,
}

pub fn router(service: Arc<TriggerService>, auth: AuthChecker) -> Router {
    let state = TriggerHttpState { service, auth };
    Router::new()
        .route("/v1/triggers", get(list_triggers).post(create_trigger))
        .route(
            "/v1/triggers/:id",
            get(get_trigger).put(update_trigger).delete(delete_trigger),
        )
        .route("/v1/triggers/:id/fire", post(manual_fire))
        .route(
            "/v1/triggers/:id/webhook",
            post(webhook_fire).layer(axum::extract::DefaultBodyLimit::max(256 * 1024)),
        )
        .with_state(state)
}

fn unauthorized() -> Response {
    (StatusCode::UNAUTHORIZED, "missing or invalid bearer token").into_response()
}

fn trigger_error(error: TriggerError) -> Response {
    let (status, code) = match &error {
        TriggerError::NotFound(_) => (StatusCode::NOT_FOUND, "not_found"),
        TriggerError::Invalid(_) => (StatusCode::BAD_REQUEST, "invalid_request"),
        TriggerError::Duplicate(_) => (StatusCode::CONFLICT, "conflict"),
        TriggerError::AgentUnavailable(_)
        | TriggerError::Disabled(_)
        | TriggerError::WrongKind(_)
        | TriggerError::Replay(_) => (StatusCode::CONFLICT, "conflict"),
        TriggerError::BadSignature(_) => (StatusCode::UNAUTHORIZED, "bad_signature"),
        TriggerError::QueueFull(_) => (StatusCode::TOO_MANY_REQUESTS, "queue_full"),
        TriggerError::TaskCreate(_) => (StatusCode::BAD_GATEWAY, "task_create_failed"),
        TriggerError::Store(_) => (StatusCode::INTERNAL_SERVER_ERROR, "internal"),
    };
    // Webhook signature failures must not leak which check failed beyond
    // the generic code; the error strings in `security` are already safe.
    (
        status,
        Json(serde_json::json!({ "error": error.to_string(), "code": code })),
    )
        .into_response()
}

fn fire_status(outcome: &FireOutcome) -> StatusCode {
    match outcome.disposition.as_str() {
        "fired" | "queued" => StatusCode::ACCEPTED,
        _ => StatusCode::OK,
    }
}

fn header_str<'a>(headers: &'a HeaderMap, name: &str) -> Option<String> {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .map(|value| value.to_string())
}

async fn list_triggers(State(state): State<TriggerHttpState>, headers: HeaderMap) -> Response {
    if !(state.auth)(&headers) {
        return unauthorized();
    }
    Json(state.service.list()).into_response()
}

async fn create_trigger(
    State(state): State<TriggerHttpState>,
    headers: HeaderMap,
    Json(input): Json<CreateTrigger>,
) -> Response {
    if !(state.auth)(&headers) {
        return unauthorized();
    }
    match state.service.create(input, crate::now_ms()) {
        Ok((definition, secret)) => {
            let mut body = serde_json::json!({ "trigger": definition });
            if let Some(secret) = secret {
                // Shown exactly once; only its hash was persisted.
                body["secret"] = Value::String(secret);
            }
            (StatusCode::CREATED, Json(body)).into_response()
        }
        Err(error) => trigger_error(error),
    }
}

async fn get_trigger(
    State(state): State<TriggerHttpState>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
) -> Response {
    if !(state.auth)(&headers) {
        return unauthorized();
    }
    match state.service.get(&id) {
        Ok(definition) => Json(definition).into_response(),
        Err(error) => trigger_error(error),
    }
}

async fn update_trigger(
    State(state): State<TriggerHttpState>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
    Json(patch): Json<UpdateTrigger>,
) -> Response {
    if !(state.auth)(&headers) {
        return unauthorized();
    }
    match state.service.update(&id, patch, crate::now_ms()) {
        Ok((definition, secret)) => {
            let mut body = serde_json::json!({ "trigger": definition });
            if let Some(secret) = secret {
                body["secret"] = Value::String(secret);
            }
            Json(body).into_response()
        }
        Err(error) => trigger_error(error),
    }
}

async fn delete_trigger(
    State(state): State<TriggerHttpState>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
) -> Response {
    if !(state.auth)(&headers) {
        return unauthorized();
    }
    match state.service.delete(&id) {
        Ok(true) => Json(serde_json::json!({ "deleted": true, "id": id })).into_response(),
        Ok(false) => trigger_error(TriggerError::NotFound(format!("trigger '{id}' not found"))),
        Err(error) => trigger_error(error),
    }
}

async fn manual_fire(
    State(state): State<TriggerHttpState>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if !(state.auth)(&headers) {
        return unauthorized();
    }
    let payload = manual_payload(&body);
    match state.service.fire_manual(&id, payload, crate::now_ms()) {
        Ok(outcome) => (fire_status(&outcome), Json(outcome)).into_response(),
        Err(error) => trigger_error(error),
    }
}

fn manual_payload(body: &[u8]) -> Value {
    if body.is_empty() {
        return Value::Object(Default::default());
    }
    match serde_json::from_slice::<Value>(body) {
        Ok(value) => value
            .get("payload")
            .filter(|payload| payload.is_object())
            .cloned()
            .unwrap_or(value),
        Err(_) => Value::Object(Default::default()),
    }
}

async fn webhook_fire(
    State(state): State<TriggerHttpState>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    // No bearer auth here by design: the HMAC signature is the credential.
    let request = WebhookRequest {
        signature: header_str(&headers, "x-haru-signature")
            .or_else(|| header_str(&headers, "x-hub-signature-256")),
        timestamp: header_str(&headers, "x-haru-timestamp"),
        delivery_id: header_str(&headers, "x-haru-delivery-id"),
        presented_secret: header_str(&headers, "x-haru-webhook-secret"),
    };
    match state
        .service
        .fire_webhook(&id, &request, &body, crate::now_ms())
    {
        Ok(outcome) => (fire_status(&outcome), Json(outcome)).into_response(),
        Err(error) => trigger_error(error),
    }
}

// ---------------------------------------------------------------------------
// Production TaskCreator adapter over the existing task path.
// ---------------------------------------------------------------------------

/// Creates tasks through the same machinery as `POST /v1/tasks`: a
/// `TaskRecord` inserted into the shared store (under the same create
/// gate and active-task cap), `queued` emission, durable snapshot, then a
/// spawned `run_task`. Reuses `crate::run_task` / `crate::persist_state`
/// from the crate root.
pub struct AppTaskCreator {
    state: crate::AppState,
}

impl AppTaskCreator {
    pub fn new(state: crate::AppState) -> Self {
        Self { state }
    }
}

impl TaskCreator for AppTaskCreator {
    fn create_task(&self, request: NewTask) -> Result<String, String> {
        let dir = PathBuf::from(request.dir.trim())
            .canonicalize()
            .map_err(|error| format!("dir is not a directory: {} ({error})", request.dir))?;
        if !dir.is_dir() {
            return Err(format!("dir is not a directory: {}", request.dir));
        }
        if !crate::production::dir_within_allowed(&dir, &self.state.config.prod.allowed_dirs) {
            return Err("dir is outside the allowed directories".to_string());
        }
        let dir_text = crate::display_path(&dir);
        let id = format!("task-{}", uuid::Uuid::new_v4());
        let (tx, _) = broadcast::channel(256);
        let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let view = crate::TaskView {
            id: id.clone(),
            kind: request.task_kind.clone(),
            status: "queued".to_string(),
            goal: request.prompt.clone(),
            dir: dir_text.clone(),
            created_at_ms: crate::now_ms(),
            summary: None,
            error: None,
            artifact: None,
            turns: 0,
            tool_calls: 0,
            checkpoint: None,
            checkpoint_short: None,
            files_changed: 0,
            insertions: 0,
            deletions: 0,
            untracked_files: 0,
            verification: None,
        };
        let create_request = crate::CreateTask {
            kind: request.task_kind.clone(),
            goal: request.prompt.clone(),
            dir: dir_text,
            apply: request.apply,
            max_turns: None,
            timeout_ms: None,
            model: request.model.clone(),
            verify_command: None,
            idempotency_key: None,
        };
        {
            let _gate = self
                .state
                .create_gate
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let active = {
                let store = crate::lock_tasks(&self.state.tasks);
                store
                    .values()
                    .filter(|task| crate::production::is_active(&task.view.status))
                    .count()
            };
            if active >= self.state.config.prod.max_active_tasks {
                return Err("too many active tasks".to_string());
            }
            crate::lock_tasks(&self.state.tasks).insert(
                id.clone(),
                crate::TaskRecord {
                    view,
                    events: VecDeque::new(),
                    event_cap: self.state.config.prod.max_events_per_task,
                    tx,
                    cancel,
                },
            );
        }
        crate::emit_task(&self.state.tasks, &id, "status", "queued");
        crate::persist_state(&self.state);
        // Link the task to a declared registry agent when the trigger
        // targets one (roster ids have no registry entry and are skipped).
        // A link failure must not fail a task that already exists.
        if self.state.agents.get(&request.agent_id).is_some() {
            if let Err(error) = self
                .state
                .agents
                .link_task(&request.agent_id, &id, crate::now_ms())
            {
                tracing::warn!(
                    agent_id = %request.agent_id,
                    task_id = %id,
                    error = ?error,
                    "trigger task link failed"
                );
            }
        }

        let task_state = self.state.clone();
        let task_id = id.clone();
        let _ = tokio::runtime::Handle::try_current().map(|handle| {
            handle.spawn(async move {
                if let Err(error) = crate::run_task(&task_state, &task_id, create_request).await {
                    crate::fail(&task_state, &task_id, &error);
                }
            });
        });
        Ok(id)
    }

    fn task_active(&self, task_id: &str) -> bool {
        let store = crate::lock_tasks(&self.state.tasks);
        store
            .get(task_id)
            .map(|task| crate::production::is_active(&task.view.status))
            .unwrap_or(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::triggers::security::{hash_secret, hex_decode, hmac_sha256_hex};
    use crate::triggers::service::fakes::{FakeAgents, FakeTasks};
    use crate::triggers::store::TriggerStore;
    use std::net::SocketAddr;
    use std::path::PathBuf;

    fn bearer_ok(headers: &HeaderMap) -> bool {
        headers
            .get(axum::http::header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            == Some("Bearer test-token-at-least-16")
    }

    async fn spawn_test_server() -> (PathBuf, FakeTasks, String, tokio::task::JoinHandle<()>) {
        let dir = std::env::temp_dir().join(format!("haru-triggers-http-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let agents = FakeAgents::with_agent("byte", "Byte", true);
        let tasks = FakeTasks::default();
        let service = Arc::new(TriggerService::new(
            Arc::new(TriggerStore::new(&dir)),
            Arc::new(agents),
            Arc::new(tasks.clone()),
        ));
        let app = router(service, Arc::new(bearer_ok as fn(&HeaderMap) -> bool));
        let listener = tokio::net::TcpListener::bind((SocketAddr::from(([127, 0, 0, 1], 0))))
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        (dir, tasks, format!("http://{addr}"), handle)
    }

    #[tokio::test]
    async fn http_crud_auth_manual_and_webhook_end_to_end() {
        let (dir, tasks, base, handle) = spawn_test_server().await;
        let client = reqwest::Client::new();
        let auth = "test-token-at-least-16";

        // Unauthenticated CRUD is refused.
        let resp = client
            .get(format!("{base}/v1/triggers"))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 401);
        // Well-formed body: the handler's auth check is what refuses it
        // (a malformed body is a 422 from the JSON extractor first, the
        // same ordering as the existing task routes).
        let resp = client
            .post(format!("{base}/v1/triggers"))
            .json(&serde_json::json!({
                "agent_id": "byte",
                "kind": "manual",
                "prompt_template": "deploy {{payload.env}}",
                "dir": dir.to_string_lossy(),
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 401);

        // Create a manual trigger with auth.
        let resp = client
            .post(format!("{base}/v1/triggers"))
            .bearer_auth(auth)
            .json(&serde_json::json!({
                "agent_id": "byte",
                "kind": "manual",
                "prompt_template": "deploy {{payload.env}}",
                "dir": dir.to_string_lossy(),
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 201);
        let list = client
            .get(format!("{base}/v1/triggers"))
            .bearer_auth(auth)
            .send()
            .await
            .unwrap();
        assert_eq!(list.status(), 200);
        let created_id = {
            let value: Value = list.json().await.unwrap();
            assert_eq!(value.as_array().unwrap().len(), 1);
            value[0]["id"].as_str().unwrap().to_string()
        };

        // Manual fire requires auth, then fires through the task path.
        let resp = client
            .post(format!("{base}/v1/triggers/{created_id}/fire"))
            .json(&serde_json::json!({"payload": {"env": "prod"}}))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 401);
        let resp = client
            .post(format!("{base}/v1/triggers/{created_id}/fire"))
            .bearer_auth(auth)
            .json(&serde_json::json!({"payload": {"env": "prod"}}))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 202);
        assert_eq!(tasks.count(), 1);
        assert_eq!(tasks.last_prompt(), "deploy prod");

        // Webhook trigger: secret supplied at creation, hash stored.
        let resp = client
            .post(format!("{base}/v1/triggers"))
            .bearer_auth(auth)
            .json(&serde_json::json!({
                "agent_id": "byte",
                "kind": "webhook",
                "secret": "a-very-long-webhook-secret",
                "prompt_template": "event {{payload.action}}",
                "dir": dir.to_string_lossy(),
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 201);
        let webhook_id = {
            let value: Value = resp.json().await.unwrap();
            assert!(
                value.get("secret").is_none(),
                "supplied secret must not echo back"
            );
            assert_eq!(
                value["trigger"]["secret_hash"].as_str().unwrap(),
                hash_secret("a-very-long-webhook-secret")
            );
            value["trigger"]["id"].as_str().unwrap().to_string()
        };

        let body = br#"{"action":"opened"}"#.to_vec();
        let sign = |delivery: &str, ts: i64| {
            let key = hex_decode(&hash_secret("a-very-long-webhook-secret")).unwrap();
            let mut msg = ts.to_string().into_bytes();
            msg.push(b'.');
            msg.extend_from_slice(&body);
            (
                format!("sha256={}", hmac_sha256_hex(&key, &msg)),
                ts.to_string(),
                delivery.to_string(),
            )
        };

        // No bearer needed with a valid HMAC; agent free after finishing.
        tasks.finish("task-1");
        let (sig, ts, delivery) = sign("d-100", crate::now_ms());
        let resp = client
            .post(format!("{base}/v1/triggers/{webhook_id}/webhook"))
            .header("x-haru-signature", sig.clone())
            .header("x-haru-timestamp", ts.clone())
            .header("x-haru-delivery-id", delivery)
            .body(body.clone())
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 202, "webhook failed");
        assert_eq!(tasks.count(), 2);
        assert_eq!(tasks.last_prompt(), "event opened");

        // Replay of the identical delivery+signature is rejected.
        let resp = client
            .post(format!("{base}/v1/triggers/{webhook_id}/webhook"))
            .header("x-haru-signature", sig)
            .header("x-haru-timestamp", ts)
            .header("x-haru-delivery-id", "d-100")
            .body(body.clone())
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 409);
        assert_eq!(tasks.count(), 2);

        // Forged signature is refused without any task.
        let resp = client
            .post(format!("{base}/v1/triggers/{webhook_id}/webhook"))
            .header("x-haru-signature", format!("sha256={}", "f".repeat(64)))
            .header("x-haru-timestamp", crate::now_ms().to_string())
            .header("x-haru-delivery-id", "d-forged")
            .body(body)
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 401);
        assert_eq!(tasks.count(), 2);

        handle.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn manual_payload_unwraps_payload_key() {
        assert_eq!(
            manual_payload(br#"{"payload":{"a":1}}"#),
            serde_json::json!({"a": 1})
        );
        assert_eq!(manual_payload(br#"{"a":1}"#), serde_json::json!({"a": 1}));
        assert_eq!(manual_payload(b""), serde_json::json!({}));
    }
}
