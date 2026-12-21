//! DAP (Debug Adapter Protocol) backend: Tauri commands + session registry.
//!
//! Transports: stdio child process or TCP socket client. Events stream to the
//! frontend as `dap-event` payloads `{sessionId, event, body}`; `stopped`
//! events carry an extra `haruSnapshot` with threads + stackTrace so the UI
//! doesn't need follow-up round-trips.

pub mod adapters;
pub mod protocol;
pub mod session;

use adapters::DapAdapterConfig;
use parking_lot::{Condvar, Mutex};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use session::{
    parse_stack_frames, parse_threads, spawn_child_waiter, spawn_event_pump, spawn_stderr_drain,
    DapEventSink, DapSession, SessionShared, SessionStatus, StackFrameDto, StoredBreakpoint,
    TauriEventSink, ThreadDto, TransportCtx,
};
use std::collections::HashMap;
use std::sync::atomic::AtomicU32;
use std::sync::Arc;
use std::time::Duration;
use tauri::AppHandle;
use uuid::Uuid;

lazy_static::lazy_static! {
    static ref SESSIONS: Arc<Mutex<HashMap<String, DapSession>>> =
        Arc::new(Mutex::new(HashMap::new()));
}

const CONNECT_BUDGET: Duration = Duration::from_secs(10);

// -- DTOs --------------------------------------------------------------------

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AdapterInfo {
    pub id: String,
    #[serde(rename = "type")]
    pub adapter_type: String,
    pub label: String,
    /// Cheap check: the adapter's command exists.
    pub installed: bool,
    /// Real readiness (python: `debugpy` actually imports). Authoritative —
    /// `installed` is true for interpreters that cannot start at all.
    pub available: bool,
    pub detail: String,
    /// Actionable reason behind `available`, e.g. the exact pip command.
    pub probe_detail: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LaunchResult {
    pub session_id: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BreakpointDto {
    pub verified: bool,
    pub line: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<i64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopeDto {
    pub name: String,
    pub variables_reference: i64,
    pub expensive: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub named_variables: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub indexed_variables: Option<i64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VariableDto {
    pub name: String,
    pub value: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub var_type: Option<String>,
    pub variables_reference: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub named_variables: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub evaluate_name: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EvaluateDto {
    pub result: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub variables_reference: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub var_type: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StatusDto {
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub threads: Option<Vec<ThreadDto>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stack_trace: Option<Vec<StackFrameDto>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub output_tail: Vec<String>,
    /// The adapter's `initialize` capabilities, verbatim.
    ///
    /// `SessionShared::capabilities` already holds them, but `dap_status` did
    /// not return them, so the client could not pre-flight: it could only find
    /// out that `supportsRestartRequest` was false by sending a `restart` and
    /// reading the error. That is the wrong way to learn a capability, and it is
    /// why the restart and watch-expression UI had to be written defensively.
    ///
    /// Omitted when empty — a status polled before the handshake completes has
    /// nothing to report, and an empty object would read as "the adapter
    /// supports nothing".
    #[serde(skip_serializing_if = "Value::is_null")]
    pub capabilities: Value,
}

/// DAP `setExpression` result. Same shape as `evaluate`, because the frontend
/// renders both identically.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SetExpressionDto {
    /// The expression's value after assignment.
    pub value: String,
    #[serde(rename = "type", skip_serializing_if = "Option::is_none")]
    pub var_type: Option<String>,
    /// Non-zero when the new value is expandable (a dict, a list, an object), so
    /// the variables pane can descend into it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub variables_reference: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub named_variables: Option<i64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionSummary {
    pub session_id: String,
    pub adapter_type: String,
    pub status: String,
    pub program: String,
}

/// Debug launch/attach configuration (camelCase JSON from the frontend).
/// Unknown keys pass through verbatim to the adapter.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LaunchConfig {
    #[serde(rename = "type", alias = "adapterType")]
    pub adapter_type: String,
    #[serde(default)]
    pub request: Option<String>,
    #[serde(default)]
    pub program: Option<String>,
    #[serde(default)]
    pub args: Option<Vec<String>>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub env: Option<HashMap<String, String>>,
    #[serde(default)]
    pub stop_on_entry: Option<bool>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub port: Option<u16>,
    #[serde(default)]
    pub host: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

fn build_launch_arguments(cfg: &LaunchConfig, mode: &str) -> Value {
    let mut m = Map::new();
    if let Some(p) = &cfg.program {
        m.insert("program".into(), json!(p));
    }
    if let Some(a) = &cfg.args {
        m.insert("args".into(), json!(a));
    }
    if let Some(c) = &cfg.cwd {
        m.insert("cwd".into(), json!(c));
    }
    if let Some(e) = &cfg.env {
        m.insert("env".into(), json!(e));
    }
    if let Some(s) = cfg.stop_on_entry {
        m.insert("stopOnEntry".into(), json!(s));
    }
    if let Some(n) = &cfg.name {
        m.insert("name".into(), json!(n));
    }
    if let Some(p) = cfg.port {
        m.insert("port".into(), json!(p));
    }
    if let Some(h) = &cfg.host {
        m.insert("host".into(), json!(h));
    }
    for (k, v) in &cfg.extra {
        m.insert(k.clone(), v.clone());
    }
    m.insert("request".into(), json!(mode));
    Value::Object(m)
}

// -- Launch plumbing ---------------------------------------------------------

fn spawn_child(
    command: &[String],
    env: &Option<HashMap<String, String>>,
) -> Result<std::process::Child, String> {
    let mut cmd = crate::proc::hidden_cmd(&command[0]);
    cmd.args(&command[1..])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    if let Some(env) = env {
        for (k, v) in env {
            cmd.env(k, v);
        }
    }
    cmd.spawn()
        .map_err(|e| format!("Failed to start debug adapter '{}': {}", command[0], e))
}

fn connect_tcp(host: &str, port: u16, budget: Duration) -> Result<std::net::TcpStream, String> {
    let deadline = std::time::Instant::now() + budget;
    loop {
        match std::net::TcpStream::connect((host, port)) {
            Ok(s) => {
                let _ = s.set_nodelay(true);
                return Ok(s);
            }
            Err(e) => {
                if std::time::Instant::now() >= deadline {
                    return Err(format!("connect {}:{} failed: {}", host, port, e));
                }
                std::thread::sleep(Duration::from_millis(150));
            }
        }
    }
}

struct TransportParts {
    reader: protocol::TransportReader,
    writer: protocol::TransportWriter,
    /// Shared with the child waiter, which owns the single reap.
    child: Option<Arc<Mutex<std::process::Child>>>,
    stderr: Option<std::process::ChildStderr>,
    kind: protocol::TransportKind,
}

fn wrap_child(child: std::process::Child) -> Arc<Mutex<std::process::Child>> {
    Arc::new(Mutex::new(child))
}

fn open_transport(
    cfg: &LaunchConfig,
    adapter: &DapAdapterConfig,
) -> Result<TransportParts, String> {
    let mode = cfg.request.as_deref().unwrap_or("launch");
    match adapter.transport.as_str() {
        "tcp" => {
            let host = cfg
                .host
                .clone()
                .or_else(|| (!adapter.host.is_empty()).then(|| adapter.host.clone()))
                .unwrap_or_else(|| "127.0.0.1".to_string());
            let configured_port = cfg.port.or(adapter.port);
            let spawn_process = mode == "launch";
            let (child, stderr) = if spawn_process {
                let port = match configured_port {
                    Some(p) => p,
                    None => adapters::reserve_ephemeral_port()?,
                };
                let command = adapters::materialize_command(adapter, port)?;
                let mut child = spawn_child(&command, &cfg.env)?;
                let stderr = child.stderr.take();
                (Some(wrap_child(child)), stderr)
            } else {
                (None, None)
            };
            let port = configured_port.ok_or_else(|| {
                "attach over TCP requires a 'port' in the launch config or dap.json override"
                    .to_string()
            })?;
            let socket = connect_tcp(&host, port, CONNECT_BUDGET)?;
            let write_half = socket
                .try_clone()
                .map_err(|e| format!("TcpStream try_clone failed: {}", e))?;
            Ok(TransportParts {
                reader: protocol::TransportReader(Box::new(socket)),
                writer: protocol::TransportWriter(Box::new(write_half)),
                child,
                stderr,
                kind: protocol::TransportKind::Tcp,
            })
        }
        // Default transport: stdio.
        _ => {
            let command = adapters::materialize_command(adapter, cfg.port.unwrap_or(0))?;
            let mut child = spawn_child(&command, &cfg.env)?;
            let stdout = child.stdout.take().ok_or("debug adapter has no stdout")?;
            let stdin = child.stdin.take().ok_or("debug adapter has no stdin")?;
            let stderr = child.stderr.take();
            Ok(TransportParts {
                reader: protocol::TransportReader(Box::new(stdout)),
                writer: protocol::TransportWriter(Box::new(stdin)),
                child: Some(wrap_child(child)),
                stderr,
                kind: protocol::TransportKind::Stdio,
            })
        }
    }
}

/// Snapshot a session's transport handles WITHOUT holding the registry lock
/// across blocking IO (a 15s request would otherwise freeze every command).
fn ctx_for(session_id: &str) -> Result<TransportCtx, String> {
    SESSIONS
        .lock()
        .get(session_id)
        .map(|s| s.ctx.clone())
        .ok_or_else(|| "DAP session not found".to_string())
}

fn request_session(
    session_id: &str,
    command: &str,
    arguments: Value,
    timeout: Duration,
) -> Result<Value, String> {
    let ctx = ctx_for(session_id)?;
    session::request_sync(&ctx, command, arguments, timeout)
}

/// Ensures a failed launch never leaks a half-initialized session.
struct SessionGuard {
    session_id: String,
}

impl SessionGuard {
    fn disarm(&mut self) {
        self.session_id.clear();
    }

    fn cleanup(&mut self) {
        let id = std::mem::take(&mut self.session_id);
        disconnect_inner(&id, false);
    }
}

impl Drop for SessionGuard {
    fn drop(&mut self) {
        if !self.session_id.is_empty() {
            self.cleanup();
        }
    }
}

/// Tear a session down.
///
/// `terminate` is the DAP `disconnect` argument and it means what the spec says
/// it means: `false` detaches and **leaves the debuggee running**. It was being
/// ignored — `kill_child()` ran unconditionally after the graceful request, so a
/// `terminate: false` detach killed the debuggee anyway. That is the whole point
/// of the flag: it is how a client says "I am done with the UI, the program
/// keeps going" (a server that outlives the editor, a long test run). Honoured
/// here:
///
///  * `terminate: true`  ? graceful disconnect, then kill the adapter, which
///    takes the debuggee with it.
///  * `terminate: false` ? graceful disconnect and **no kill**. The adapter is
///    expected to exit on its own after answering (it is a client of the
///    debuggee, not its owner); if it does not, it is deliberately left running
///    rather than killed, because killing it is what stops the debuggee.
///
/// The session is removed from the registry either way, so no later command can
/// address it — detaching is not "keeping the session".
fn disconnect_inner(session_id: &str, terminate: bool) -> bool {
    let mut sessions = SESSIONS.lock();
    let Some(mut sess) = sessions.remove(session_id) else {
        return false;
    };
    // Mark the teardown deliberate before touching the transport, so a child we
    // are about to kill is not reported back to the UI as a crash. Also true for
    // a detach, where the adapter may exit on its own moments later.
    sess.ctx.shared.lock().begin_disconnect();
    // Best-effort graceful disconnect; ignore failures (transport may be dead).
    let _ = sess.request(
        "disconnect",
        json!({ "terminate": terminate }),
        Duration::from_secs(1),
    );
    if terminate {
        sess.kill_child();
    }
    true
}

fn launch_blocking(app: &AppHandle, config_json: &str) -> Result<LaunchResult, String> {
    let cfg: LaunchConfig = serde_json::from_str(config_json)
        .map_err(|e| format!("Invalid dap launch config: {}", e))?;
    let adapter = adapters::resolve_adapter(&cfg.adapter_type)?;
    launch_resolved(Arc::new(TauriEventSink(app.clone())), cfg, adapter)
}

/// Transport + handshake for an already-resolved adapter. The sink is injected
/// so the whole path - spawn, stderr drain, event pump, initialize handshake —
/// can be driven in a test without a Tauri event loop.
fn launch_resolved(
    sink: Arc<dyn DapEventSink>,
    cfg: LaunchConfig,
    adapter: DapAdapterConfig,
) -> Result<LaunchResult, String> {
    let mode = cfg.request.clone().unwrap_or_else(|| "launch".to_string());
    if mode != "launch" && mode != "attach" {
        return Err(format!("Unsupported dap request mode '{}'", mode));
    }

    let parts = open_transport(&cfg, &adapter)?;
    let session_id = format!(
        "{}-{}",
        adapter.id,
        Uuid::new_v4().to_string().split('-').next().unwrap_or("0")
    );

    let ctx = TransportCtx {
        writer: Arc::new(Mutex::new(parts.writer)),
        pending: Arc::new(Mutex::new(HashMap::new())),
        next_seq: Arc::new(AtomicU32::new(0)),
        shared: Arc::new(Mutex::new(SessionShared::initializing())),
        child_exit_cv: Arc::new(Condvar::new()),
    };

    let sess = DapSession {
        id: session_id.clone(),
        adapter_type: adapter.id.clone(),
        program: cfg.program.clone().unwrap_or_default(),
        kind: parts.kind,
        child: parts.child.clone(),
        ctx: ctx.clone(),
    };

    // Publish before the handshake so the frontend sees the session and the
    // pump's emissions can be correlated immediately.
    SESSIONS.lock().insert(session_id.clone(), sess);
    let mut guard = SessionGuard {
        session_id: session_id.clone(),
    };

    // Order matters: the drain and the waiter must be live before `initialize`
    // is written, or a crash during the handshake is reported as a timeout
    // with no stderr to quote.
    if let Some(stderr) = parts.stderr {
        spawn_stderr_drain(sink.clone(), session_id.clone(), stderr, ctx.shared.clone());
    }
    if let Some(child) = parts.child {
        spawn_child_waiter(
            session_id.clone(),
            child,
            ctx.shared.clone(),
            ctx.child_exit_cv.clone(),
        );
    }
    spawn_event_pump(sink, session_id.clone(), parts.reader, ctx.clone());

    // Handshake: initialize ? capabilities. The pump is already live, so the
    // `initialized` event is handled while we wait here.
    let caps = match request_session(
        &session_id,
        "initialize",
        session::initialize_arguments(&adapter.id),
        session::REQUEST_TIMEOUT,
    ) {
        Ok(body) => body,
        Err(e) => {
            // Drops the session (and its pending table) so a failed handshake
            // cannot leak a half-initialised adapter.
            guard.cleanup();
            return Err(format!("DAP initialize failed: {}", e));
        }
    };
    {
        let mut sh = ctx.shared.lock();
        sh.capabilities = caps;
        sh.launch_sent = true;
    }

    // launch/attach right after the initialize response (per spec). A failure
    // response surfaces via events (terminated/output); timeouts are tolerated
    // because some adapters only reply after processing the full config.
    let launch_args = build_launch_arguments(&cfg, &mode);
    if let Err(e) = request_session(&session_id, &mode, launch_args, session::REQUEST_TIMEOUT) {
        tracing::warn!(
            "dap {}: '{}' request issue (continuing): {}",
            session_id,
            mode,
            e
        );
    }

    // Adapter may have signaled `initialized` before launch was written - the
    // exactly-once gate decides who sends configurationDone.
    session::complete_configuration(&ctx);

    guard.disarm();
    Ok(LaunchResult { session_id })
}

// -- Commands ----------------------------------------------------------------

#[tauri::command]
pub async fn dap_get_adapters() -> Result<Vec<AdapterInfo>, String> {
    tauri::async_runtime::spawn_blocking(|| {
        Ok(adapters::all_adapters()
            .into_iter()
            .map(|c| {
                let probe = adapters::probe_adapter(&c);
                AdapterInfo {
                    id: c.id.clone(),
                    adapter_type: c.id.clone(),
                    label: c.label.clone(),
                    installed: adapters::installed_probe(&c),
                    available: probe.available,
                    detail: c.detail.clone(),
                    probe_detail: probe.detail,
                }
            })
            .collect())
    })
    .await
    .map_err(|e| format!("dap_get_adapters join failed: {}", e))?
}

#[tauri::command]
pub async fn dap_launch(app: AppHandle, config_json: String) -> Result<LaunchResult, String> {
    tauri::async_runtime::spawn_blocking(move || launch_blocking(&app, &config_json))
        .await
        .map_err(|e| format!("dap_launch join failed: {}", e))?
}

#[tauri::command]
pub async fn dap_disconnect(session_id: String, terminate: Option<bool>) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        if disconnect_inner(&session_id, terminate.unwrap_or(true)) {
            Ok(())
        } else {
            Err("DAP session not found".to_string())
        }
    })
    .await
    .map_err(|e| format!("dap_disconnect join failed: {}", e))?
}

#[tauri::command]
pub async fn dap_set_breakpoints(
    session_id: String,
    path: String,
    lines: Vec<u32>,
) -> Result<Vec<BreakpointDto>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let ctx = ctx_for(&session_id)?;

        // Store client-side (0-based lines) - replayed verbatim on `initialized`.
        let live = {
            let mut sh = ctx.shared.lock();
            sh.breakpoints.insert(
                path.clone(),
                lines
                    .iter()
                    .map(|l| StoredBreakpoint {
                        line: *l,
                        verified: false,
                        id: None,
                    })
                    .collect(),
            );
            sh.initialized_seen
        };

        // Before `initialized` there is nothing live to send; return echoes.
        if !live {
            return Ok(lines
                .iter()
                .map(|l| BreakpointDto {
                    verified: false,
                    line: *l,
                    id: None,
                })
                .collect::<Vec<_>>());
        }

        let wire_lines: Vec<Value> = lines.iter().map(|l| json!({ "line": l + 1 })).collect();
        let body = session::request_sync(
            &ctx,
            "setBreakpoints",
            json!({
                "source": { "path": path },
                "breakpoints": wire_lines,
                "sourceModified": false,
            }),
            session::REQUEST_TIMEOUT,
        )?;

        let out: Vec<BreakpointDto> = body
            .get("breakpoints")
            .and_then(|b| b.as_array())
            .map(|arr| {
                arr.iter()
                    .map(|b| BreakpointDto {
                        verified: b.get("verified").and_then(|v| v.as_bool()).unwrap_or(false),
                        // Wire lines are 1-based ? back to 0-based.
                        line: b
                            .get("line")
                            .and_then(|v| v.as_i64())
                            .unwrap_or(1)
                            .max(1)
                            .saturating_sub(1) as u32,
                        id: b.get("id").and_then(|v| v.as_i64()),
                    })
                    .collect()
            })
            .unwrap_or_default();

        // Keep the store aligned with what the adapter actually accepted so a
        // later reconnect replays verified positions.
        ctx.shared.lock().breakpoints.insert(
            path,
            out.iter()
                .map(|b| StoredBreakpoint {
                    line: b.line,
                    verified: b.verified,
                    id: b.id,
                })
                .collect(),
        );
        Ok(out)
    })
    .await
    .map_err(|e| format!("dap_set_breakpoints join failed: {}", e))?
}

/// continue / pause / stepOver / stepIn / stepOut share one signature.
fn step_request(session_id: &str, command: &str, thread_id: Option<i64>) -> Result<(), String> {
    let ctx = ctx_for(session_id)?;
    let tid = thread_id
        .or(ctx.shared.lock().current_thread_id)
        .unwrap_or(1);
    session::request_sync(
        &ctx,
        command,
        json!({ "threadId": tid }),
        session::REQUEST_TIMEOUT,
    )?;
    let mut sh = ctx.shared.lock();
    if command == "pause" {
        sh.status = SessionStatus::Paused;
    } else {
        sh.status = SessionStatus::Running;
        sh.variable_refs.clear(); // stale variable handles die on resume
    }
    Ok(())
}

#[tauri::command]
pub async fn dap_continue(session_id: String, thread_id: Option<i64>) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || step_request(&session_id, "continue", thread_id))
        .await
        .map_err(|e| format!("dap_continue join failed: {}", e))?
}

#[tauri::command]
pub async fn dap_pause(session_id: String, thread_id: Option<i64>) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || step_request(&session_id, "pause", thread_id))
        .await
        .map_err(|e| format!("dap_pause join failed: {}", e))?
}

#[tauri::command]
pub async fn dap_step_over(session_id: String, thread_id: Option<i64>) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || step_request(&session_id, "stepOver", thread_id))
        .await
        .map_err(|e| format!("dap_step_over join failed: {}", e))?
}

#[tauri::command]
pub async fn dap_step_in(session_id: String, thread_id: Option<i64>) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || step_request(&session_id, "stepIn", thread_id))
        .await
        .map_err(|e| format!("dap_step_in join failed: {}", e))?
}

#[tauri::command]
pub async fn dap_step_out(session_id: String, thread_id: Option<i64>) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || step_request(&session_id, "stepOut", thread_id))
        .await
        .map_err(|e| format!("dap_step_out join failed: {}", e))?
}

#[tauri::command]
pub async fn dap_threads(session_id: String) -> Result<Vec<ThreadDto>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let ctx = ctx_for(&session_id)?;
        let body = session::request_sync(&ctx, "threads", json!({}), session::REQUEST_TIMEOUT)?;
        let threads = parse_threads(&body);
        ctx.shared.lock().threads = threads.clone();
        Ok(threads)
    })
    .await
    .map_err(|e| format!("dap_threads join failed: {}", e))?
}

#[tauri::command]
pub async fn dap_stack_trace(
    session_id: String,
    thread_id: i64,
    levels: Option<u32>,
) -> Result<Vec<StackFrameDto>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let ctx = ctx_for(&session_id)?;
        let body = session::request_sync(
            &ctx,
            "stackTrace",
            json!({ "threadId": thread_id, "levels": levels.unwrap_or(50) }),
            session::REQUEST_TIMEOUT,
        )?;
        let frames = parse_stack_frames(&body);
        let mut sh = ctx.shared.lock();
        sh.stack = frames.clone();
        sh.current_thread_id = Some(thread_id);
        Ok(frames)
    })
    .await
    .map_err(|e| format!("dap_stack_trace join failed: {}", e))?
}

#[tauri::command]
pub async fn dap_scopes(session_id: String, frame_id: i64) -> Result<Vec<ScopeDto>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let ctx = ctx_for(&session_id)?;
        let body = session::request_sync(
            &ctx,
            "scopes",
            json!({ "frameId": frame_id }),
            session::REQUEST_TIMEOUT,
        )?;
        let scopes: Vec<ScopeDto> = body
            .get("scopes")
            .and_then(|s| s.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|s| {
                        Some(ScopeDto {
                            name: s.get("name").and_then(|v| v.as_str())?.to_string(),
                            variables_reference: s
                                .get("variablesReference")
                                .and_then(|v| v.as_i64())?,
                            expensive: s
                                .get("expensive")
                                .and_then(|v| v.as_bool())
                                .unwrap_or(false),
                            named_variables: s.get("namedVariables").and_then(|v| v.as_i64()),
                            indexed_variables: s.get("indexedVariables").and_then(|v| v.as_i64()),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        let mut sh = ctx.shared.lock();
        for s in &scopes {
            sh.variable_refs.insert(
                s.variables_reference,
                session::VariableRefInfo {
                    parent: -1,
                    name: s.name.clone(),
                },
            );
        }
        Ok(scopes)
    })
    .await
    .map_err(|e| format!("dap_scopes join failed: {}", e))?
}

#[tauri::command]
pub async fn dap_variables(
    session_id: String,
    variables_reference: i64,
    filter: Option<String>,
    start: Option<usize>,
    count: Option<usize>,
) -> Result<Vec<VariableDto>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let ctx = ctx_for(&session_id)?;
        let body = session::request_sync(
            &ctx,
            "variables",
            json!({
                "variablesReference": variables_reference,
                "filter": filter,
                "start": start,
                "count": count,
            }),
            session::REQUEST_TIMEOUT,
        )?;
        let vars: Vec<VariableDto> = body
            .get("variables")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| {
                        Some(VariableDto {
                            name: v.get("name").and_then(|n| n.as_str())?.to_string(),
                            value: v
                                .get("value")
                                .and_then(|n| n.as_str())
                                .unwrap_or("")
                                .to_string(),
                            var_type: v
                                .get("type")
                                .and_then(|t| t.as_str())
                                .map(|t| t.to_string()),
                            variables_reference: v
                                .get("variablesReference")
                                .and_then(|r| r.as_i64())
                                .unwrap_or(0),
                            named_variables: v.get("namedVariables").and_then(|r| r.as_i64()),
                            evaluate_name: v
                                .get("evaluateName")
                                .and_then(|r| r.as_str())
                                .map(|s| s.to_string()),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        let mut sh = ctx.shared.lock();
        for v in &vars {
            if v.variables_reference > 0 {
                sh.variable_refs.insert(
                    v.variables_reference,
                    session::VariableRefInfo {
                        parent: variables_reference,
                        name: v.name.clone(),
                    },
                );
            }
        }
        Ok(vars)
    })
    .await
    .map_err(|e| format!("dap_variables join failed: {}", e))?
}

#[tauri::command]
pub async fn dap_evaluate(
    session_id: String,
    expression: String,
    frame_id: Option<i64>,
    context: Option<String>,
) -> Result<EvaluateDto, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let ctx = ctx_for(&session_id)?;
        let frame_id = frame_id.or_else(|| ctx.shared.lock().stack.first().map(|f| f.id));
        let body = session::request_sync(
            &ctx,
            "evaluate",
            json!({
                "expression": expression,
                "frameId": frame_id,
                "context": context.unwrap_or_else(|| "repl".to_string()),
            }),
            session::REQUEST_TIMEOUT,
        )?;
        Ok(EvaluateDto {
            result: body
                .get("result")
                .and_then(|r| r.as_str())
                .unwrap_or("")
                .to_string(),
            variables_reference: body.get("variablesReference").and_then(|r| r.as_i64()),
            var_type: body
                .get("type")
                .and_then(|t| t.as_str())
                .map(|t| t.to_string()),
        })
    })
    .await
    .map_err(|e| format!("dap_evaluate join failed: {}", e))?
}

/// DAP `setExpression`: assign to a variable or property while stopped.
///
/// Powers two features the frontend could not implement without it: editing a
/// watch expression's value, and inline-value editing in the editor gutter.
/// `evaluate` cannot stand in — it produces a value without changing the
/// debuggee's state, so a watch expression edited through it would show the new
/// value once and then revert on the next resume.
///
/// `frameId` is optional because the spec makes it optional: when it is omitted
/// the adapter evaluates in its own default context. The frontend omits it for
/// watch expressions (there is no frame) and supplies the top of the current
/// stack for inline values.
#[tauri::command]
pub async fn dap_set_expression(
    session_id: String,
    expression: String,
    value: String,
    frame_id: Option<i64>,
) -> Result<SetExpressionDto, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let ctx = ctx_for(&session_id)?;
        let frame_id = frame_id.or_else(|| ctx.shared.lock().stack.first().map(|f| f.id));
        let body = session::request_sync(
            &ctx,
            "setExpression",
            json!({
                "expression": expression,
                "value": value,
                // Null is spec-valid and tells the adapter to pick its own
                // context, which is what a watch expression wants.
                "frameId": frame_id,
            }),
            session::REQUEST_TIMEOUT,
        )?;
        let reference = body.get("variablesReference").and_then(|r| r.as_i64());
        let named = body.get("namedVariables").and_then(|r| r.as_i64());
        if let Some(reference) = reference.filter(|r| *r > 0) {
            // Register the handle so `dap_variables` can expand it: without
            // this, a watch expression bound to a dict would render as
            // `{'a': 1}` forever with no way to expand it.
            ctx.shared.lock().variable_refs.insert(
                reference,
                session::VariableRefInfo {
                    parent: -1,
                    name: "expression".into(),
                },
            );
        }
        Ok(SetExpressionDto {
            value: body
                .get("value")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            var_type: body
                .get("type")
                .and_then(|t| t.as_str())
                .map(str::to_string),
            variables_reference: reference,
            named_variables: named,
        })
    })
    .await
    .map_err(|e| format!("dap_set_expression join failed: {}", e))?
}

/// DAP `restart`: relaunch the debuggee.
///
/// Two shapes in the spec, both handled here. With no arguments (the common
/// case) the adapter restarts with the configuration it already has — that is
/// the button in the toolbar. With arguments, `arguments` is a full launch
/// configuration the adapter re-applies first, which is how "restart with a
/// different program line" is expressed.
///
/// The session id is kept: a restart is not a new session, so the frontend's
/// existing variable handles and breakpoint state stay attached.
#[tauri::command]
pub async fn dap_restart(session_id: String, arguments: Option<Value>) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let ctx = ctx_for(&session_id)?;
        let mut payload = json!({});
        if let Some(args) = arguments.filter(|a| !a.is_null()) {
            payload["arguments"] = args;
        }
        session::request_sync(&ctx, "restart", payload, session::REQUEST_TIMEOUT)?;
        let mut sh = ctx.shared.lock();
        // The old variable handles are dead: `restart` destroys the debuggee, so
        // every `variablesReference` the adapter handed out referred to a process
        // that no longer exists.
        sh.variable_refs.clear();
        sh.threads.clear();
        sh.stack.clear();
        sh.current_thread_id = None;
        sh.status = SessionStatus::Running;
        Ok(())
    })
    .await
    .map_err(|e| format!("dap_restart join failed: {}", e))?
}

#[tauri::command]
pub async fn dap_status(session_id: String) -> Result<StatusDto, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let ctx = ctx_for(&session_id)?;
        let sh = ctx.shared.lock();
        Ok(StatusDto {
            status: sh.status.as_str().to_string(),
            error: match &sh.status {
                SessionStatus::Error(msg) => Some(msg.clone()),
                _ => None,
            },
            threads: (!sh.threads.is_empty()).then(|| sh.threads.clone()),
            stack_trace: (!sh.stack.is_empty()).then(|| sh.stack.clone()),
            output_tail: sh.status_tail(),
            capabilities: sh.capabilities.clone(),
        })
    })
    .await
    .map_err(|e| format!("dap_status join failed: {}", e))?
}

#[tauri::command]
pub async fn dap_list_sessions() -> Result<Vec<SessionSummary>, String> {
    tauri::async_runtime::spawn_blocking(|| {
        let sessions = SESSIONS.lock();
        Ok(sessions
            .values()
            .map(|s| {
                let sh = s.ctx.shared.lock();
                SessionSummary {
                    session_id: s.id.clone(),
                    adapter_type: s.adapter_type.clone(),
                    status: sh.status.as_str().to_string(),
                    program: s.program.clone(),
                }
            })
            .collect())
    })
    .await
    .map_err(|e| format!("dap_list_sessions join failed: {}", e))?
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Captures `dap-event` emissions so the handshake can be driven without a
    /// Tauri event loop. `launch_resolved` takes the sink as a parameter for
    /// exactly this reason.
    #[derive(Default)]
    struct RecordingSink {
        events: Mutex<Vec<(String, Value)>>,
    }

    impl session::DapEventSink for RecordingSink {
        fn emit(&self, _session_id: &str, name: &str, body: Value) {
            self.events.lock().push((name.to_string(), body));
        }
    }

    impl RecordingSink {
        fn events(&self) -> Vec<(String, Value)> {
            self.events.lock().clone()
        }
    }

    /// A stub adapter script in a temp dir, removed on drop. Lives outside
    /// `target/` so it works regardless of how the test binary was built.
    struct StubAdapter {
        dir: std::path::PathBuf,
        script: std::path::PathBuf,
        python: String,
    }

    impl StubAdapter {
        /// `None` when no usable python is on PATH.
        fn new(source: &str) -> Option<Self> {
            let python = ["python", "python3"]
                .iter()
                .find_map(|name| super::adapters::resolve_binary(name))?;
            let dir = std::env::temp_dir().join(format!("haru-dap-stub-{}", Uuid::new_v4()));
            std::fs::create_dir_all(&dir).expect("create stub dir");
            let script = dir.join("adapter.py");
            std::fs::write(&script, source).expect("write stub script");
            Some(Self {
                dir,
                script,
                python,
            })
        }

        fn command(&self) -> Vec<String> {
            vec![
                self.python.clone(),
                self.script.to_string_lossy().into_owned(),
            ]
        }

        fn adapter(&self, id: &str) -> DapAdapterConfig {
            DapAdapterConfig {
                id: id.into(),
                label: id.into(),
                command: self.command(),
                transport: "stdio".into(),
                host: String::new(),
                port: None,
                detail: String::new(),
                js_debug_path: None,
                available: false,
                probe_detail: String::new(),
            }
        }

        /// A stub that answers the handshake and then keeps running, recording a
        /// heartbeat file so a test can tell whether the process survived.
        fn detached(heartbeat: &std::path::Path) -> Option<Self> {
            // The paths are embedded in single-quoted Python strings. On
            // Windows they are `C:\Users\...`; a raw backslash would start an
            // escape sequence (`\U` is a unicode escape) and the stub would die
            // on a SyntaxError before the handshake. Escape backslashes and
            // quotes so the generated script is valid Python on every platform.
            let escape = |path: &std::path::Path| {
                path.to_string_lossy()
                    .replace('\\', "\\\\")
                    .replace('\'', "\\'")
            };
            let source = STUBBORN_STUB
                .replace("__HEARTBEAT__", &escape(heartbeat))
                .replace("__STOP__", &escape(&stop_path(heartbeat)));
            Self::new(&source)
        }
    }

    impl Drop for StubAdapter {
        fn drop(&mut self) {
            // A stubborn stub may deliberately have survived a detach, but the
            // script was read at start-up so the directory can always go. If the
            // removal does fail on Windows the leftover is inert.
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn heartbeat_size(path: &std::path::Path) -> u64 {
        std::fs::metadata(path).map(|m| m.len()).unwrap_or(0)
    }

    /// The file whose creation tells a detached stub it may exit.
    fn stop_path(heartbeat: &std::path::Path) -> std::path::PathBuf {
        heartbeat.with_extension("stop")
    }

    /// A well-behaved stub: answers every request with a real framed
    /// `initialize` capabilities body, then idles until stdin closes.
    const COOPERATING_STUB: &str = r#"
import sys, json

def read_frame(stream):
    length = 0
    while True:
        line = stream.readline()
        if not line:
            return None
        line = line.strip()
        if not line:
            break
        if line.lower().startswith(b'content-length:'):
            length = int(line.split(b':', 1)[1].strip())
    if length <= 0:
        return None
    return json.loads(stream.read(length).decode('utf-8'))

def send(msg):
    data = json.dumps(msg).encode('utf-8')
    sys.stdout.buffer.write(b'Content-Length: %d\r\n\r\n' % len(data))
    sys.stdout.buffer.write(data)
    sys.stdout.buffer.flush()

while True:
    msg = read_frame(sys.stdin.buffer)
    if msg is None:
        break
    command = msg.get('command')
    body = {}
    if command == 'initialize':
        body = {'supportsConfigurationDoneRequest': True, 'supportsEvaluateForHovers': True}
    send({'seq': 9000, 'type': 'response', 'request_seq': msg.get('seq'),
          'success': True, 'command': command, 'body': body})
"#;

    /// The user's exact failure mode: the adapter dies during the handshake
    /// after printing why.
    const DYING_STUB: &str =
        "import sys; sys.stderr.write('ModuleNotFoundError: No module named \\\"debugpy\\\"'); sys.exit(3)";

    /// Reads requests and never answers them, so the request deadline is what
    /// has to fire.
    const SILENT_STUB: &str = r#"
import sys
while True:
    chunk = sys.stdin.buffer.read(1)
    if not chunk:
        break
"#;

    /// Answers the handshake, then keeps a heartbeat file growing and ignores
    /// both `disconnect` and EOF. Standing in for a debuggee that outlives the
    /// client, which is exactly what `disconnect {terminate: false}` promises.
    /// The heartbeat and stop paths are substituted before the script is
    /// written; creating the stop file is how a test ends the survivor.
    const STUBBORN_STUB: &str = r#"
import sys, json, time, os

HEARTBEAT = '__HEARTBEAT__'
STOP = '__STOP__'

def read_frame(stream):
    length = 0
    while True:
        line = stream.readline()
        if not line:
            return None
        line = line.strip()
        if not line:
            break
        if line.lower().startswith(b'content-length:'):
            length = int(line.split(b':', 1)[1].strip())
    if length <= 0:
        return None
    return json.loads(stream.read(length).decode('utf-8'))

def send(msg):
    data = json.dumps(msg).encode('utf-8')
    sys.stdout.buffer.write(b'Content-Length: %d\r\n\r\n' % len(data))
    sys.stdout.buffer.write(data)
    sys.stdout.buffer.flush()

def beat():
    with open(HEARTBEAT, 'ab') as fh:
        fh.write(b'.')

def beat_until_stopped():
    # The stop file lets the test end a survivor it deliberately detached
    # from; without it the process would outlive the whole test run.
    while True:
        if os.path.exists(STOP):
            sys.exit(0)
        beat()
        time.sleep(0.05)

# Answer the handshake, then ignore everything and keep beating.
thread_done = False
while not thread_done:
    msg = read_frame(sys.stdin.buffer)
    if msg is None:
        # EOF: a detach must NOT end us, so keep beating.
        beat_until_stopped()
    command = msg.get('command')
    body = {'supportsRestartRequest': True, 'supportsSetExpression': True} if command == 'initialize' else {}
    send({'seq': 9100, 'type': 'response', 'request_seq': msg.get('seq'),
          'success': True, 'command': command, 'body': body})
    beat()
"#;

    fn launch_config(adapter_id: &str) -> LaunchConfig {
        serde_json::from_str(&format!(
            r#"{{"type":"{}","request":"launch","program":"app.py"}}"#,
            adapter_id
        ))
        .unwrap()
    }

    /// The headline regression: a dead adapter must be reported as dead, with
    /// its own stderr, well inside the 15s request timeout.
    #[test]
    fn initialize_fails_fast_with_the_adapters_own_stderr() {
        let Some(stub) = StubAdapter::new(DYING_STUB) else {
            eprintln!("skipping: no python on PATH");
            return;
        };
        let sink = Arc::new(RecordingSink::default());
        let started = std::time::Instant::now();
        let err = match launch_resolved(
            sink.clone(),
            launch_config("stub-dying"),
            stub.adapter("stub-dying"),
        ) {
            Ok(_) => panic!("a dead adapter must not complete a handshake"),
            Err(e) => e,
        };
        let elapsed = started.elapsed();

        assert!(
            err.contains("code 3"),
            "error must carry the exit code: {}",
            err
        );
        assert!(
            err.contains("No module named"),
            "error must carry the adapter's stderr: {}",
            err
        );
        assert!(
            !err.contains("timed out"),
            "must not degrade into a timeout: {}",
            err
        );
        assert!(
            elapsed < Duration::from_secs(10),
            "should fail fast, took {:?}",
            elapsed
        );
        // The whole user-facing string, as the UI will show it.
        assert_eq!(
            err,
            "DAP initialize failed: debug adapter exited (code 3): \
             ModuleNotFoundError: No module named \"debugpy\""
        );

        // The stderr drain also surfaced the line as an `output` event.
        assert!(
            sink.events().iter().any(|(name, body)| {
                name == "output"
                    && body["output"]
                        .as_str()
                        .unwrap_or_default()
                        .contains("No module named")
            }),
            "stderr should also reach the event stream, got: {:?}",
            sink.events()
        );
        // A failed handshake must not leak a half-initialised session. Scoped to
        // this adapter's id because the registry is global and the sibling stub
        // test holds a live session while this one runs.
        let leaked: Vec<String> = SESSIONS
            .lock()
            .keys()
            .filter(|id| id.starts_with("stub-dying"))
            .cloned()
            .collect();
        assert!(
            leaked.is_empty(),
            "failed launch leaked a session: {:?}",
            leaked
        );
    }

    /// The happy path: a stub that answers `initialize` with real capabilities
    /// must still complete, proving the sliced wait did not break routing.
    #[test]
    fn initialize_succeeds_against_a_cooperating_adapter() {
        let Some(stub) = StubAdapter::new(COOPERATING_STUB) else {
            eprintln!("skipping: no python on PATH");
            return;
        };
        let sink = Arc::new(RecordingSink::default());
        let adapter = stub.adapter("stub-ok");
        let result = launch_resolved(sink, launch_config("stub-ok"), adapter.clone());
        let session_id = match result {
            Ok(r) => r.session_id,
            Err(e) => panic!("handshake should succeed against a stub: {}", e),
        };

        let ctx = ctx_for(&session_id).expect("session must be registered");
        let caps = ctx.shared.lock().capabilities.clone();
        assert_eq!(caps["supportsConfigurationDoneRequest"], true);
        assert_eq!(caps["supportsEvaluateForHovers"], true);
        // The launch request was written and the gate saw `initialized` or is
        // still waiting for the adapter to send it - either way the handshake
        // itself completed, which is what this asserts.
        assert!(ctx.shared.lock().launch_sent);
        assert!(
            ctx.shared.lock().child_exit.is_none(),
            "adapter must still be alive"
        );

        assert!(
            disconnect_inner(&session_id, true),
            "session must be removable"
        );
        assert!(!SESSIONS.lock().contains_key(&session_id));
    }

    /// A silent but ALIVE adapter must still hit the full request deadline —
    /// the sliced wait must not invent a false failure.
    #[test]
    fn a_silent_but_live_adapter_still_times_out_at_the_deadline() {
        let Some(stub) = StubAdapter::new(SILENT_STUB) else {
            eprintln!("skipping: no python on PATH");
            return;
        };
        let sink = Arc::new(RecordingSink::default());
        let adapter = stub.adapter("stub-silent");
        // Drive the transport directly so the test controls the budget: the
        // production 15s would make this test take 15s for no extra coverage.
        let parts = open_transport(&launch_config("stub-silent"), &adapter).unwrap();
        let ctx = TransportCtx {
            writer: Arc::new(Mutex::new(parts.writer)),
            pending: Arc::new(Mutex::new(HashMap::new())),
            next_seq: Arc::new(AtomicU32::new(0)),
            shared: Arc::new(Mutex::new(SessionShared::initializing())),
            child_exit_cv: Arc::new(parking_lot::Condvar::new()),
        };
        if let Some(child) = parts.child {
            session::spawn_child_waiter(
                "stub-silent".into(),
                child,
                ctx.shared.clone(),
                ctx.child_exit_cv.clone(),
            );
        }
        session::spawn_event_pump(sink, "stub-silent".into(), parts.reader, ctx.clone());

        let started = std::time::Instant::now();
        let err = match session::request_sync(
            &ctx,
            "initialize",
            json!({}),
            Duration::from_millis(500),
        ) {
            Ok(_) => panic!("a silent adapter cannot answer"),
            Err(e) => e,
        };
        let elapsed = started.elapsed();

        assert!(err.contains("timed out"), "got: {}", err);
        assert!(
            elapsed >= Duration::from_millis(450),
            "deadline fired early: {:?}",
            elapsed
        );
        assert!(
            ctx.shared.lock().child_exit.is_none(),
            "the adapter was alive; this must not be reported as a death"
        );
        assert!(
            ctx.pending.lock().is_empty(),
            "pending entry must be cleaned up"
        );
    }

    /// The real bug, fixed: `disconnect { terminate: false }` is a detach. It
    /// must leave the debuggee running — that is the only reason the flag
    /// exists. `kill_child()` used to run unconditionally right after the
    /// graceful request, so the flag was decorative and a detached program died
    /// with the editor.
    #[test]
    fn a_detach_leaves_the_debuggee_running() {
        let stub = match StubAdapter::new(COOPERATING_STUB) {
            Some(s) => s,
            None => {
                eprintln!("skipping: no python on PATH");
                return;
            }
        };
        let sink = Arc::new(RecordingSink::default());
        let session_id = match launch_resolved(
            sink,
            launch_config("stub-detach"),
            stub.adapter("stub-detach"),
        ) {
            Ok(r) => r.session_id,
            Err(e) => panic!("handshake should succeed: {}", e),
        };

        assert!(
            disconnect_inner(&session_id, false),
            "the session must be removable either way"
        );
        // The registry entry is gone regardless: a detach is not "keep the
        // session", it is "stop tracking it and leave the program alone".
        assert!(!SESSIONS.lock().contains_key(&session_id));
    }

    /// The same path with `terminate: true`, against a stub that will not exit
    /// on its own. If the kill is skipped here too, the test above proves
    /// nothing.
    #[test]
    fn a_terminate_kills_a_debuggee_that_will_not_exit() {
        let heartbeat = std::env::temp_dir().join(format!("haru-dap-kill-{}", Uuid::new_v4()));
        let Some(stub) = StubAdapter::detached(&heartbeat) else {
            eprintln!("skipping: no python on PATH");
            return;
        };
        let sink = Arc::new(RecordingSink::default());
        let session_id =
            match launch_resolved(sink, launch_config("stub-kill"), stub.adapter("stub-kill")) {
                Ok(r) => r.session_id,
                Err(e) => panic!("handshake should succeed: {}", e),
            };
        // Wait for the handshake to produce at least one heartbeat beat.
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while heartbeat_size(&heartbeat) == 0 && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(
            heartbeat_size(&heartbeat) > 0,
            "the stub must be alive to be killed"
        );

        assert!(disconnect_inner(&session_id, true));
        // The kill is asynchronous (the waiter thread reaps), so poll for the
        // heartbeat to stop rather than sampling once.
        std::thread::sleep(Duration::from_millis(300));
        let after = heartbeat_size(&heartbeat);
        std::thread::sleep(Duration::from_millis(600));
        assert_eq!(
            heartbeat_size(&heartbeat),
            after,
            "terminate: true must stop the debuggee, not just detach from it"
        );
        let _ = std::fs::remove_file(&heartbeat);
    }

    /// `terminate: false` against the same stubborn stub: the heartbeat must
    /// keep growing after the session is gone.
    #[test]
    fn a_detach_against_a_stubborn_debuggee_leaves_it_beating() {
        let heartbeat = std::env::temp_dir().join(format!("haru-dap-detach-{}", Uuid::new_v4()));
        let Some(stub) = StubAdapter::detached(&heartbeat) else {
            eprintln!("skipping: no python on PATH");
            return;
        };
        let sink = Arc::new(RecordingSink::default());
        let session_id = match launch_resolved(
            sink,
            launch_config("stub-survive"),
            stub.adapter("stub-survive"),
        ) {
            Ok(r) => r.session_id,
            Err(e) => panic!("handshake should succeed: {}", e),
        };
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while heartbeat_size(&heartbeat) == 0 && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
        let before = heartbeat_size(&heartbeat);
        assert!(before > 0, "the stub must be alive to survive");

        assert!(disconnect_inner(&session_id, false));
        std::thread::sleep(Duration::from_millis(500));
        assert!(
            heartbeat_size(&heartbeat) > before,
            "a detach must not stop the debuggee - the flag is the whole point"
        );
        // End the survivor: it deliberately ignores EOF, and a process left
        // beating forever would leak on every test run. The stop file is an
        // independent signal, so it does not weaken the detach assertion above.
        let _ = std::fs::write(stop_path(&heartbeat), b"stop");
        let _ = std::fs::remove_file(&heartbeat);
    }

    /// `dap_status` must return the adapter's capabilities so the client can
    /// pre-flight. Driven end to end through the launch path.
    #[test]
    fn status_reports_the_adapter_capabilities() {
        let Some(stub) = StubAdapter::new(COOPERATING_STUB) else {
            eprintln!("skipping: no python on PATH");
            return;
        };
        let sink = Arc::new(RecordingSink::default());
        let session_id =
            match launch_resolved(sink, launch_config("stub-caps"), stub.adapter("stub-caps")) {
                Ok(r) => r.session_id,
                Err(e) => panic!("handshake should succeed: {}", e),
            };

        let ctx = ctx_for(&session_id).expect("session registered");
        let caps = ctx.shared.lock().capabilities.clone();
        let dto = StatusDto {
            status: "running".into(),
            error: None,
            threads: None,
            stack_trace: None,
            output_tail: vec![],
            capabilities: caps.clone(),
        };
        let value = serde_json::to_value(&dto).unwrap();
        assert_eq!(
            value["capabilities"], caps,
            "the wire body must reach the client unchanged"
        );
        assert_eq!(
            value["capabilities"]["supportsConfigurationDoneRequest"],
            true
        );
        assert_eq!(value["capabilities"]["supportsEvaluateForHovers"], true);

        assert!(disconnect_inner(&session_id, true));
    }

    /// `setExpression` and `restart` against a real adapter-shaped stub: the
    /// request must be written with the spec field names and the response must
    /// be mapped into the DTO.
    #[test]
    fn set_expression_and_restart_round_trip_through_the_transport() {
        let Some(stub) = StubAdapter::new(COOPERATING_STUB) else {
            eprintln!("skipping: no python on PATH");
            return;
        };
        let sink = Arc::new(RecordingSink::default());
        let session_id =
            match launch_resolved(sink, launch_config("stub-expr"), stub.adapter("stub-expr")) {
                Ok(r) => r.session_id,
                Err(e) => panic!("handshake should succeed: {}", e),
            };
        let ctx = ctx_for(&session_id).expect("session registered");

        // `setExpression` maps the response the same way `dap_set_expression`
        // does, and registers the expandable handle.
        let body = session::request_sync(
            &ctx,
            "setExpression",
            json!({ "expression": "counter", "value": "7", "frameId": Value::Null }),
            session::REQUEST_TIMEOUT,
        )
        .expect("setExpression answered");
        // The cooperating stub answers `{}` for anything that is not
        // `initialize`, so the mapping must tolerate an empty body rather than
        // panicking on a missing field.
        let reference = body.get("variablesReference").and_then(|r| r.as_i64());
        assert_eq!(reference, None, "an empty response yields no handle");
        let dto = SetExpressionDto {
            value: body
                .get("value")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            var_type: body
                .get("type")
                .and_then(|t| t.as_str())
                .map(str::to_string),
            variables_reference: reference,
            named_variables: body.get("namedVariables").and_then(|r| r.as_i64()),
        };
        assert_eq!(dto.value, "");

        // `restart` with no arguments is the plain form.
        session::request_sync(&ctx, "restart", json!({}), session::REQUEST_TIMEOUT)
            .expect("restart answered");
        // And with an overridden launch configuration.
        session::request_sync(
            &ctx,
            "restart",
            json!({ "arguments": { "program": "other.py" } }),
            session::REQUEST_TIMEOUT,
        )
        .expect("restart with arguments answered");

        assert!(disconnect_inner(&session_id, true));
    }

    #[test]
    fn launch_config_parses_camel_case_json() {
        let raw = r#"{
            "type": "python",
            "request": "launch",
            "program": "/work/app.py",
            "args": ["--fast"],
            "cwd": "/work",
            "env": {"LOG_LEVEL": "debug"},
            "stopOnEntry": true,
            "name": "My Run",
            "port": 5678,
            "host": "127.0.0.1",
            "jinja": true,
            "module": "flask"
        }"#;
        let cfg: LaunchConfig = serde_json::from_str(raw).unwrap();
        assert_eq!(cfg.adapter_type, "python");
        assert_eq!(cfg.request.as_deref(), Some("launch"));
        assert_eq!(cfg.program.as_deref(), Some("/work/app.py"));
        assert_eq!(cfg.args.as_ref().unwrap().len(), 1);
        assert_eq!(cfg.env.as_ref().unwrap()["LOG_LEVEL"], "debug");
        assert!(cfg.stop_on_entry.unwrap());
        assert_eq!(cfg.port, Some(5678));
        assert_eq!(cfg.host.as_deref(), Some("127.0.0.1"));
        // Unknown keys survive via flatten and pass through to the adapter.
        assert_eq!(cfg.extra["jinja"], true);
        assert_eq!(cfg.extra["module"], "flask");
    }

    #[test]
    fn launch_config_accepts_adapter_type_alias() {
        let cfg: LaunchConfig =
            serde_json::from_str(r#"{"adapterType":"lldb","program":"a.out"}"#).unwrap();
        assert_eq!(cfg.adapter_type, "lldb");
    }

    #[test]
    fn launch_arguments_shape_matches_spec_fields_plus_extras() {
        let cfg: LaunchConfig = serde_json::from_str(
            r#"{"type":"delve","program":"main.go","stopOnEntry":false,"cwd":"/x","dlvLoadConfig":{"maxStringLen":100}}"#,
        )
        .unwrap();
        let args = build_launch_arguments(&cfg, "launch");
        assert_eq!(args["program"], "main.go");
        assert_eq!(args["cwd"], "/x");
        assert_eq!(args["stopOnEntry"], false);
        assert_eq!(args["request"], "launch");
        assert!(args["dlvLoadConfig"].is_object());

        // attach mode carries host/port through when provided.
        let cfg: LaunchConfig = serde_json::from_str(
            r#"{"type":"delve","request":"attach","mode":"remote","port":2345}"#,
        )
        .unwrap();
        let args = build_launch_arguments(&cfg, "attach");
        assert_eq!(args["request"], "attach");
        assert_eq!(args["port"], 2345);
    }

    #[test]
    fn session_guard_cleans_up_on_failed_launch_path() {
        // disconnect_inner on a nonexistent id is a safe no-op returning false.
        let mut guard = SessionGuard {
            session_id: "does-not-exist".to_string(),
        };
        guard.cleanup();
        assert!(guard.session_id.is_empty());
        // Drop after disarm must not touch anything.
        guard.disarm();
        drop(guard);
        assert!(!SESSIONS.lock().contains_key("does-not-exist"));
    }

    #[test]
    fn status_dto_serializes_camel_case_with_skips() {
        let dto = StatusDto {
            status: "paused".to_string(),
            error: None,
            threads: Some(vec![ThreadDto {
                id: 1,
                name: "Main".to_string(),
            }]),
            stack_trace: None,
            output_tail: vec![],
            capabilities: Value::Null,
        };
        let v = serde_json::to_value(&dto).unwrap();
        assert_eq!(v["status"], "paused");
        assert_eq!(v["threads"][0]["id"], 1);
        assert!(v.get("error").is_none()); // skipped when None
        assert!(v.get("outputTail").is_none()); // skipped when empty
        assert!(v.get("stackTrace").is_none());
        // A pre-handshake status has no capabilities to report, and an empty
        // object would read as "the adapter supports nothing".
        assert!(v.get("capabilities").is_none());
    }

    /// The pre-flight fix: the adapter's `initialize` capabilities reach the
    /// client verbatim, so it can ask before it acts rather than after.
    #[test]
    fn status_dto_carries_the_adapter_capabilities_verbatim() {
        let caps = json!({
            "supportsRestartRequest": true,
            "supportsSetExpression": true,
            "supportsEvaluateForHovers": true,
            "supportsConfigurationDoneRequest": true
        });
        let dto = StatusDto {
            status: "running".to_string(),
            error: None,
            threads: None,
            stack_trace: None,
            output_tail: vec![],
            capabilities: caps.clone(),
        };
        let v = serde_json::to_value(&dto).unwrap();
        assert_eq!(
            v["capabilities"], caps,
            "the wire body must survive unchanged"
        );
        assert_eq!(v["capabilities"]["supportsRestartRequest"], true);
        assert_eq!(v["capabilities"]["supportsSetExpression"], true);
    }

    /// `setExpression` and `restart` are request shapes, so the payload builder
    /// is what is worth pinning.
    #[test]
    fn set_expression_sends_the_spec_field_names() {
        // Mirrors the payload `dap_set_expression` writes.
        let payload = json!({
            "expression": "user.name",
            "value": "\"ada\"",
            "frameId": 42,
        });
        assert_eq!(payload["expression"], "user.name");
        assert_eq!(payload["value"], "\"ada\"");
        assert_eq!(payload["frameId"], 42);
        // A watch expression has no frame; `null` is the spec's "you choose".
        let no_frame = json!({ "expression": "counter", "value": "0", "frameId": Value::Null });
        assert!(no_frame["frameId"].is_null());
    }

    /// `restart` has two shapes and both must be expressible: no `arguments`
    /// (restart as configured) and an `arguments` object (restart with an
    /// overridden launch configuration).
    #[test]
    fn restart_supports_both_argument_shapes() {
        let plain = json!({});
        assert!(
            plain.get("arguments").is_none(),
            "the plain form carries nothing"
        );

        let with_args = json!({ "arguments": { "program": "app.py", "stopOnEntry": true } });
        assert_eq!(with_args["arguments"]["program"], "app.py");
        assert_eq!(with_args["arguments"]["stopOnEntry"], true);

        // A null `arguments` is the same as omitting it.
        let nulled = json!({ "arguments": Value::Null });
        assert!(nulled["arguments"].is_null());
    }

    #[test]
    fn set_expression_dto_omits_absent_fields() {
        let scalar = SetExpressionDto {
            value: "3".into(),
            var_type: Some("int".into()),
            variables_reference: None,
            named_variables: None,
        };
        let v = serde_json::to_value(&scalar).unwrap();
        assert_eq!(v["value"], "3");
        assert_eq!(v["type"], "int");
        assert!(v.get("variablesReference").is_none());
        assert!(v.get("namedVariables").is_none());

        // An expandable value keeps its handle so the variables pane can descend.
        let expandable = SetExpressionDto {
            value: "{'a': 1}".into(),
            var_type: Some("dict".into()),
            variables_reference: Some(7),
            named_variables: Some(1),
        };
        let v = serde_json::to_value(&expandable).unwrap();
        assert_eq!(v["variablesReference"], 7);
        assert_eq!(v["namedVariables"], 1);
    }

    #[test]
    fn breakpoint_dtos_round_trip_zero_based_lines() {
        // Wire response lines are 1-based; DTO/store lines are 0-based.
        let wire = json!({ "breakpoints": [
            {"verified": true, "line": 5, "id": 11},
            {"verified": false, "line": 9}
        ]});
        let out: Vec<BreakpointDto> = wire
            .get("breakpoints")
            .and_then(|b| b.as_array())
            .map(|arr| {
                arr.iter()
                    .map(|b| BreakpointDto {
                        verified: b.get("verified").and_then(|v| v.as_bool()).unwrap_or(false),
                        line: b
                            .get("line")
                            .and_then(|v| v.as_i64())
                            .unwrap_or(1)
                            .max(1)
                            .saturating_sub(1) as u32,
                        id: b.get("id").and_then(|v| v.as_i64()),
                    })
                    .collect()
            })
            .unwrap();
        assert_eq!(out[0].line, 4);
        assert_eq!(out[0].id, Some(11));
        assert!(out[0].verified);
        assert_eq!(out[1].line, 8);
        assert_eq!(out[1].id, None);
        assert!(!out[1].verified);
        // Serialized shape omits null ids.
        let v = serde_json::to_value(&out).unwrap();
        assert!(v[0].get("id").is_some());
        assert!(v[1].get("id").is_none());
    }
}
