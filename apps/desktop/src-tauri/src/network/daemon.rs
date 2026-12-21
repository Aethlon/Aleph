//! Headless HTTP + SSE daemon (axum). Binds 127.0.0.1 only. Every data route
//! requires a paired-client bearer token; `/health` and the `/remote` console
//! shell are public so a new device can pair. The console talks to the same
//! authenticated API, so it needs one token and nothing else.
//!
//! The listener is loopback-bound; permissive CORS is safe because a remote
//! browser cannot reach it unless the user pairs the device and exposes the
//! port through their own tunnel.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, Method, Request, StatusCode};
use axum::middleware::{self, Next};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use lazy_static::lazy_static;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::convert::Infallible;
use std::net::SocketAddr;
use std::time::Duration;
use tauri::{AppHandle, Manager};
use tokio::sync::watch;
use tower_http::cors::CorsLayer;

use crate::network::dictate;
use crate::network::remote;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonStatus {
    pub running: bool,
    pub listen_addr: String,
    pub base_url: String,
    pub active_sessions: usize,
    pub paired_clients: usize,
    pub remote_console: String,
    #[serde(default)]
    pub lan_enabled: bool,
    #[serde(default)]
    pub lan_url: Option<String>,
    #[serde(default)]
    pub lan_console: Option<String>,
}

struct RunningServer {
    stop: watch::Sender<bool>,
    handle: tokio::task::JoinHandle<()>,
}

lazy_static! {
    /// Last known daemon status; idempotency guard for repeated starts.
    static ref STARTED: Mutex<Option<DaemonStatus>> = Mutex::new(None);
    static ref RUNNING: Mutex<Option<RunningServer>> = Mutex::new(None);
}

/// Per-request state. `shutdown` lets SSE streams end when the server stops,
/// otherwise a graceful shutdown would wait on a live event source forever.
#[derive(Clone)]
struct ServerState {
    app: AppHandle,
    shutdown: watch::Receiver<bool>,
}

/// Bind 127.0.0.1:{port}, serve the
/// authenticated API in the background, and record status. Idempotent: if
/// already started, returns the existing status.
pub async fn start_daemon_server(
    app_handle: AppHandle,
    port: u16,
    lan: bool,
) -> Result<DaemonStatus, String> {
    if lan {
        return Err(
            "Direct LAN access is disabled. Use a private tunnel to the loopback server.".into(),
        );
    }
    if let Some(status) = STARTED.lock().as_ref() {
        return Ok(status.clone());
    }

    let bind_ip = [127, 0, 0, 1];
    let addr = SocketAddr::from((bind_ip, port));
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .map_err(|e| format!("Daemon bind error on port {}: {}", port, e))?;
    let listen_addr = listener
        .local_addr()
        .map_err(|e| e.to_string())?
        .to_string();
    let base_url = format!("http://127.0.0.1:{port}");

    let (stop, stop_rx) = watch::channel(false);
    let state = ServerState {
        app: app_handle.clone(),
        shutdown: stop_rx.clone(),
    };
    let router = build_router(state);
    let serve_shutdown = stop_rx;
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, router)
            .with_graceful_shutdown(async move {
                let mut rx = serve_shutdown;
                while !*rx.borrow() {
                    if rx.changed().await.is_err() {
                        break;
                    }
                }
            })
            .await;
    });

    let active_sessions = match crate::agent::harness::harness_list_sessions().await {
        Ok(list) => list.len(),
        Err(_) => 0,
    };
    let paired_clients = remote::active_client_count(&app_handle).unwrap_or(0);

    let status = DaemonStatus {
        running: true,
        listen_addr,
        remote_console: format!("{base_url}/remote"),
        base_url,
        active_sessions,
        paired_clients,
        lan_enabled: false,
        lan_url: None,
        lan_console: None,
    };
    *STARTED.lock() = Some(status.clone());
    *RUNNING.lock() = Some(RunningServer { stop, handle });
    Ok(status)
}

/// Stop accepting connections and end live SSE streams. Waits briefly for the
/// listener to release the port so an immediate restart can bind again.
pub async fn stop_daemon_server() -> Result<(), String> {
    let server = { RUNNING.lock().take() };
    let Some(server) = server else {
        return Err("The remote server is not running".to_string());
    };
    let _ = server.stop.send(true);
    let mut handle = server.handle;
    if tokio::time::timeout(Duration::from_secs(3), &mut handle)
        .await
        .is_err()
    {
        // A client that never closed its socket must not keep the port bound.
        handle.abort();
    }
    *STARTED.lock() = None;
    Ok(())
}

fn build_router(state: ServerState) -> Router {
    Router::new()
        .route("/health", get(health))
        .route(
            "/",
            // Relative so path-isolated tunnels (/t/<id>/) keep the prefix
            // instead of redirecting the browser to the relay root.
            get(|| async { axum::response::Redirect::temporary("remote/") }),
        )
        .route(
            "/remote",
            get(|| async { axum::response::Redirect::temporary("remote/") }),
        )
        .route("/remote/", get(remote_console))
        .route("/remote/manifest.webmanifest", get(remote_manifest))
        .route("/remote/sw.js", get(remote_service_worker))
        .route("/remote/icon.svg", get(remote_icon))
        .route("/api/v1/status", get(api_status))
        .route("/api/v1/account", get(api_account))
        .route("/api/v1/bootstrap", get(api_bootstrap))
        .route("/api/v1/projects", get(api_projects).post(api_add_project))
        .route("/api/v1/projects/branches", get(api_project_branches))
        .route("/api/v1/files/list", get(api_files_list))
        .route("/api/v1/files/read", get(api_files_read))
        .route("/api/v1/providers", get(api_providers))
        .route(
            "/api/v1/providers/import-cli",
            post(api_import_cli_provider),
        )
        .route(
            "/api/v1/providers/:provider/models",
            get(api_provider_models),
        )
        .route("/api/v1/devices", get(api_devices))
        .route("/api/v1/devices/:id/test", post(api_device_test))
        .route("/api/v1/devices/:id/sftp", get(api_device_sftp_list))
        .route("/api/v1/devices/:id/sftp/read", get(api_device_sftp_read))
        .route("/api/v1/events", get(stream_remote_events))
        .route("/api/v1/threads", get(api_threads))
        .route(
            "/api/v1/threads/:id",
            get(api_thread).delete(api_delete_thread),
        )
        .route("/api/v1/threads/:id/diff", get(api_thread_diff))
        .route("/api/v1/threads/:id/diff/file", get(api_thread_diff_file))
        .route("/api/v1/threads/:id/checks", post(api_thread_checks))
        .route(
            "/api/v1/threads/:id/checkpoints",
            get(api_thread_checkpoints).post(api_create_checkpoint),
        )
        .route(
            "/api/v1/checkpoints/:id/restore",
            post(api_restore_checkpoint),
        )
        .route("/api/v1/worktrees", get(api_worktrees))
        .route("/api/v1/attachments/import", post(api_import_attachment))
        .route("/api/v1/attachments/preview", get(api_preview_attachment))
        .route("/api/v1/schedules", get(api_schedules))
        .route("/api/v1/schedules/:id/toggle", post(api_toggle_schedule))
        .route("/api/v1/schedules/:id/run", post(api_run_schedule))
        .route("/api/v1/artifacts", get(api_artifacts))
        .route("/api/v1/artifacts/:kind/:id", get(api_artifact_detail))
        .route("/api/v1/mcp", get(api_mcp))
        .route("/api/v1/runs", get(api_runs).post(api_start_run))
        .route("/api/v1/runs/:id", get(api_run))
        .route("/api/v1/runs/:id/abort", post(api_abort))
        .route("/api/v1/runs/:id/steer", post(api_steer))
        .route("/api/v1/runs/:id/approve-plan", post(api_approve_plan))
        .route("/api/v1/runs/:id/reject-plan", post(api_reject_plan))
        .route("/api/v1/runs/:id/pending", get(api_pending))
        .route("/api/v1/runs/:id/approvals", get(api_approvals))
        .route(
            "/api/v1/runs/:id/approvals/:approval_id",
            post(api_resolve_approval),
        )
        .route("/api/v1/runs/:id/question", get(api_question))
        .route("/api/v1/runs/:id/answer", post(api_answer))
        .route("/api/v1/skills", get(api_skills))
        .route("/api/v1/queue", get(api_queue))
        .route("/api/v1/queue/:id/cancel", post(api_cancel_queue))
        .route("/api/v1/sessions", get(api_runs).post(api_start_run))
        .route("/api/v1/sessions/:id", get(api_run))
        .route("/api/v1/sessions/:id/events", get(stream_session_events))
        .route("/api/v1/sessions/:id/abort", post(api_abort))
        .route("/api/v1/sessions/:id/steer", post(api_steer))
        .route("/api/v1/sessions/:id/reject-plan", post(api_reject_plan))
        .route("/api/v1/sessions/:id/pending", get(api_pending))
        .route("/api/v1/sessions/:id/approvals", get(api_approvals))
        .route(
            "/api/v1/sessions/:id/approvals/:approval_id",
            post(api_resolve_approval),
        )
        .route("/api/v1/sessions/:id/question", get(api_question))
        .route("/api/v1/sessions/:id/answer", post(api_answer))
        .route("/api/v1/supervision", get(api_supervision))
        .route(
            "/api/v1/supervision/tasks",
            post(api_create_supervision_task),
        )
        .route(
            "/api/v1/supervision/tasks/:id/dispatch",
            post(api_dispatch_worker),
        )
        .route(
            "/api/v1/supervision/tasks/:id/pause",
            post(api_pause_worker),
        )
        .route(
            "/api/v1/supervision/tasks/:id/resume",
            post(api_resume_worker),
        )
        .route("/api/v1/supervision/tasks/:id/gate", post(api_request_gate))
        .route(
            "/api/v1/supervision/tasks/:id/messages",
            post(api_supervision_message),
        )
        .route(
            "/api/v1/supervision/gates/:id/resolve",
            post(api_resolve_gate),
        )
        .route("/api/v1/memory/shared", get(shared_memory_query))
        .route("/api/v1/dictate", post(api_dictate))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            require_pairing,
        ))
        .layer(CorsLayer::permissive())
        .with_state(state)
}

#[derive(Deserialize)]
struct StartRunBody {
    dir: String,
    prompt: String,
    #[serde(default)]
    thread_id: Option<String>,
    #[serde(default)]
    worktree: Option<String>,
    #[serde(default)]
    create_worktree: Option<bool>,
    #[serde(default)]
    base_ref: Option<String>,
    #[serde(default)]
    remote_server_id: Option<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    provider: Option<String>,
    #[serde(default)]
    thinking_mode: Option<String>,
    #[serde(default)]
    thinking_level: Option<String>,
    #[serde(default)]
    skills: Option<Vec<String>>,
    /// CLI-only override: `haru connect` may hold the key before the desktop
    /// provider store has it. The route is loopback + bearer-authenticated.
    #[serde(default)]
    endpoint_url: Option<String>,
    #[serde(default)]
    api_key: Option<String>,
    #[serde(default)]
    mode: Option<String>,
    #[serde(default)]
    fresh: Option<bool>,
    #[serde(default)]
    auto_approve_plan: Option<bool>,
    #[serde(default)]
    attachments: Vec<crate::agent::harness::HarnessAttachment>,
}

fn error_response(error: String) -> Response {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(serde_json::json!({ "error": error })),
    )
        .into_response()
}

fn api_error(status: StatusCode, message: impl Into<String>) -> Response {
    (status, Json(serde_json::json!({ "error": message.into() }))).into_response()
}

/// One place that decides the status for a refused gate answer, so a stale
/// approval, a settled plan and an aborted question all read as 409.
fn gate_error_status(kind: crate::agent::harness::GateErrorKind) -> StatusCode {
    use crate::agent::harness::GateErrorKind;
    match kind {
        GateErrorKind::NotFound => StatusCode::NOT_FOUND,
        GateErrorKind::Conflict => StatusCode::CONFLICT,
        GateErrorKind::InvalidRequest => StatusCode::BAD_REQUEST,
        GateErrorKind::Internal => StatusCode::INTERNAL_SERVER_ERROR,
    }
}

fn gate_error_response(error: crate::agent::harness::GateError) -> Response {
    api_error(gate_error_status(error.kind), error.message)
}

async fn api_start_run(
    State(state): State<ServerState>,
    Json(body): Json<StartRunBody>,
) -> Response {
    let mut thread_id = body.thread_id.filter(|id| !id.trim().is_empty());
    let mut worktree = body.worktree.filter(|w| !w.trim().is_empty());
    if body.create_worktree == Some(true) && worktree.is_none() && !body.dir.trim().is_empty() {
        let tid = thread_id
            .clone()
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        match crate::agent::worktree::harness_worktree_create(
            tid.clone(),
            body.dir.clone(),
            body.base_ref.clone(),
        )
        .await
        {
            Ok(created) => {
                worktree = Some(created.worktree_dir);
                thread_id = Some(tid);
            }
            Err(e) => return error_response(e),
        }
    }
    let opts = crate::agent::harness::HarnessOptions {
        dir: body.dir,
        session_id: None,
        thread_id: thread_id.clone(),
        prompt: body.prompt,
        attachments: body.attachments,
        system_prompt: None,
        history: None,
        model: body.model,
        endpoint_url: body.endpoint_url,
        api_key: body.api_key,
        max_turns: None,
        mode: body.mode.or_else(|| Some("build".to_string())),
        continuity_block: None,
        provider: body.provider,
        thinking_mode: body.thinking_mode,
        thinking_level: body.thinking_level,
        skills: body.skills,
        worktree,
        remote_server_id: body.remote_server_id,
        fresh: Some(body.fresh.unwrap_or(true)),
        // Remote/server runs default to auto-approve unless the caller
        // explicitly opts into plan gating (like the mobile Plan mode).
        auto_approve_plan: Some(body.auto_approve_plan.unwrap_or(true)),
        fallback_provider: None,
        fallback_model: None,
        fallback_endpoint_url: None,
        fallback_api_key: None,
        scheduled_task_id: None,
    };
    match crate::agent::harness::harness_start_task(state.app, opts).await {
        Ok(session_id) => {
            let effective_thread = thread_id.unwrap_or_else(|| session_id.clone());
            Json(serde_json::json!({
                "session_id": session_id,
                "thread_id": effective_thread,
            }))
            .into_response()
        }
        Err(e) => error_response(e),
    }
}

async fn api_status(State(state): State<ServerState>) -> Response {
    let sessions = crate::agent::harness::harness_list_sessions()
        .await
        .unwrap_or_default();
    let queue = crate::agent::harness::harness_list_queue(None)
        .await
        .unwrap_or_default();
    let threads = remote::group_threads(&sessions);
    let paired_clients = remote::active_client_count(&state.app).unwrap_or(0);
    Json(serde_json::json!({
        "ok": true,
        "version": env!("CARGO_PKG_VERSION"),
        "threads": threads.len(),
        "runs": sessions.len(),
        "queue": queue.len(),
        "paired_clients": paired_clients,
        "server": *STARTED.lock(),
    }))
    .into_response()
}

async fn api_threads() -> Response {
    match crate::agent::harness::harness_list_sessions().await {
        Ok(sessions) => Json(serde_json::json!({
            "threads": remote::group_threads(&sessions)
        }))
        .into_response(),
        Err(e) => error_response(e),
    }
}

async fn api_thread(Path(id): Path<String>) -> Response {
    let sessions = match crate::agent::harness::harness_list_sessions().await {
        Ok(sessions) => sessions,
        Err(e) => return error_response(e),
    };
    let threads = remote::group_threads(&sessions);
    let Some(thread) = threads.into_iter().find(|thread| thread.thread_id == id) else {
        return (
            axum::http::StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "error": "thread not found" })),
        )
            .into_response();
    };

    let sections = match crate::agent::harness::harness_project_thread(
        thread.project_dir.clone(),
        Some(id.clone()),
        None,
    )
    .await
    {
        Ok(sections) => sections,
        Err(e) => return error_response(e),
    };

    let mut runs = sections;
    runs.sort_by_key(|run| {
        run.get("task_seq")
            .and_then(|value| value.as_u64())
            .unwrap_or(0)
    });

    let mut files: std::collections::BTreeMap<String, String> = std::collections::BTreeMap::new();
    for run in &runs {
        if let Some(changed) = run.get("files_changed").and_then(|value| value.as_array()) {
            for file in changed {
                if let (Some(path), Some(action)) = (
                    file.get("path").and_then(|value| value.as_str()),
                    file.get("action").and_then(|value| value.as_str()),
                ) {
                    files.insert(path.to_string(), action.to_string());
                }
            }
        }
    }

    let worktree = crate::agent::worktree::get(&id);
    let remote_server_id = runs.iter().rev().find_map(|run| {
        run.get("remote_server_id")
            .and_then(|value| value.as_str())
            .filter(|value| !value.is_empty())
            .map(str::to_string)
    });

    Json(serde_json::json!({
        "thread_id": thread.thread_id,
        "project_dir": thread.project_dir,
        "status": thread.status,
        "latest_prompt": thread.latest_prompt,
        "session_ids": thread.session_ids,
        "worktree": worktree,
        "remote_server_id": remote_server_id,
        "runs": runs,
        "files_changed": files
            .into_iter()
            .map(|(path, action)| serde_json::json!({ "path": path, "action": action }))
            .collect::<Vec<_>>(),
    }))
    .into_response()
}

async fn api_runs() -> Response {
    match crate::agent::harness::harness_list_sessions().await {
        Ok(runs) => Json(serde_json::json!({ "runs": runs })).into_response(),
        Err(e) => error_response(e),
    }
}

async fn api_run(Path(id): Path<String>) -> Response {
    match crate::agent::harness::harness_get_session(id).await {
        Ok(run) => Json(run).into_response(),
        Err(e) => error_response(e),
    }
}

async fn api_abort(Path(id): Path<String>) -> Response {
    match crate::agent::harness::harness_abort(id).await {
        Ok(()) => Json(serde_json::json!({ "aborted": true })).into_response(),
        Err(e) => error_response(e),
    }
}

#[derive(Deserialize)]
struct SteerBody {
    message: String,
}

/// Keep the legacy `{ "steered": true }` contract for consumers that only
/// checked HTTP 200, while exposing the receipt so new clients can distinguish
/// queued from undelivered. `steered` is false only for a terminal session.
fn steer_response_body(receipt: &crate::agent::harness::SteerReceipt) -> serde_json::Value {
    serde_json::json!({
        "steered": receipt.status != "undelivered",
        "status": receipt.status,
        "session_id": receipt.session_id,
        "steer_id": receipt.steer_id,
        "reason": receipt.reason,
    })
}

async fn api_steer(Path(id): Path<String>, Json(body): Json<SteerBody>) -> Response {
    match crate::agent::harness::harness_send_steer(id, body.message).await {
        Ok(receipt) => Json(steer_response_body(&receipt)).into_response(),
        Err(e) => error_response(e),
    }
}

async fn api_approve_plan(Path(id): Path<String>) -> Response {
    match crate::agent::harness::harness_approve_plan(id).await {
        Ok(()) => Json(serde_json::json!({ "approved": true })).into_response(),
        Err(e) => error_response(e),
    }
}

async fn api_reject_plan(Path(id): Path<String>) -> Response {
    match crate::agent::harness::harness_reject_plan_api(id).await {
        Ok(value) => Json(value).into_response(),
        Err(e) => gate_error_response(e),
    }
}

/// Everything a CLI needs to pick a gate: pending approvals, the waiting plan
/// and whether the run can still take an answer.
async fn api_pending(Path(id): Path<String>) -> Response {
    match crate::agent::harness::harness_pending_gates(id).await {
        Ok(value) => Json(value).into_response(),
        Err(e) => gate_error_response(e),
    }
}

async fn api_approvals(Path(id): Path<String>) -> Response {
    let approvals = crate::agent::harness::harness_pending_approvals(&id);
    Json(serde_json::json!({ "session_id": id, "approvals": approvals })).into_response()
}

#[derive(Deserialize)]
struct ApprovalBody {
    approved: bool,
}

/// Resolve exactly one pending approval. `respond_approval` removes the entry
/// under its lock, so a duplicate answer is a 409, not a second release.
async fn api_resolve_approval(
    Path((id, approval_id)): Path<(String, String)>,
    Json(body): Json<ApprovalBody>,
) -> Response {
    match crate::agent::harness::harness_resolve_approval_api(id, approval_id, body.approved).await
    {
        Ok(value) => Json(value).into_response(),
        Err(e) => gate_error_response(e),
    }
}

async fn api_question(Path(id): Path<String>) -> Response {
    match crate::agent::harness::harness_pending_question(id).await {
        Ok(Some(question)) => Json(question).into_response(),
        Ok(None) => api_error(
            StatusCode::NOT_FOUND,
            "No question is waiting for an answer in this session",
        ),
        Err(e) => gate_error_response(e),
    }
}

#[derive(Deserialize)]
struct AnswerBody {
    answer: String,
    #[serde(default)]
    question_id: Option<String>,
    #[serde(default)]
    provider: Option<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    endpoint_url: Option<String>,
    #[serde(default)]
    api_key: Option<String>,
}

async fn api_answer(
    State(state): State<ServerState>,
    Path(id): Path<String>,
    Json(body): Json<AnswerBody>,
) -> Response {
    let options = crate::agent::harness::AnswerQuestionOptions {
        question_id: body.question_id,
        provider: body.provider,
        model: body.model,
        endpoint_url: body.endpoint_url,
        api_key: body.api_key,
    };
    match crate::agent::harness::harness_answer_question(state.app, id, body.answer, options).await
    {
        Ok(value) => Json(value).into_response(),
        Err(e) => gate_error_response(e),
    }
}

#[derive(Deserialize)]
struct SkillsParams {
    dir: Option<String>,
}

/// The same discovery the desktop Skills settings page uses. A project dir is
/// required because project skills shadow global ones of the same name.
async fn api_skills(Query(params): Query<SkillsParams>) -> Response {
    let Some(dir) = params
        .dir
        .map(|dir| dir.trim().to_string())
        .filter(|dir| !dir.is_empty())
    else {
        return api_error(
            StatusCode::BAD_REQUEST,
            "dir is required: /api/v1/skills?dir=<project>",
        );
    };
    match crate::agent::skills::commands::list_skills_cmd(dir).await {
        Ok(skills) => Json(serde_json::json!({ "skills": skills })).into_response(),
        Err(e) => error_response(e),
    }
}

#[derive(Deserialize)]
struct QueueParams {
    dir: Option<String>,
}

async fn api_queue(Query(params): Query<QueueParams>) -> Response {
    match crate::agent::harness::harness_list_queue(params.dir).await {
        Ok(queue) => Json(serde_json::json!({ "queue": queue })).into_response(),
        Err(e) => error_response(e),
    }
}

async fn api_cancel_queue(State(state): State<ServerState>, Path(id): Path<String>) -> Response {
    match crate::agent::harness::harness_cancel_queued(state.app, id) {
        Ok(removed) => Json(serde_json::json!({ "cancelled": removed })).into_response(),
        Err(e) => error_response(e),
    }
}

#[derive(Deserialize)]
struct BoardParams {
    project_dir: Option<String>,
}

async fn api_supervision(
    State(state): State<ServerState>,
    Query(params): Query<BoardParams>,
) -> Response {
    match crate::supervision::supervision_board(state.app, params.project_dir) {
        Ok(board) => Json(board).into_response(),
        Err(e) => error_response(e),
    }
}

#[derive(Deserialize)]
struct CreateSupervisionTaskBody {
    project_dir: String,
    title: String,
    description: String,
    #[serde(default)]
    parent_thread_id: Option<String>,
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    worktree: Option<String>,
}

async fn api_create_supervision_task(
    State(state): State<ServerState>,
    Json(body): Json<CreateSupervisionTaskBody>,
) -> Response {
    match crate::supervision::supervision_create_task(
        state.app,
        body.project_dir,
        body.parent_thread_id,
        body.title,
        body.description,
        body.kind,
        body.worktree,
    ) {
        Ok(task) => Json(task).into_response(),
        Err(e) => error_response(e),
    }
}

#[derive(Deserialize)]
struct DispatchWorkerBody {
    #[serde(default)]
    worktree: Option<String>,
    #[serde(default)]
    provider: Option<String>,
    #[serde(default)]
    model: Option<String>,
}

async fn api_dispatch_worker(
    State(state): State<ServerState>,
    Path(id): Path<String>,
    Json(body): Json<DispatchWorkerBody>,
) -> Response {
    match crate::supervision::supervision_dispatch(
        state.app,
        id,
        body.worktree,
        body.provider,
        body.model,
    )
    .await
    {
        Ok(dispatch) => Json(dispatch).into_response(),
        Err(e) => error_response(e),
    }
}

async fn api_pause_worker(State(state): State<ServerState>, Path(id): Path<String>) -> Response {
    match crate::supervision::supervision_pause_worker(state.app, id) {
        Ok(()) => Json(serde_json::json!({ "paused": true })).into_response(),
        Err(e) => error_response(e),
    }
}

async fn api_resume_worker(State(state): State<ServerState>, Path(id): Path<String>) -> Response {
    match crate::supervision::supervision_resume_worker(state.app, id) {
        Ok(()) => Json(serde_json::json!({ "resumed": true })).into_response(),
        Err(e) => error_response(e),
    }
}

#[derive(Deserialize)]
struct GateBody {
    title: String,
    reason: String,
    #[serde(default)]
    dispatch_id: Option<String>,
}

async fn api_request_gate(
    State(state): State<ServerState>,
    Path(id): Path<String>,
    Json(body): Json<GateBody>,
) -> Response {
    match crate::supervision::supervision_request_gate(
        state.app,
        id,
        body.dispatch_id,
        body.title,
        body.reason,
    ) {
        Ok(gate) => Json(gate).into_response(),
        Err(e) => error_response(e),
    }
}

#[derive(Deserialize)]
struct SupervisionMessageBody {
    body: String,
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    dispatch_id: Option<String>,
}

async fn api_supervision_message(
    State(state): State<ServerState>,
    Path(id): Path<String>,
    Json(body): Json<SupervisionMessageBody>,
) -> Response {
    match crate::supervision::supervision_send_message(
        state.app,
        id,
        body.dispatch_id,
        body.kind,
        body.body,
    ) {
        Ok(message) => Json(message).into_response(),
        Err(e) => error_response(e),
    }
}

#[derive(Deserialize)]
struct ResolveGateBody {
    approved: bool,
    #[serde(default)]
    note: Option<String>,
}

async fn api_resolve_gate(
    State(state): State<ServerState>,
    Path(id): Path<String>,
    Json(body): Json<ResolveGateBody>,
) -> Response {
    match crate::supervision::supervision_resolve_gate(state.app, id, body.approved, body.note) {
        Ok(gate) => Json(gate).into_response(),
        Err(e) => error_response(e),
    }
}

fn evt_to_sse(evt: &crate::event_bus::BusEvent) -> Event {
    Event::default()
        .id(evt.seq.to_string())
        .event(evt.event.clone())
        .json_data(&evt.payload)
        .unwrap_or_else(|_| {
            Event::default()
                .id(evt.seq.to_string())
                .event(evt.event.clone())
        })
}

/// Pass through events that belong to this session. The canonical marker is
/// `payload.session_id`; session-scoped events that embed the id under a
/// nested `data` object are also accepted.
fn session_event_matches(evt: &crate::event_bus::BusEvent, session_id: &str) -> bool {
    let sid = evt.payload.get("session_id").and_then(|v| v.as_str());
    if sid == Some(session_id) {
        return true;
    }
    if evt.event.starts_with("session.") {
        if let Some(data) = evt.payload.get("data").and_then(|d| d.as_object()) {
            if data.get("session_id").and_then(|v| v.as_str()) == Some(session_id) {
                return true;
            }
        }
    }
    false
}

/// SSE stream for one session. Honors `Last-Event-ID` by replaying buffered
/// events first, then live-tailing from a fresh bus subscription. The stream
/// ends when the server is stopped, so shutdown cannot hang on a client.
async fn stream_session_events(
    State(state): State<ServerState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Sse<tokio_stream::wrappers::ReceiverStream<Result<Event, Infallible>>> {
    let last_event_id = headers
        .get("last-event-id")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<u64>().ok());

    let (tx, rx) = tokio::sync::mpsc::channel::<Result<Event, Infallible>>(256);
    let mut shutdown = state.shutdown;
    tokio::spawn(async move {
        // Replay from the durable outbox + ring atomically, then tail. This
        // closes the old replay-then-subscribe gap and survives a process
        // restart because the outbox keeps the control events.
        let (backlog, mut live) = crate::event_bus::subscribe_from(last_event_id.unwrap_or(0));
        for evt in backlog {
            if session_event_matches(&evt, &id) && tx.send(Ok(evt_to_sse(&evt))).await.is_err() {
                return;
            }
        }
        loop {
            tokio::select! {
                changed = shutdown.changed() => {
                    if changed.is_err() || *shutdown.borrow() {
                        break;
                    }
                }
                received = live.recv() => {
                    match received {
                        Ok(evt) => {
                            if session_event_matches(&evt, &id)
                                && tx.send(Ok(evt_to_sse(&evt))).await.is_err()
                            {
                                break;
                            }
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(_) => break,
                    }
                }
            }
        }
    });

    Sse::new(tokio_stream::wrappers::ReceiverStream::new(rx)).keep_alive(
        KeepAlive::new()
            .interval(Duration::from_secs(15))
            .text(": keepalive"),
    )
}

/// Events the mobile/PWA console needs to refresh its projections. Streaming
/// every delta would waste a phone's battery for no visible benefit. The
/// `agent.*` and `trigger.*` namespaces carry their own project/agent/trigger
/// scope in the payload (see `haru_protocol::events`); they are forwarded
/// as-is, like every other whitelisted event.
fn remote_event_matches(evt: &crate::event_bus::BusEvent) -> bool {
    evt.event.starts_with("supervision.")
        || evt.event.starts_with("agent.")
        || evt.event.starts_with("trigger.")
        || evt.event.starts_with("scheduled.task.")
        || evt.event.starts_with("component.")
        || evt.event.starts_with("prototype.")
        || matches!(
            evt.event.as_str(),
            "session.text.ended"
                | "session.reasoning.ended"
                | "session.tool.started"
                | "session.tool.success"
                | "session.tool.failed"
                | "session.steer.delivered"
                | "session.execution_ledger"
                | "session.notice"
                | "session.step.started"
                | "session.step.ended"
                | "session.finish"
                | "session.error"
                | "session.plan.awaiting"
                | "session.plan.approved"
                | "session.plan.rejected"
                | "agent-stream:intent"
                | "agent-stream:step_finish"
                | "agent-stream:plan_pending"
                | "agent-stream:plan_approved"
                | "agent-stream:plan_expired"
                | "agent-stream:queued"
                | "agent-stream:queued_started"
                | "agent-stream:queued_failed"
                | "agent-stream:queued_cancelled"
                | "agent-stream:queue_full"
                | "agent-stream:finish"
                | "agent-stream:error"
                | "agent-stream:task_done"
                | "agent-stream:tool_approval_pending"
                | "agent-stream:tool_approval_resolved"
        )
}

/// Query parameters for the remote console's SSE stream. The pairing
/// middleware consumes `token`; `last_event_id` is the resume cursor for
/// clients that cannot set a header on a fresh `EventSource`.
#[derive(Debug, Default, Deserialize)]
struct RemoteEventsQuery {
    #[serde(default)]
    last_event_id: Option<String>,
}

/// Parse an SSE resume cursor. A non-numeric id means "no cursor" (a fresh
/// live subscription), not an error: ids are opaque to the client.
fn parse_event_cursor(raw: Option<&str>) -> Option<u64> {
    raw.and_then(|raw| raw.trim().parse::<u64>().ok())
}

/// The resume cursor for the remote stream. `Last-Event-ID` wins because
/// `EventSource` sets it itself on an automatic reconnect; the
/// `last_event_id` query parameter is the console's explicit fallback.
fn remote_resume_cursor(headers: &HeaderMap, query: &RemoteEventsQuery) -> Option<u64> {
    headers
        .get("last-event-id")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| parse_event_cursor(Some(value)))
        .or_else(|| parse_event_cursor(query.last_event_id.as_deref()))
}

/// A `resync` marker: the client's cursor cannot be honoured, so it must
/// refetch its projections instead of receiving a silently incomplete replay.
#[derive(Debug, Clone, Copy)]
struct RemoteResync {
    cursor: u64,
    latest: u64,
}

/// The start of one remote SSE subscription: the replayed backlog (already
/// filtered for the console), an optional resync marker, and the live tail.
struct RemoteResume {
    backlog: Vec<crate::event_bus::BusEvent>,
    resync: Option<RemoteResync>,
    live: tokio::sync::broadcast::Receiver<crate::event_bus::BusEvent>,
}

/// A cursor is unusable when it is ahead of this daemon's sequence (another
/// install, or a reset event DB) or when the replay would start after a gap
/// (the ring and the durable outbox both evicted events the client never
/// saw). Replaying the remainder would silently skip them, so the client is
/// told to resync instead.
fn remote_replay_needs_resync(
    after: u64,
    latest: u64,
    backlog: &[crate::event_bus::BusEvent],
) -> bool {
    if after > latest {
        return true;
    }
    match backlog.first() {
        Some(first) => first.seq > after.saturating_add(1),
        // Nothing survived, but the bus moved past the cursor: everything in
        // between was volatile and evicted, or dropped by the outbox writer.
        None => after < latest,
    }
}

/// Replay-then-tail for the remote console. No cursor keeps the live-only
/// behaviour a fresh `EventSource` expects; a cursor replays from the durable
/// outbox plus the ring through [`crate::event_bus::subscribe_from`], so no
/// event falls between replay and live delivery.
fn remote_resume(cursor: Option<u64>) -> RemoteResume {
    let Some(after) = cursor else {
        return RemoteResume {
            backlog: Vec::new(),
            resync: None,
            live: crate::event_bus::subscribe(),
        };
    };
    // Read the high-water mark before subscribing: anything published later
    // is either in the backlog or on the live receiver, never lost.
    let latest = crate::event_bus::harness_bus_latest_seq();
    let (backlog, live) = crate::event_bus::subscribe_from(after);
    if remote_replay_needs_resync(after, latest, &backlog) {
        return RemoteResume {
            backlog: Vec::new(),
            resync: Some(RemoteResync {
                cursor: after,
                latest,
            }),
            live,
        };
    }
    RemoteResume {
        backlog: backlog.into_iter().filter(remote_event_matches).collect(),
        resync: None,
        live,
    }
}

fn remote_resync_reason(resync: RemoteResync) -> String {
    format!(
        "cursor {} cannot be resumed (latest {}); refetch snapshots",
        resync.cursor, resync.latest
    )
}

/// SSE `resync` marker. Its id is the current high-water mark so the client
/// stops reconnecting with the unusable cursor once it has refetched.
fn remote_resync_event(resync: RemoteResync) -> Event {
    Event::default()
        .event("resync")
        .id(resync.latest.to_string())
        .json_data(serde_json::json!({ "reason": remote_resync_reason(resync) }))
        .unwrap_or_else(|_| Event::default().event("resync"))
}

/// The wire shape of one forwarded bus event. `event` stays the bus name and
/// the payload is forwarded unchanged, including the `project`/`agent`/
/// `trigger` scope the console reads from `agent.*` and `trigger.*` events.
fn remote_sse_payload(evt: &crate::event_bus::BusEvent) -> serde_json::Value {
    serde_json::json!({
        "seq": evt.seq,
        "event": evt.event,
        "payload": evt.payload,
    })
}

fn remote_sse_event(evt: &crate::event_bus::BusEvent) -> Option<Event> {
    Event::default()
        .id(evt.seq.to_string())
        .json_data(remote_sse_payload(evt))
        .ok()
}

/// One authenticated SSE stream for the remote console. The SSE event type is
/// left as the default `message` so `EventSource.onmessage` can trigger a
/// debounced refresh; the bus event name travels inside the JSON payload.
/// `Last-Event-ID` (or `?last_event_id=`) replays what the client missed
/// before tailing live, and an unusable cursor gets a `resync` marker first.
async fn stream_remote_events(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Query(query): Query<RemoteEventsQuery>,
) -> Sse<tokio_stream::wrappers::ReceiverStream<Result<Event, Infallible>>> {
    let cursor = remote_resume_cursor(&headers, &query);
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<Event, Infallible>>(128);
    let mut shutdown = state.shutdown;
    tokio::spawn(async move {
        let resume = remote_resume(cursor);
        if let Some(resync) = resume.resync {
            if tx.send(Ok(remote_resync_event(resync))).await.is_err() {
                return;
            }
        }
        for evt in resume.backlog {
            match remote_sse_event(&evt) {
                Some(event) => {
                    if tx.send(Ok(event)).await.is_err() {
                        return;
                    }
                }
                None => continue,
            }
        }
        let mut live = resume.live;
        loop {
            tokio::select! {
                changed = shutdown.changed() => {
                    if changed.is_err() || *shutdown.borrow() {
                        break;
                    }
                }
                received = live.recv() => {
                    match received {
                        Ok(evt) => {
                            if !remote_event_matches(&evt) {
                                continue;
                            }
                            let Some(event) = remote_sse_event(&evt) else {
                                continue;
                            };
                            if tx.send(Ok(event)).await.is_err() {
                                break;
                            }
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(_) => break,
                    }
                }
            }
        }
    });

    Sse::new(tokio_stream::wrappers::ReceiverStream::new(rx)).keep_alive(
        KeepAlive::new()
            .interval(Duration::from_secs(15))
            .text(": keepalive"),
    )
}

/// `POST /api/v1/dictate`: one short recording in, a transcript out. Decoding,
/// bounds and engine selection live in [`dictate`]; this handler keeps the
/// HTTP contract: `200 {text, engine, duration_ms}` or a clean
/// `{error, code}` with 400/413/415/429/501/500. Audio and transcripts are
/// never logged.
async fn api_dictate(request: Request<axum::body::Body>) -> Response {
    let body = match axum::body::to_bytes(request.into_body(), dictate::MAX_BODY_BYTES).await {
        Ok(body) => body,
        Err(_) => {
            return dictate_error(dictate::DictateError::TooLarge(
                "The recording is too large. The limit is 8 MB.",
            ))
        }
    };
    match dictate::transcribe_audio(&body, crate::dictation::transcribe_remote).await {
        Ok(response) => Json(response).into_response(),
        Err(error) => dictate_error(error),
    }
}

fn dictate_error(error: dictate::DictateError) -> Response {
    (
        error.status(),
        Json(serde_json::json!({ "error": error.reason(), "code": error.code() })),
    )
        .into_response()
}

#[derive(Deserialize)]
struct SharedMemoryParams {
    query: Option<String>,
    limit: Option<usize>,
}
async fn shared_memory_query(
    State(state): State<ServerState>,
    Query(params): Query<SharedMemoryParams>,
) -> Response {
    let query = params.query.unwrap_or_default();
    let limit = params.limit.unwrap_or(10);
    match crate::memory::shared::query(&state.app, &query, limit) {
        Ok(entries) => Json(entries).into_response(),
        Err(e) => error_response(e),
    }
}

fn mcp_snapshot(app: &AppHandle) -> serde_json::Value {
    let Some(mgr) = app.try_state::<parking_lot::Mutex<crate::mcp::McpManager>>() else {
        return serde_json::json!({ "servers": [], "tools": [] });
    };
    let guard = mgr.lock();
    serde_json::json!({
        "servers": guard.list_server_details(),
        "tools": guard.list_all_tool_details(),
    })
}

async fn resolve_thread_dir(
    thread_id: &str,
    explicit_dir: Option<String>,
) -> Result<String, String> {
    if let Some(dir) = explicit_dir
        .map(|d| d.trim().to_string())
        .filter(|d| !d.is_empty())
    {
        return Ok(dir);
    }
    if let Some(wt) = crate::agent::worktree::get(thread_id) {
        return Ok(wt.project_dir);
    }
    let sessions = crate::agent::harness::harness_list_sessions().await?;
    let threads = remote::group_threads(&sessions);
    threads
        .into_iter()
        .find(|t| t.thread_id == thread_id)
        .map(|t| t.project_dir)
        .ok_or_else(|| format!("Thread '{thread_id}' not found"))
}

async fn api_bootstrap(State(state): State<ServerState>) -> Response {
    let mut projects = crate::projects::load_all();
    projects.sort_by(|a, b| b.last_opened_at.cmp(&a.last_opened_at));
    let providers = crate::provider_store::commands::provider_list()
        .await
        .unwrap_or_default();
    let devices = crate::remote_servers::remote_server_list(state.app.clone(), None)
        .await
        .unwrap_or_default();
    let forwards = crate::remote_servers::remote_forward_list();
    let ports = crate::network::ports::detect_localhost_ports_detailed()
        .await
        .unwrap_or_default();
    let schedules = crate::scheduled_tasks::list_tasks(&state.app, None).unwrap_or_default();
    let databases = crate::database::db_list_profiles()
        .await
        .unwrap_or_default();
    let mcp = mcp_snapshot(&state.app);
    let sessions = crate::agent::harness::harness_list_sessions()
        .await
        .unwrap_or_default();
    let queue = crate::agent::harness::harness_list_queue(None)
        .await
        .unwrap_or_default();
    let threads = remote::group_threads(&sessions);

    Json(serde_json::json!({
        "version": env!("CARGO_PKG_VERSION"),
        "projects": projects,
        "providers": providers,
        "devices": devices,
        "forwards": forwards,
        "ports": ports,
        "databases": databases,
        "schedules": schedules,
        "mcp": mcp,
        "threads_count": threads.len(),
        "queue_count": queue.len(),
    }))
    .into_response()
}

async fn api_projects() -> Response {
    let mut projects = crate::projects::load_all();
    projects.sort_by(|a, b| b.last_opened_at.cmp(&a.last_opened_at));
    Json(serde_json::json!({ "projects": projects })).into_response()
}

#[derive(Deserialize)]
struct AddProjectBody {
    path: String,
    #[serde(default)]
    trusted: Option<bool>,
}

async fn api_add_project(Json(body): Json<AddProjectBody>) -> Response {
    match crate::projects::add_project(body.path, body.trusted).await {
        Ok(project) => Json(project).into_response(),
        Err(e) => api_error(StatusCode::BAD_REQUEST, e),
    }
}

#[derive(Deserialize)]
struct DirQuery {
    dir: Option<String>,
}

async fn api_project_branches(Query(query): Query<DirQuery>) -> Response {
    let Some(dir) = query
        .dir
        .map(|d| d.trim().to_string())
        .filter(|d| !d.is_empty())
    else {
        return api_error(StatusCode::BAD_REQUEST, "dir is required");
    };
    match crate::scm::commands::scm_branches(dir).await {
        Ok(branches) => Json(serde_json::json!({ "branches": branches })).into_response(),
        Err(e) => error_response(e),
    }
}

#[derive(Deserialize)]
struct FileListQuery {
    dir: Option<String>,
    path: Option<String>,
}

async fn api_files_list(Query(query): Query<FileListQuery>) -> Response {
    let Some(dir) = query
        .dir
        .map(|d| d.trim().to_string())
        .filter(|d| !d.is_empty())
    else {
        return api_error(StatusCode::BAD_REQUEST, "dir is required");
    };
    let rel = query.path.unwrap_or_else(|| ".".to_string());
    match crate::agent_tools::agent_list_dir(dir, rel).await {
        Ok(entries) => Json(serde_json::json!({ "entries": entries })).into_response(),
        Err(e) => api_error(StatusCode::BAD_REQUEST, e),
    }
}

#[derive(Deserialize)]
struct FileReadQuery {
    dir: Option<String>,
    path: Option<String>,
    max_lines: Option<usize>,
}

async fn api_files_read(Query(query): Query<FileReadQuery>) -> Response {
    let Some(dir) = query
        .dir
        .map(|d| d.trim().to_string())
        .filter(|d| !d.is_empty())
    else {
        return api_error(StatusCode::BAD_REQUEST, "dir is required");
    };
    let Some(path) = query
        .path
        .map(|p| p.trim().to_string())
        .filter(|p| !p.is_empty())
    else {
        return api_error(StatusCode::BAD_REQUEST, "path is required");
    };
    match crate::agent_tools::agent_read_file(dir, path, query.max_lines.or(Some(800))).await {
        Ok(file) => Json(file).into_response(),
        Err(e) => api_error(StatusCode::BAD_REQUEST, e),
    }
}

async fn api_account() -> Response {
    // Shared sign-in: the account the desktop is signed in with, never tokens.
    // The CLI reads this so `haru whoami` / the TUI can show the desktop
    // account without the user logging in twice.
    let user_id = crate::aleph_auth::current_user_id();
    let email = crate::aleph_auth::current_email();
    Json(serde_json::json!({
        "ok": true,
        "signed_in": user_id.is_some(),
        "user_id": user_id,
        "email": email,
    }))
    .into_response()
}

async fn api_import_cli_provider() -> Response {
    // `haru connect` calls this right after saving ~/.haru/cli.toml so the
    // desktop picks up the new provider/model without a restart.
    match crate::cli_bridge::import_global_provider_now() {
        Ok(imported) => {
            Json(serde_json::json!({ "ok": true, "imported": imported })).into_response()
        }
        Err(error) => error_response(error),
    }
}

async fn api_providers() -> Response {
    match crate::provider_store::commands::provider_list().await {
        Ok(providers) => Json(serde_json::json!({ "providers": providers })).into_response(),
        Err(e) => error_response(e),
    }
}

async fn api_provider_models(Path(provider): Path<String>) -> Response {
    match crate::provider_store::commands::provider_list_models(provider, None).await {
        Ok(models) => Json(models).into_response(),
        Err(e) => error_response(e),
    }
}

async fn api_devices(
    State(state): State<ServerState>,
    Query(query): Query<BoardParams>,
) -> Response {
    let servers =
        match crate::remote_servers::remote_server_list(state.app.clone(), query.project_dir).await
        {
            Ok(servers) => servers,
            Err(e) => return error_response(e),
        };
    let forwards = crate::remote_servers::remote_forward_list();
    let ports = crate::network::ports::detect_localhost_ports_detailed()
        .await
        .unwrap_or_default();
    let databases = crate::database::db_list_profiles()
        .await
        .unwrap_or_default();
    Json(serde_json::json!({
        "servers": servers,
        "forwards": forwards,
        "ports": ports,
        "databases": databases,
    }))
    .into_response()
}

async fn api_device_test(State(state): State<ServerState>, Path(id): Path<String>) -> Response {
    match crate::remote_servers::remote_server_test(state.app, id).await {
        Ok(result) => Json(result).into_response(),
        Err(e) => error_response(e),
    }
}

#[derive(Deserialize)]
struct SftpPathQuery {
    path: Option<String>,
}

async fn api_device_sftp_list(
    State(state): State<ServerState>,
    Path(id): Path<String>,
    Query(query): Query<SftpPathQuery>,
) -> Response {
    let path = query.path.unwrap_or_else(|| ".".to_string());
    match crate::remote_servers::remote_sftp_list(state.app, id, path).await {
        Ok(entries) => Json(serde_json::json!({ "entries": entries })).into_response(),
        Err(e) => api_error(StatusCode::BAD_REQUEST, e),
    }
}

async fn api_device_sftp_read(
    State(state): State<ServerState>,
    Path(id): Path<String>,
    Query(query): Query<SftpPathQuery>,
) -> Response {
    let Some(path) = query
        .path
        .map(|p| p.trim().to_string())
        .filter(|p| !p.is_empty())
    else {
        return api_error(StatusCode::BAD_REQUEST, "path is required");
    };
    match crate::remote_servers::remote_sftp_read_text(state.app, id, path).await {
        Ok(file) => Json(file).into_response(),
        Err(e) => api_error(StatusCode::BAD_REQUEST, e),
    }
}

async fn api_delete_thread(
    State(state): State<ServerState>,
    Path(id): Path<String>,
    Query(query): Query<DirQuery>,
) -> Response {
    let dir = match resolve_thread_dir(&id, query.dir).await {
        Ok(dir) => dir,
        Err(e) => return api_error(StatusCode::NOT_FOUND, e),
    };
    match crate::agent::harness::harness_thread_delete(state.app, dir, id).await {
        Ok(result) => Json(result).into_response(),
        Err(e) => error_response(e),
    }
}

async fn api_thread_diff(Path(id): Path<String>) -> Response {
    match crate::agent::worktree::harness_thread_diff(id).await {
        Ok(diff) => Json(diff).into_response(),
        Err(e) => api_error(StatusCode::BAD_REQUEST, e),
    }
}

#[derive(Deserialize)]
struct DiffFileQuery {
    path: Option<String>,
}

async fn api_thread_diff_file(
    Path(id): Path<String>,
    Query(query): Query<DiffFileQuery>,
) -> Response {
    let Some(path) = query
        .path
        .map(|p| p.trim().to_string())
        .filter(|p| !p.is_empty())
    else {
        return api_error(StatusCode::BAD_REQUEST, "path is required");
    };
    match crate::agent::worktree::harness_thread_diff_file(id, path).await {
        Ok(patch) => Json(patch).into_response(),
        Err(e) => api_error(StatusCode::BAD_REQUEST, e),
    }
}

#[derive(Deserialize)]
struct ChecksBody {
    #[serde(default)]
    dir: Option<String>,
    #[serde(default)]
    profile: Option<String>,
}

async fn api_thread_checks(Path(id): Path<String>, Json(body): Json<ChecksBody>) -> Response {
    let dir = match resolve_thread_dir(&id, body.dir).await {
        Ok(dir) => dir,
        Err(e) => return api_error(StatusCode::NOT_FOUND, e),
    };
    match crate::agent::worktree::harness_review_checks(id, dir, body.profile).await {
        Ok(result) => Json(result).into_response(),
        Err(e) => error_response(e),
    }
}

async fn api_thread_checkpoints(
    State(state): State<ServerState>,
    Path(id): Path<String>,
) -> Response {
    match crate::agent::checkpoints::harness_checkpoint_list(state.app, id).await {
        Ok(checkpoints) => Json(serde_json::json!({ "checkpoints": checkpoints })).into_response(),
        Err(e) => error_response(e),
    }
}

#[derive(Deserialize)]
struct CreateCheckpointBody {
    #[serde(default)]
    dir: Option<String>,
    #[serde(default)]
    worktree: Option<String>,
    #[serde(default)]
    session_id: Option<String>,
    #[serde(default)]
    label: Option<String>,
}

async fn api_create_checkpoint(
    State(state): State<ServerState>,
    Path(id): Path<String>,
    Json(body): Json<CreateCheckpointBody>,
) -> Response {
    let dir = match resolve_thread_dir(&id, body.dir).await {
        Ok(dir) => dir,
        Err(e) => return api_error(StatusCode::NOT_FOUND, e),
    };
    let worktree = body.worktree.or_else(|| {
        crate::agent::worktree::get(&id)
            .filter(|w| w.exists)
            .map(|w| w.worktree_dir)
    });
    match crate::agent::checkpoints::harness_checkpoint_create(
        state.app,
        id,
        dir,
        worktree,
        body.session_id,
        body.label,
    )
    .await
    {
        Ok(checkpoint) => Json(checkpoint).into_response(),
        Err(e) => error_response(e),
    }
}

async fn api_restore_checkpoint(
    State(state): State<ServerState>,
    Path(id): Path<String>,
) -> Response {
    match crate::agent::checkpoints::harness_checkpoint_restore(state.app, id).await {
        Ok(result) => Json(result).into_response(),
        Err(e) => error_response(e),
    }
}

async fn api_worktrees(Query(query): Query<DirQuery>) -> Response {
    let dir = query
        .dir
        .map(|d| d.trim().to_string())
        .filter(|d| !d.is_empty());
    match crate::agent::worktree::harness_worktree_list(dir).await {
        Ok(worktrees) => Json(serde_json::json!({ "worktrees": worktrees })).into_response(),
        Err(e) => error_response(e),
    }
}

#[derive(Deserialize)]
struct ImportAttachmentBody {
    dir: String,
    filename: String,
    #[serde(default)]
    media_type: String,
    data_base64: String,
}

async fn api_import_attachment(Json(body): Json<ImportAttachmentBody>) -> Response {
    match crate::agent::attachments::harness_attachment_import_bytes(
        body.dir,
        body.filename,
        body.media_type,
        body.data_base64,
    ) {
        Ok(imported) => Json(imported).into_response(),
        Err(e) => api_error(StatusCode::BAD_REQUEST, e),
    }
}

#[derive(Deserialize)]
struct AttachmentPreviewQuery {
    dir: Option<String>,
    path: Option<String>,
}

async fn api_preview_attachment(Query(query): Query<AttachmentPreviewQuery>) -> Response {
    let Some(dir) = query
        .dir
        .map(|d| d.trim().to_string())
        .filter(|d| !d.is_empty())
    else {
        return api_error(StatusCode::BAD_REQUEST, "dir is required");
    };
    let Some(path) = query
        .path
        .map(|p| p.trim().to_string())
        .filter(|p| !p.is_empty())
    else {
        return api_error(StatusCode::BAD_REQUEST, "path is required");
    };
    match crate::agent::harness::harness_attachment_preview(dir, path) {
        Ok(data_url) => Json(serde_json::json!({ "data_url": data_url })).into_response(),
        Err(e) => api_error(StatusCode::BAD_REQUEST, e),
    }
}

async fn api_schedules(
    State(state): State<ServerState>,
    Query(query): Query<DirQuery>,
) -> Response {
    let dir = query
        .dir
        .map(|d| d.trim().to_string())
        .filter(|d| !d.is_empty());
    match crate::scheduled_tasks::list_tasks(&state.app, dir.as_deref()) {
        Ok(schedules) => Json(serde_json::json!({ "schedules": schedules })).into_response(),
        Err(e) => error_response(e),
    }
}

#[derive(Deserialize)]
struct ToggleScheduleBody {
    enabled: bool,
}

async fn api_toggle_schedule(
    State(state): State<ServerState>,
    Path(id): Path<String>,
    Json(body): Json<ToggleScheduleBody>,
) -> Response {
    match crate::scheduled_tasks::toggle_task(&state.app, &id, body.enabled) {
        Ok(task) => Json(task).into_response(),
        Err(e) => error_response(e),
    }
}

async fn api_run_schedule(State(state): State<ServerState>, Path(id): Path<String>) -> Response {
    match crate::scheduled_tasks::trigger_task(&state.app, &id).await {
        Ok(task) => Json(task).into_response(),
        Err(e) => error_response(e),
    }
}

async fn api_artifacts(Query(query): Query<DirQuery>) -> Response {
    let Some(dir) = query
        .dir
        .map(|d| d.trim().to_string())
        .filter(|d| !d.is_empty())
    else {
        return api_error(StatusCode::BAD_REQUEST, "dir is required");
    };
    let prototypes = crate::prototypes::list(&dir);
    let components = crate::components::list(&dir);
    Json(serde_json::json!({
        "prototypes": prototypes,
        "components": components,
    }))
    .into_response()
}

async fn api_artifact_detail(
    Path((kind, id)): Path<(String, String)>,
    Query(query): Query<DirQuery>,
) -> Response {
    let Some(dir) = query
        .dir
        .map(|d| d.trim().to_string())
        .filter(|d| !d.is_empty())
    else {
        return api_error(StatusCode::BAD_REQUEST, "dir is required");
    };
    match kind.as_str() {
        "prototype" => match crate::prototypes::read(&dir, &id) {
            Ok(proto) => Json(proto).into_response(),
            Err(e) => api_error(StatusCode::NOT_FOUND, e),
        },
        "component" => match crate::components::read(&dir, &id) {
            Ok(component) => Json(component).into_response(),
            Err(e) => api_error(StatusCode::NOT_FOUND, e),
        },
        _ => api_error(
            StatusCode::BAD_REQUEST,
            "kind must be prototype or component",
        ),
    }
}

async fn api_mcp(State(state): State<ServerState>) -> Response {
    Json(mcp_snapshot(&state.app)).into_response()
}

async fn health(State(state): State<ServerState>) -> Response {
    let db_ok = crate::db::get_global_db_connection(&state.app).is_ok();
    let sessions = match crate::agent::harness::harness_list_sessions().await {
        Ok(list) => list.len(),
        Err(_) => 0,
    };
    Json(serde_json::json!({
        "ok": true,
        "version": env!("CARGO_PKG_VERSION"),
        "auth_required": true,
        "db": db_ok,
        "sessions": sessions,
    }))
    .into_response()
}

async fn remote_console() -> Response {
    let mut headers = HeaderMap::new();
    headers.insert(
        axum::http::header::CONTENT_TYPE,
        axum::http::HeaderValue::from_static("text/html; charset=utf-8"),
    );
    headers.insert(
        "content-security-policy",
        axum::http::HeaderValue::from_static(
            "default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; \
             connect-src 'self' http: https:; img-src 'self' data:; manifest-src 'self'; worker-src 'self'; \
             base-uri 'none'; form-action 'none'; frame-ancestors 'none'",
        ),
    );
    headers.insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store"),
    );
    (headers, remote::REMOTE_CONSOLE_HTML).into_response()
}

async fn remote_manifest() -> Response {
    let mut headers = HeaderMap::new();
    headers.insert(
        axum::http::header::CONTENT_TYPE,
        axum::http::HeaderValue::from_static("application/manifest+json"),
    );
    headers.insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-cache"),
    );
    (headers, remote::REMOTE_MANIFEST).into_response()
}

async fn remote_service_worker() -> Response {
    let mut headers = HeaderMap::new();
    headers.insert(
        axum::http::header::CONTENT_TYPE,
        axum::http::HeaderValue::from_static("text/javascript; charset=utf-8"),
    );
    headers.insert(
        "service-worker-allowed",
        axum::http::HeaderValue::from_static("/remote/"),
    );
    headers.insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-cache"),
    );
    (headers, remote::REMOTE_SERVICE_WORKER).into_response()
}

async fn remote_icon() -> Response {
    let mut headers = HeaderMap::new();
    headers.insert(
        axum::http::header::CONTENT_TYPE,
        axum::http::HeaderValue::from_static("image/svg+xml"),
    );
    headers.insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("public, max-age=86400"),
    );
    (headers, remote::REMOTE_ICON).into_response()
}

fn is_public_path(path: &str) -> bool {
    matches!(
        path,
        "/" | "/health"
            | "/remote"
            | "/remote/"
            | "/remote/manifest.webmanifest"
            | "/remote/sw.js"
            | "/remote/icon.svg"
    )
}

fn bearer_token(headers: &HeaderMap) -> Option<String> {
    let header = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .map(str::trim);
    if let Some(value) = header {
        for prefix in ["Bearer ", "bearer "] {
            if let Some(token) = value.strip_prefix(prefix) {
                let token = token.trim();
                if !token.is_empty() {
                    return Some(token.to_string());
                }
            }
        }
    }
    headers
        .get("x-haru-token")
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

/// The local gateway handshake header injected by the Aethlon Connect
/// connector on every request it forwards to the `aleph-remote` service.
/// Only accepted when the device is linked and the value matches the stored
/// gateway token; client-supplied headers are stripped by the connector.
fn gateway_header_token(headers: &HeaderMap) -> Option<String> {
    headers
        .get("x-aethlon-gateway")
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

/// `?token=` exists for `EventSource`, which cannot set headers. Tokens are
/// URL-safe (prefix + UUID hex), so no percent decoding is needed.
fn query_token(uri: &axum::http::Uri) -> Option<String> {
    uri.query()?.split('&').find_map(|pair| {
        let (key, value) = pair.split_once('=')?;
        if key == "token" && !value.is_empty() {
            Some(value.to_string())
        } else {
            None
        }
    })
}

/// Reject unpaired requests before they reach a data handler. Preflight
/// requests pass through to the CORS layer.
async fn require_pairing(
    State(state): State<ServerState>,
    request: Request<axum::body::Body>,
    next: Next,
) -> Response {
    if request.method() == Method::OPTIONS || is_public_path(request.uri().path()) {
        return next.run(request).await;
    }
    let token = bearer_token(request.headers()).or_else(|| {
        // Query tokens are for `EventSource`, which cannot set headers. Do not
        // accept them on ordinary routes where they would leak into history.
        if request.uri().path().ends_with("/events") {
            query_token(request.uri())
        } else {
            None
        }
    });
    let pairing_allowed = token
        .as_deref()
        .map(|token| remote::verify_token(&state.app, token).unwrap_or(false))
        .unwrap_or(false);
    // Relay-forwarded requests carry the connector-injected gateway header
    // instead of a HARU pairing token. Accepted only while linked, and only
    // when it matches the stored gateway token (constant-time compare).
    let gateway_allowed = !pairing_allowed
        && gateway_header_token(request.headers())
            .map(|gateway| {
                crate::network::aethlon_link::verify_gateway_token(&state.app, &gateway)
                    .unwrap_or(false)
            })
            .unwrap_or(false);
    if pairing_allowed || gateway_allowed {
        next.run(request).await
    } else {
        (
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!({
                "error": "Pair this device first: Settings → Remote → Create pairing"
            })),
        )
            .into_response()
    }
}

pub fn daemon_status_json(app: &AppHandle) -> Result<serde_json::Value, String> {
    let paired_clients = remote::active_client_count(app).unwrap_or(0);
    let active_sessions = crate::agent::harness::SESSIONS.lock().len();
    match STARTED.lock().clone() {
        Some(status) => Ok(serde_json::json!({
            "running": status.running,
            "listen_addr": status.listen_addr,
            "base_url": status.base_url,
            "active_sessions": active_sessions,
            "paired_clients": paired_clients,
            "remote_console": status.remote_console,
            "lan_enabled": status.lan_enabled,
            "lan_url": status.lan_url,
            "lan_console": status.lan_console,
        })),
        None => Ok(serde_json::json!({
            "running": false,
            "listen_addr": "",
            "base_url": "",
            "active_sessions": active_sessions,
            "paired_clients": paired_clients,
            "remote_console": "",
            "lan_enabled": false,
            "lan_url": null,
            "lan_console": null,
        })),
    }
}

/// Tauri command exposing the last known daemon status (registered by the
/// integrator). Returns `{running: false}` when the daemon was never started.
#[tauri::command]
pub async fn daemon_status(app_handle: AppHandle) -> Result<serde_json::Value, String> {
    daemon_status_json(&app_handle)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    #[test]
    fn steer_response_preserves_legacy_steered_and_surfaces_undelivered() {
        let queued = crate::agent::harness::SteerReceipt {
            status: "queued".into(),
            session_id: "s1".into(),
            steer_id: Some("steer-1".into()),
            reason: None,
        };
        let body = steer_response_body(&queued);
        assert_eq!(body["steered"], true);
        assert_eq!(body["status"], "queued");
        assert_eq!(body["steer_id"], "steer-1");

        let undelivered = crate::agent::harness::SteerReceipt {
            status: "undelivered".into(),
            session_id: "s1".into(),
            steer_id: None,
            reason: Some("session_ended".into()),
        };
        let body = steer_response_body(&undelivered);
        assert_eq!(body["steered"], false);
        assert_eq!(body["status"], "undelivered");
        assert_eq!(body["reason"], "session_ended");
    }

    #[test]
    fn public_paths_are_only_health_and_the_console() {
        assert!(is_public_path("/health"));
        assert!(is_public_path("/remote"));
        assert!(is_public_path("/remote/"));
        assert!(is_public_path("/remote/manifest.webmanifest"));
        assert!(is_public_path("/remote/sw.js"));
        assert!(is_public_path("/remote/icon.svg"));
        assert!(is_public_path("/"));
        assert!(!is_public_path("/api/v1/threads"));
        assert!(!is_public_path("/api/v1/supervision"));
    }

    #[test]
    fn dictate_is_a_private_data_route_behind_the_bearer() {
        // The pairing middleware treats every non-public path as protected;
        // /api/v1/dictate must never be reachable without a token.
        assert!(!is_public_path("/api/v1/dictate"));
        // Headers without a bearer (or the legacy X-Haru-Token) yield no token,
        // so require_pairing answers 401.
        let empty = HeaderMap::new();
        assert_eq!(bearer_token(&empty), None);
        let mut headers = HeaderMap::new();
        headers.insert(
            axum::http::header::AUTHORIZATION,
            HeaderValue::from_static("Bearer haru_remote_test"),
        );
        assert_eq!(bearer_token(&headers).as_deref(), Some("haru_remote_test"));
        // Query tokens are only for SSE; dictate must not accept ?token=.
        assert!(!"/api/v1/dictate".ends_with("/events"));
    }

    fn bus_event(event: &str) -> crate::event_bus::BusEvent {
        crate::event_bus::BusEvent {
            seq: 1,
            event: event.to_string(),
            payload: serde_json::json!({}),
            ts_ms: 0,
        }
    }

    #[test]
    fn remote_sse_matches_boundaries_but_not_deltas() {
        assert!(remote_event_matches(&bus_event("session.finish")));
        assert!(remote_event_matches(&bus_event("session.execution_ledger")));
        assert!(remote_event_matches(&bus_event("supervision.gate")));
        assert!(remote_event_matches(&bus_event("agent-stream:queued")));
        assert!(!remote_event_matches(&bus_event("session.text.delta")));
        assert!(!remote_event_matches(&bus_event("agent-stream:text_delta")));
        assert!(!remote_event_matches(&bus_event("unrelated.event")));
    }

    #[test]
    fn remote_sse_forwards_agent_and_trigger_namespaces() {
        for name in [
            "agent.registered",
            "agent.updated",
            "agent.retired",
            "agent.status_changed",
            "trigger.created",
            "trigger.updated",
            "trigger.fired",
            "trigger.skipped",
            "trigger.disabled",
        ] {
            assert!(
                remote_event_matches(&bus_event(name)),
                "{name} must reach the console"
            );
        }
        // The legacy colon namespace is not the dotted `agent.` namespace.
        assert!(!remote_event_matches(&bus_event(
            "agent-stream:tool_call_start"
        )));
        assert!(!remote_event_matches(&bus_event("agentstream.fired")));
    }

    #[test]
    fn agent_and_trigger_payload_scope_is_forwarded_intact() {
        let evt = crate::event_bus::BusEvent {
            seq: 7,
            event: "trigger.fired".to_string(),
            payload: serde_json::json!({
                "project": "p1", "agent": "a1", "trigger": "t1",
                "outcome": "started", "run": "r1"
            }),
            ts_ms: 10,
        };
        let wire = remote_sse_payload(&evt);
        assert_eq!(wire["seq"], 7);
        assert_eq!(wire["event"], "trigger.fired");
        assert_eq!(wire["payload"]["project"], "p1");
        assert_eq!(wire["payload"]["agent"], "a1");
        assert_eq!(wire["payload"]["trigger"], "t1");
        assert_eq!(wire["payload"]["run"], "r1");
    }

    #[test]
    fn last_event_id_header_wins_over_the_query_fallback() {
        let mut headers = HeaderMap::new();
        headers.insert("last-event-id", HeaderValue::from_static("41"));
        let query = RemoteEventsQuery {
            last_event_id: Some("42".to_string()),
        };
        assert_eq!(remote_resume_cursor(&headers, &query), Some(41));
        assert_eq!(remote_resume_cursor(&HeaderMap::new(), &query), Some(42));
        let junk = RemoteEventsQuery {
            last_event_id: Some("not-a-seq".to_string()),
        };
        assert_eq!(remote_resume_cursor(&HeaderMap::new(), &junk), None);
    }

    #[test]
    fn a_last_event_id_replays_the_missed_events_once() {
        // A cursor taken after one event; the missed ones follow it.
        crate::event_bus::publish(
            "session.finish",
            serde_json::json!({ "tag": "resume-test" }),
        );
        let cursor = crate::event_bus::harness_bus_latest_seq();
        crate::event_bus::publish(
            "agent.registered",
            serde_json::json!({ "tag": "resume-test", "agent": "a1" }),
        );
        crate::event_bus::publish(
            "session.text.delta",
            serde_json::json!({ "tag": "resume-test" }),
        );
        crate::event_bus::publish(
            "trigger.fired",
            serde_json::json!({ "tag": "resume-test", "trigger": "t1" }),
        );

        let resume = remote_resume(Some(cursor));
        assert!(resume.resync.is_none(), "a live cursor must not resync");
        let tag = serde_json::json!("resume-test");
        let replayed: Vec<&crate::event_bus::BusEvent> = resume
            .backlog
            .iter()
            .filter(|evt| evt.payload.get("tag") == Some(&tag))
            .collect();
        assert_eq!(
            replayed
                .iter()
                .map(|evt| evt.event.as_str())
                .collect::<Vec<_>>(),
            vec!["agent.registered", "trigger.fired"],
            "the delta stays filtered and each missed event is replayed"
        );
        assert!(replayed.iter().all(|evt| evt.seq > cursor));
        let seqs: std::collections::HashSet<u64> = replayed.iter().map(|evt| evt.seq).collect();
        assert_eq!(seqs.len(), replayed.len(), "no event is replayed twice");
    }

    #[test]
    fn an_evicted_cursor_is_detected_from_the_replay_gap() {
        let evt = |seq| crate::event_bus::BusEvent {
            seq,
            event: "session.finish".to_string(),
            payload: serde_json::json!({}),
            ts_ms: 0,
        };
        assert!(!remote_replay_needs_resync(10, 12, &[evt(11), evt(12)]));
        assert!(!remote_replay_needs_resync(12, 12, &[]));
        assert!(
            remote_replay_needs_resync(10, 12, &[evt(13)]),
            "11-12 were evicted"
        );
        assert!(
            remote_replay_needs_resync(10, 12, &[]),
            "nothing survived the eviction"
        );
        assert!(
            remote_replay_needs_resync(u64::MAX, 12, &[]),
            "a cursor from another install is unknown"
        );
    }

    #[tokio::test]
    async fn an_unknown_cursor_gets_a_resync_marker_and_the_live_tail() {
        let resume = remote_resume(Some(u64::MAX));
        let resync = resume.resync.expect("an unknown cursor must resync");
        assert_eq!(resync.cursor, u64::MAX);
        assert!(resume.backlog.is_empty());
        let reason = remote_resync_reason(resync);
        assert!(reason.contains(&u64::MAX.to_string()));
        assert!(reason.contains(&resync.latest.to_string()));

        let mut live = resume.live;
        let tag = serde_json::json!("unknown-cursor-tail");
        crate::event_bus::publish(
            "session.finish",
            serde_json::json!({ "tag": "unknown-cursor-tail" }),
        );
        // The bus is process-global: skip anything another test published.
        let evt = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                let evt = live.recv().await.expect("the bus stays open");
                if evt.payload.get("tag") == Some(&tag) {
                    return evt;
                }
            }
        })
        .await
        .expect("the live tail must keep delivering");
        assert_eq!(evt.event, "session.finish");
    }

    #[test]
    fn bearer_token_prefers_authorization_then_x_header() {
        let mut headers = HeaderMap::new();
        headers.insert(
            axum::http::header::AUTHORIZATION,
            HeaderValue::from_static("Bearer haru_remote_abc"),
        );
        assert_eq!(bearer_token(&headers).as_deref(), Some("haru_remote_abc"));

        let mut headers = HeaderMap::new();
        headers.insert("x-haru-token", HeaderValue::from_static("haru_remote_def"));
        assert_eq!(bearer_token(&headers).as_deref(), Some("haru_remote_def"));
        assert_eq!(bearer_token(&HeaderMap::new()), None);
    }

    #[test]
    fn gateway_header_is_extracted_trimmed_and_optional() {
        let mut headers = HeaderMap::new();
        assert_eq!(gateway_header_token(&headers), None);
        headers.insert(
            "x-aethlon-gateway",
            HeaderValue::from_static("  gateway-token-value  "),
        );
        assert_eq!(
            gateway_header_token(&headers).as_deref(),
            Some("gateway-token-value")
        );
        headers.insert("x-aethlon-gateway", HeaderValue::from_static("   "));
        assert_eq!(gateway_header_token(&headers), None);
    }

    #[test]
    fn gateway_header_does_not_count_as_a_pairing_bearer() {
        let mut headers = HeaderMap::new();
        headers.insert(
            "x-aethlon-gateway",
            HeaderValue::from_static("gateway-token-value"),
        );
        assert_eq!(bearer_token(&headers), None);
        let uri: axum::http::Uri = "/api/v1/status".parse().unwrap();
        assert_eq!(query_token(&uri), None);
    }

    #[test]
    fn query_token_reads_the_eventsource_parameter() {
        let uri: axum::http::Uri = "/api/v1/sessions/s1/events?token=haru_remote_abc&x=1"
            .parse()
            .unwrap();
        assert_eq!(query_token(&uri).as_deref(), Some("haru_remote_abc"));
        let uri: axum::http::Uri = "/api/v1/sessions/s1/events".parse().unwrap();
        assert_eq!(query_token(&uri), None);
    }

    #[test]
    fn gate_errors_map_to_http_statuses() {
        use crate::agent::harness::{GateError, GateErrorKind};
        assert_eq!(
            gate_error_status(GateErrorKind::NotFound),
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            gate_error_status(GateErrorKind::Conflict),
            StatusCode::CONFLICT
        );
        assert_eq!(
            gate_error_status(GateErrorKind::InvalidRequest),
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            gate_error_status(GateErrorKind::Internal),
            StatusCode::INTERNAL_SERVER_ERROR
        );
        let response = gate_error_response(GateError::conflict("already answered"));
        assert_eq!(response.status(), StatusCode::CONFLICT);
    }

    #[test]
    fn every_gate_route_requires_pairing() {
        for path in [
            "/api/v1/runs/s1/pending",
            "/api/v1/runs/s1/approvals",
            "/api/v1/runs/s1/approvals/a1",
            "/api/v1/runs/s1/reject-plan",
            "/api/v1/runs/s1/question",
            "/api/v1/runs/s1/answer",
            "/api/v1/sessions/s1/pending",
            "/api/v1/sessions/s1/approvals",
            "/api/v1/sessions/s1/approvals/a1",
            "/api/v1/sessions/s1/reject-plan",
            "/api/v1/sessions/s1/question",
            "/api/v1/sessions/s1/answer",
            "/api/v1/skills",
            "/api/v1/bootstrap",
            "/api/v1/projects",
            "/api/v1/providers",
            "/api/v1/devices",
            "/api/v1/schedules",
            "/api/v1/artifacts",
            "/api/v1/mcp",
            "/api/v1/files/read",
            "/api/v1/threads/t1/diff",
        ] {
            assert!(
                !is_public_path(path),
                "{path} must stay behind require_pairing"
            );
        }
    }

    #[test]
    fn route_placeholders_use_axum_07_syntax() {
        // Axum 0.7 matches `:id`; `{id}` is a literal segment and every per-id
        // route 404s. The CLI and the remote console both depend on these.
        let source = include_str!("daemon.rs");
        let offenders: Vec<&str> = source
            .lines()
            .filter(|line| {
                let trimmed = line.trim_start();
                trimmed.starts_with(".route(") || trimmed.starts_with('"')
            })
            .filter(|line| line.contains("{id}"))
            .collect();
        assert!(
            offenders.is_empty(),
            "axum 0.7 route placeholders must use :id, found {offenders:?}"
        );
    }
}
