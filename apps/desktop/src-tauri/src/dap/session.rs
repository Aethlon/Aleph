//! Per-session DAP state: transport handles, pending-request routing table,
//! breakpoint store, caches, output ring, and the event pump thread.

use super::protocol::{
    classify, read_frame, write_frame, Incoming, TransportKind, TransportReader, TransportWriter,
};
use parking_lot::{Condvar, Mutex};
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::io::BufReader;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};

pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const OUTPUT_RING_CAP: usize = 1000;
const STATUS_TAIL_LINES: usize = 100;
/// stderr gets its own ring so an adapter crash message quotes the adapter's
/// own diagnostics and never the debuggee's `output` events.
const STDERR_RING_CAP: usize = 200;
const STDERR_TAIL_LINES: usize = 4;
/// `request_sync` polls the child's liveness this often. The overall deadline is
/// unchanged - only the granularity at which a dead adapter is noticed.
const REQUEST_POLL_SLICE: Duration = Duration::from_millis(75);
/// How long the child waiter sleeps between `try_wait` polls. Short enough that
/// a crash is reported well inside `REQUEST_TIMEOUT`, long enough to be free.
const CHILD_POLL_INTERVAL: Duration = Duration::from_millis(50);
/// Bounded wait for the waiter thread to publish the exit status when the event
/// pump sees stdout EOF first.
const EXIT_STATUS_GRACE: Duration = Duration::from_millis(300);
/// The stderr drain runs on its own thread, so a process that writes its error
/// and exits immediately can be reaped a few ms before the line is pushed.
const STDERR_SETTLE: Duration = Duration::from_millis(200);

pub type PendingMap = Arc<Mutex<HashMap<u32, Sender<Value>>>>;

/// Why the adapter process is gone, recorded by the child waiter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChildExit {
    /// `None` on Unix when the child was signalled (Windows always has a code).
    pub code: Option<i32>,
    /// Platform-rendered status, kept as a fallback when there is no code.
    pub os_status: String,
}

impl ChildExit {
    pub fn from_status(status: std::process::ExitStatus) -> Self {
        Self {
            code: status.code(),
            os_status: status.to_string(),
        }
    }

    fn unknown(reason: String) -> Self {
        Self {
            code: None,
            os_status: reason,
        }
    }

    /// Short form for logs and parenthesised errors: `code 1`.
    pub fn summary(&self) -> String {
        match self.code {
            Some(code) => format!("code {}", code),
            None if !self.os_status.is_empty() => self.os_status.clone(),
            None => "unknown status".to_string(),
        }
    }

    /// The user-facing reason for a failed launch. The stderr tail is the whole
    /// point: `code 1` alone tells the user nothing actionable, whereas the
    /// adapter's own last words ("No module named 'debugpy'") do.
    pub fn describe(&self, stderr_tail: &[String]) -> String {
        let lines: Vec<&str> = stderr_tail
            .iter()
            .map(|l| l.trim())
            .filter(|l| !l.is_empty())
            .collect();
        if lines.is_empty() {
            format!("debug adapter exited ({})", self.summary())
        } else {
            format!(
                "debug adapter exited ({}): {}",
                self.summary(),
                lines.join(" | ")
            )
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum SessionStatus {
    #[default]
    Initializing,
    Running,
    Paused,
    Terminated,
    Error(String),
}

impl SessionStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            SessionStatus::Initializing => "initializing",
            SessionStatus::Running => "running",
            SessionStatus::Paused => "paused",
            SessionStatus::Terminated => "terminated",
            SessionStatus::Error(_) => "error",
        }
    }
}

#[derive(Clone, Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ThreadDto {
    pub id: i64,
    pub name: String,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SourceDto {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// Frame lines/columns are normalized to 0-based for the frontend.
#[derive(Clone, Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct StackFrameDto {
    pub id: i64,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<SourceDto>,
    pub line: u32,
    pub column: u32,
    pub end_line: u32,
    pub end_column: u32,
}

/// Client-side breakpoint record (0-based line, as the frontend sees it).
#[derive(Clone, Debug, PartialEq)]
pub struct StoredBreakpoint {
    pub line: u32,
    pub verified: bool,
    pub id: Option<i64>,
}

/// Lazy variable-fetch bookkeeping: variablesReference -> (parent ref, name).
#[derive(Clone, Debug, PartialEq)]
pub struct VariableRefInfo {
    pub parent: i64,
    pub name: String,
}

#[derive(Default)]
pub struct SessionShared {
    pub status: SessionStatus,
    /// configurationDone has been sent.
    pub configured: bool,
    /// launch/attach request has been written to the adapter.
    pub launch_sent: bool,
    pub initialized_seen: bool,
    pub breakpoints: HashMap<String, Vec<StoredBreakpoint>>,
    pub threads: Vec<ThreadDto>,
    pub stack: Vec<StackFrameDto>,
    pub output: VecDeque<String>,
    /// Adapter stderr only, kept apart from `output` so a crash message can
    /// quote the adapter's own diagnostics without dragging in debuggee output.
    stderr: VecDeque<String>,
    pub capabilities: Value,
    pub variable_refs: HashMap<i64, VariableRefInfo>,
    pub current_thread_id: Option<i64>,
    /// Set by the child waiter. Drives fail-fast request errors: a dead
    /// adapter must be reported as dead, not as a request timeout.
    pub child_exit: Option<ChildExit>,
    /// A waiter thread exists for this session's child.
    pub child_watched: bool,
    /// A final status/event has already been published; keeps the pump and the
    /// child waiter from reporting the same death twice.
    finalized: bool,
    /// Deliberate teardown, so a child we killed is not reported as a crash.
    disconnecting: bool,
}

impl SessionShared {
    /// Fresh state for a transport that has just been opened.
    pub fn initializing() -> Self {
        Self {
            status: SessionStatus::Initializing,
            ..Default::default()
        }
    }

    fn set_status(&mut self, status: SessionStatus) {
        self.status = status;
    }

    fn push_output(&mut self, line: String) {
        if self.output.len() >= OUTPUT_RING_CAP {
            self.output.pop_front();
        }
        self.output.push_back(line);
    }

    /// stderr lands in both rings: `output` keeps `dap_status.outputTail`
    /// showing adapter diagnostics, `stderr` keeps them attributable.
    fn push_stderr(&mut self, line: String) {
        if self.stderr.len() >= STDERR_RING_CAP {
            self.stderr.pop_front();
        }
        self.stderr.push_back(line.clone());
        self.push_output(line);
    }

    pub fn status_tail(&self) -> Vec<String> {
        let skip = self.output.len().saturating_sub(STATUS_TAIL_LINES);
        self.output.iter().skip(skip).cloned().collect()
    }

    /// Newest stderr lines, for an adapter-exit error message.
    pub fn stderr_tail(&self) -> Vec<String> {
        let skip = self.stderr.len().saturating_sub(STDERR_TAIL_LINES);
        self.stderr.iter().skip(skip).cloned().collect()
    }

    pub fn child_exit(&self) -> Option<ChildExit> {
        self.child_exit.clone()
    }

    /// Called by the single child waiter. Wakes the event pump so a stdout EOF
    /// that beat the reap can still learn the real exit status.
    pub fn record_child_exit(&mut self, exit: ChildExit) {
        if self.child_exit.is_none() {
            self.child_exit = Some(exit);
        }
    }

    /// Exactly-once gate for the terminal status/event.
    fn claim_finalize(&mut self) -> bool {
        if self.finalized || self.disconnecting {
            return false;
        }
        self.finalized = true;
        true
    }

    fn closed_message(&self) -> String {
        let detail = match &self.status {
            SessionStatus::Initializing => "during initialization".to_string(),
            other => other.as_str().to_string(),
        };
        format!("Debug adapter closed the connection ({})", detail)
    }

    pub fn begin_disconnect(&mut self) {
        self.disconnecting = true;
    }

    /// Exactly-once gate: configurationDone goes out only after BOTH the
    /// launch request was written and the adapter signaled `initialized`.
    fn claim_configuration_done(&mut self) -> bool {
        if self.configured || !self.launch_sent || !self.initialized_seen {
            return false;
        }
        self.configured = true;
        true
    }
}

/// Shared transport + state handles (cloned into the event pump).
#[derive(Clone)]
pub struct TransportCtx {
    pub writer: Arc<Mutex<TransportWriter>>,
    pub pending: PendingMap,
    pub next_seq: Arc<AtomicU32>,
    pub shared: Arc<Mutex<SessionShared>>,
    /// Signalled by the child waiter. Deliberately lives outside `SessionShared`:
    /// parking_lot's condvar wait needs the guard and the condvar borrowed
    /// independently, which is impossible for two fields of one struct.
    pub child_exit_cv: Arc<Condvar>,
}

pub struct DapSession {
    pub id: String,
    pub adapter_type: String,
    pub program: String,
    pub kind: TransportKind,
    /// Shared with the child waiter, which owns the single `wait`. `kill_child`
    /// only signals; the waiter reaps and records the status.
    pub child: Option<Arc<Mutex<std::process::Child>>>,
    pub ctx: TransportCtx,
}

fn alloc_seq(next_seq: &AtomicU32) -> u32 {
    next_seq.fetch_add(1, Ordering::Relaxed) + 1
}

fn write_msg(ctx: &TransportCtx, msg: &Value) -> Result<(), String> {
    let mut w = ctx.writer.lock();
    write_frame(&mut *w, msg)
}

/// Bounded wait for the child waiter to publish the exit status. parking_lot's
/// `Condvar::wait_for` releases the mutex while parked, so the waiter thread can
/// make progress. Returns immediately when the status is already known or when
/// no child is being watched (TCP attach).
fn await_child_exit(ctx: &TransportCtx, budget: Duration) -> Option<ChildExit> {
    let mut sh = ctx.shared.lock();
    // An already-recorded status is authoritative and must be honoured even
    // when no waiter is running (e.g. the child was reaped by an earlier pass).
    if let Some(exit) = sh.child_exit() {
        return Some(exit);
    }
    if !sh.child_watched {
        return None;
    }
    let deadline = Instant::now() + budget;
    loop {
        if let Some(exit) = sh.child_exit() {
            return Some(exit);
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return None;
        }
        ctx.child_exit_cv.wait_for(&mut sh, remaining);
    }
}

/// The exit reason, with a short settle so an adapter that printed its cause
/// and exited in the same breath still reports that cause.
fn exit_reason(ctx: &TransportCtx, exit: &ChildExit) -> String {
    let mut tail = ctx.shared.lock().stderr_tail();
    if tail.is_empty() {
        let deadline = Instant::now() + STDERR_SETTLE;
        while Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
            tail = ctx.shared.lock().stderr_tail();
            if !tail.is_empty() {
                break;
            }
        }
    }
    exit.describe(&tail)
}

/// Single exit path for a request that will never be answered: always drop the
/// pending entry, and prefer the real reason (adapter death) over a timeout.
fn request_failed(
    ctx: &TransportCtx,
    seq: u32,
    command: &str,
    exit: Option<ChildExit>,
    disconnected: bool,
) -> String {
    ctx.pending.lock().remove(&seq);
    let (exit, disconnecting) = {
        let sh = ctx.shared.lock();
        (sh.child_exit().or(exit), sh.disconnecting)
    };
    // A child we killed on purpose is not a crash.
    if let Some(exit) = exit.filter(|_| !disconnecting) {
        return exit_reason(ctx, &exit);
    }
    if disconnected {
        return format!(
            "debug adapter closed the connection before answering '{}'",
            command
        );
    }
    format!("DAP request '{}' timed out", command)
}

/// Send a request and block for its response (used from blocking contexts).
///
/// The wait is sliced so a dead adapter surfaces within one
/// `REQUEST_POLL_SLICE` instead of after the full `REQUEST_TIMEOUT`. The
/// overall deadline is unchanged: a genuinely slow adapter still gets all of it.
pub fn request_sync(
    ctx: &TransportCtx,
    command: &str,
    arguments: Value,
    timeout: Duration,
) -> Result<Value, String> {
    let seq = alloc_seq(&ctx.next_seq);
    let (tx, rx) = channel();
    ctx.pending.lock().insert(seq, tx);

    let msg = json!({
        "seq": seq,
        "type": "request",
        "command": command,
        "arguments": arguments,
    });
    if let Err(e) = write_msg(ctx, &msg) {
        ctx.pending.lock().remove(&seq);
        return Err(format!("DAP write failed: {}", e));
    }

    let deadline = Instant::now() + timeout;
    let resp = loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            let exit = ctx.shared.lock().child_exit();
            return Err(request_failed(ctx, seq, command, exit, false));
        }
        match rx.recv_timeout(remaining.min(REQUEST_POLL_SLICE)) {
            Ok(resp) => break resp,
            Err(RecvTimeoutError::Timeout) => {
                if let Some(exit) = ctx.shared.lock().child_exit() {
                    return Err(request_failed(ctx, seq, command, Some(exit), false));
                }
            }
            Err(RecvTimeoutError::Disconnected) => {
                // The pending table was drained: the transport is gone.
                let exit = ctx.shared.lock().child_exit();
                return Err(request_failed(ctx, seq, command, exit, true));
            }
        }
    };

    // The pump already removed the pending entry when it routed this response.
    let success = resp
        .get("success")
        .and_then(|s| s.as_bool())
        .unwrap_or(false);
    if success {
        Ok(resp.get("body").cloned().unwrap_or(Value::Null))
    } else {
        Err(resp
            .get("message")
            .and_then(|m| m.as_str())
            .unwrap_or("DAP request failed")
            .to_string())
    }
}

/// Fire-and-forget request; the response routes nowhere and is dropped.
fn fire_and_forget(ctx: &TransportCtx, command: &str, arguments: Value) -> Result<(), String> {
    let msg = json!({
        "seq": alloc_seq(&ctx.next_seq),
        "type": "request",
        "command": command,
        "arguments": arguments,
    });
    write_msg(ctx, &msg)
}

impl DapSession {
    pub fn request(
        &self,
        command: &str,
        arguments: Value,
        timeout: Duration,
    ) -> Result<Value, String> {
        request_sync(&self.ctx, command, arguments, timeout)
    }

    pub fn kill_child(&mut self) {
        if let Some(child) = self.child.take() {
            // Signal only. The waiter thread performs the single `wait` and
            // records the status; a second wait here would race it.
            let mut c = child.lock();
            let _ = c.kill();
            let _ = c.try_wait();
        }
    }
}

/// Where `dap-event` payloads go. Abstracted so the launch handshake can be
/// driven end to end in a unit test without a live `tauri::AppHandle`.
pub trait DapEventSink: Send + Sync + 'static {
    fn emit(&self, session_id: &str, name: &str, body: Value);
}

/// Production sink: forwards to the Tauri event loop.
pub struct TauriEventSink(pub AppHandle);

impl DapEventSink for TauriEventSink {
    fn emit(&self, session_id: &str, name: &str, body: Value) {
        let _ = self.0.emit(
            "dap-event",
            json!({ "sessionId": session_id, "event": name, "body": body }),
        );
    }
}

/// The one place a child is ever waited on. Polls `try_wait` (not `wait`) so the
/// mutex stays free for `kill_child`, and records the status so in-flight
/// requests can fail fast instead of timing out.
pub fn spawn_child_waiter(
    session_id: String,
    child: Arc<Mutex<std::process::Child>>,
    shared: Arc<Mutex<SessionShared>>,
    child_exit_cv: Arc<Condvar>,
) {
    {
        let mut sh = shared.lock();
        sh.child_watched = true;
    }
    let _ = std::thread::Builder::new()
        .name(format!("dap-child-{}", session_id))
        .spawn(move || {
            let exit = loop {
                let polled = {
                    let mut c = child.lock();
                    match c.try_wait() {
                        Ok(Some(status)) => Some(ChildExit::from_status(status)),
                        Ok(None) => None,
                        Err(e) => Some(ChildExit::unknown(format!("wait failed: {}", e))),
                    }
                };
                match polled {
                    Some(exit) => break exit,
                    None => std::thread::sleep(CHILD_POLL_INTERVAL),
                }
            };
            tracing::info!(session_id = %session_id, exit = %exit.summary(), "dap: adapter child exited");
            {
                let mut sh = shared.lock();
                sh.record_child_exit(exit.clone());
            }
            child_exit_cv.notify_all();
        });
}

// -- Wire payload parsers (pure, unit-tested) --------------------------------

pub fn parse_threads(body: &Value) -> Vec<ThreadDto> {
    body.get("threads")
        .and_then(|t| t.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|t| {
                    Some(ThreadDto {
                        id: t.get("id").and_then(|v| v.as_i64())?,
                        name: t
                            .get("name")
                            .and_then(|v| v.as_str())
                            .unwrap_or("thread")
                            .to_string(),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn one_based(v: Option<i64>) -> u32 {
    v.unwrap_or(1).max(1).saturating_sub(1) as u32
}

pub fn parse_stack_frames(body: &Value) -> Vec<StackFrameDto> {
    body.get("stackFrames")
        .and_then(|f| f.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|f| {
                    Some(StackFrameDto {
                        id: f.get("id").and_then(|v| v.as_i64())?,
                        name: f
                            .get("name")
                            .and_then(|v| v.as_str())
                            .unwrap_or("frame")
                            .to_string(),
                        source: f.get("source").map(|s| SourceDto {
                            path: s
                                .get("path")
                                .and_then(|v| v.as_str())
                                .map(|p| p.to_string()),
                            name: s
                                .get("name")
                                .and_then(|v| v.as_str())
                                .map(|n| n.to_string()),
                        }),
                        line: one_based(f.get("line").and_then(|v| v.as_i64())),
                        column: one_based(f.get("column").and_then(|v| v.as_i64())),
                        end_line: one_based(f.get("endLine").and_then(|v| v.as_i64())),
                        end_column: one_based(f.get("endColumn").and_then(|v| v.as_i64())),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

// -- Event pump --------------------------------------------------------------

pub fn spawn_event_pump(
    sink: Arc<dyn DapEventSink>,
    session_id: String,
    reader: TransportReader,
    ctx: TransportCtx,
) {
    let _ = std::thread::Builder::new()
        .name(format!("dap-pump-{}", session_id))
        .spawn(move || {
            let mut reader = BufReader::new(reader);
            loop {
                let msg = match read_frame(&mut reader) {
                    Ok(Some(m)) => m,
                    // Clean EOF: the adapter went away.
                    Ok(None) => break,
                    // The byte stream is desynchronised - nothing after this is
                    // trustworthy, so the session has to end. Reported, never a
                    // silent "looks like EOF".
                    Err(e) => {
                        tracing::warn!(session_id = %session_id, error = %e, "dap: transport framing lost");
                        break;
                    }
                };
                match classify(&msg) {
                    Ok(Incoming::Response { request_seq, .. }) => {
                        let key = request_seq.max(0) as u32;
                        if let Some(tx) = ctx.pending.lock().remove(&key) {
                            let _ = tx.send(msg);
                        }
                    }
                    Ok(Incoming::Request { request_seq, command, .. }) => {
                        // Reverse request from the adapter - decline politely.
                        let resp = json!({
                            "seq": alloc_seq(&ctx.next_seq),
                            "type": "response",
                            "request_seq": request_seq,
                            "success": false,
                            "command": command,
                            "message": "HARU does not support this reverse request",
                        });
                        let _ = write_msg(&ctx, &resp);
                    }
                    Ok(Incoming::Event { name, body }) => {
                        handle_event(&sink, &session_id, &ctx, &name, body);
                    }
                    // A frame that is not a request/response/event is logged and
                    // skipped. The old code panicked here, which killed the pump
                    // thread and left the session's IPC poisoned.
                    Err(e) => {
                        tracing::warn!(session_id = %session_id, error = %e, "dap: skipping unusable frame");
                    }
                }
            }
            on_transport_closed(sink.as_ref(), &session_id, &ctx);
        });
}

/// Publishes the session's terminal state exactly once. Both the pump (stdout
/// EOF) and the child waiter (reap) can discover a dead adapter, so the claim
/// gate keeps the UI from seeing two different messages for one death.
fn finalize(
    sink: &dyn DapEventSink,
    session_id: &str,
    ctx: &TransportCtx,
    exit: Option<ChildExit>,
) -> bool {
    // Cheap pre-check so a deliberate teardown never raises an adapter error.
    {
        let sh = ctx.shared.lock();
        if sh.finalized || sh.disconnecting {
            return false;
        }
    }
    // EOF usually beats the reap by a poll interval; wait briefly for the real
    // status rather than publishing the generic "closed the connection" text.
    let exit = exit.or_else(|| await_child_exit(ctx, EXIT_STATUS_GRACE));
    // `exit_reason` settles the stderr ring and takes the shared lock itself, so
    // the message is built before the lock is held - parking_lot is not
    // reentrant and this would otherwise self-deadlock.
    let message = match &exit {
        Some(exit) => exit_reason(ctx, exit),
        None => ctx.shared.lock().closed_message(),
    };
    {
        let mut sh = ctx.shared.lock();
        if sh.status == SessionStatus::Terminated {
            sh.claim_finalize();
            return false;
        }
        if !sh.claim_finalize() {
            return false;
        }
        sh.set_status(SessionStatus::Error(message.clone()));
    }
    // Drop every waiter: they now get `Disconnected` instead of sitting out a
    // full REQUEST_TIMEOUT on a transport that can never answer.
    ctx.pending.lock().clear();
    sink.emit(
        session_id,
        "terminated",
        json!({ "reason": "adapterClosed", "message": message }),
    );
    true
}

fn on_transport_closed(sink: &dyn DapEventSink, session_id: &str, ctx: &TransportCtx) {
    finalize(sink, session_id, ctx, None);
}

fn send_configuration_done(ctx: &TransportCtx) {
    let claimed = {
        let mut sh = ctx.shared.lock();
        let claim = sh.claim_configuration_done();
        if claim {
            sh.set_status(SessionStatus::Running);
        }
        claim
    };
    if claimed && fire_and_forget(ctx, "configurationDone", json!({})).is_err() {
        tracing::warn!("dap: failed to write configurationDone");
    }
}

/// Public wrapper used by the launch path after writing launch/attach.
pub fn complete_configuration(ctx: &TransportCtx) {
    send_configuration_done(ctx);
}

/// DAP `initialize` arguments with generous client capability claims.
pub fn initialize_arguments(adapter_id: &str) -> Value {
    json!({
        "adapterID": adapter_id,
        "clientID": "haru",
        "clientName": "HARU",
        "locale": "en-us",
        "linesStartAt1": true,
        "columnsStartAt1": true,
        "pathFormat": "path",
        "supportsVariableType": true,
        "supportsVariablePaging": true,
        "supportsRunInTerminalRequest": false,
        "supportsMemoryReferences": true,
        "supportsProgressReporting": false,
        "supportsInvalidatedEvent": false,
        "supportsStartDebuggingRequest": false,
    })
}

fn handle_event(
    sink: &Arc<dyn DapEventSink>,
    session_id: &str,
    ctx: &TransportCtx,
    name: &str,
    body: Value,
) {
    match name {
        "initialized" => {
            {
                let mut sh = ctx.shared.lock();
                sh.initialized_seen = true;
            }
            // Replay every client-stored breakpoint set before launch.
            let stored: Vec<(String, Vec<StoredBreakpoint>)> = {
                let sh = ctx.shared.lock();
                sh.breakpoints
                    .iter()
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect()
            };
            for (path, list) in stored {
                let args = json!({
                    "source": { "path": path },
                    "breakpoints": list
                        .iter()
                        .map(|b| json!({ "line": b.line + 1 }))
                        .collect::<Vec<_>>(),
                });
                let _ = fire_and_forget(ctx, "setBreakpoints", args);
            }
            send_configuration_done(ctx);
            sink.emit(session_id, name, body);
        }
        "stopped" => {
            {
                let mut sh = ctx.shared.lock();
                sh.set_status(SessionStatus::Paused);
                if let Some(tid) = body.get("threadId").and_then(|v| v.as_i64()) {
                    sh.current_thread_id = Some(tid);
                }
                sh.variable_refs.clear();
            }
            // Proactively fetch threads + stackTrace off-thread so the pump
            // keeps reading while these requests resolve.
            let sink2 = sink.clone();
            let sid2 = session_id.to_string();
            let ctx2 = ctx.clone();
            let body2 = body.clone();
            std::thread::spawn(move || {
                let threads_v = request_sync(&ctx2, "threads", json!({}), REQUEST_TIMEOUT)
                    .map(|b| parse_threads(&b))
                    .unwrap_or_default();
                let thread_id = body2
                    .get("threadId")
                    .and_then(|v| v.as_i64())
                    .or_else(|| threads_v.first().map(|t| t.id))
                    .unwrap_or(1);
                let frames = request_sync(
                    &ctx2,
                    "stackTrace",
                    json!({ "threadId": thread_id, "levels": 30 }),
                    REQUEST_TIMEOUT,
                )
                .map(|b| parse_stack_frames(&b))
                .unwrap_or_default();
                {
                    let mut sh = ctx2.shared.lock();
                    sh.threads = threads_v.clone();
                    sh.stack = frames.clone();
                }
                sink2.emit(
                    &sid2,
                    "stopped",
                    json!({
                        "haruSnapshot": { "threads": threads_v, "stackTrace": frames },
                        "body": body2,
                    }),
                );
            });
        }
        "continued" => {
            {
                let mut sh = ctx.shared.lock();
                sh.set_status(SessionStatus::Running);
                sh.variable_refs.clear();
                if let Some(tid) = body.get("threadId").and_then(|v| v.as_i64()) {
                    sh.current_thread_id = Some(tid);
                }
            }
            sink.emit(session_id, name, body);
        }
        "output" => {
            let line = body
                .get("output")
                .and_then(|o| o.as_str())
                .unwrap_or("")
                .to_string();
            {
                let mut sh = ctx.shared.lock();
                sh.push_output(line.clone());
            }
            sink.emit(session_id, name, body);
        }
        "terminated" => {
            {
                let mut sh = ctx.shared.lock();
                sh.set_status(SessionStatus::Terminated);
            }
            // Per spec the client acknowledges with a disconnect request.
            let _ = fire_and_forget(ctx, "disconnect", json!({}));
            sink.emit(session_id, name, body);
        }
        "exited" => {
            {
                let mut sh = ctx.shared.lock();
                sh.set_status(SessionStatus::Terminated);
            }
            sink.emit(session_id, name, body);
        }
        "breakpoint" | "thread" | "process" | "module" | "capabilities" => {
            if name == "capabilities" {
                if let Some(caps) = body.get("capabilities") {
                    ctx.shared.lock().capabilities = caps.clone();
                }
            }
            sink.emit(session_id, name, body);
        }
        _ => {
            sink.emit(session_id, name, body);
        }
    }
}

/// Drain adapter stderr into the ring buffer + `dap-event` stream.
pub fn spawn_stderr_drain(
    sink: Arc<dyn DapEventSink>,
    session_id: String,
    stderr: std::process::ChildStderr,
    shared: Arc<Mutex<SessionShared>>,
) {
    let _ = std::thread::Builder::new()
        .name(format!("dap-stderr-{}", session_id))
        .spawn(move || {
            use std::io::BufRead;
            let reader = BufReader::new(stderr);
            for line in reader.lines() {
                match line {
                    Ok(l) if !l.is_empty() => {
                        let mut sh = shared.lock();
                        sh.push_stderr(l.clone());
                        drop(sh);
                        sink.emit(
                            &session_id,
                            "output",
                            json!({ "category": "stderr", "output": l }),
                        );
                    }
                    Ok(_) => {}
                    Err(_) => break,
                }
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn test_pending() -> PendingMap {
        Arc::new(Mutex::new(HashMap::new()))
    }

    /// Captures `dap-event` emissions instead of touching a Tauri event loop.
    #[derive(Default)]
    struct RecordingSink {
        events: Mutex<Vec<(String, Value)>>,
    }

    impl RecordingSink {
        fn events(&self) -> Vec<(String, Value)> {
            self.events.lock().clone()
        }
    }

    impl DapEventSink for RecordingSink {
        fn emit(&self, _session_id: &str, name: &str, body: Value) {
            self.events.lock().push((name.to_string(), body));
        }
    }

    #[test]
    fn pending_request_routing_insert_remove() {
        let pending = test_pending();
        let next_seq = Arc::new(AtomicU32::new(0));
        let seq = alloc_seq(&next_seq);
        assert_eq!(seq, 1); // monotonic

        let (tx, rx) = channel::<Value>();
        pending.lock().insert(seq, tx);

        // Simulate the pump routing an inbound response frame.
        let frame =
            json!({"seq":2,"type":"response","request_seq":seq,"success":true,"body":{"ok":1}});
        match classify(&frame) {
            Ok(Incoming::Response { request_seq, .. }) => {
                let key = request_seq.max(0) as u32;
                let sender = pending.lock().remove(&key).expect("route found");
                let _ = sender.send(frame.clone());
            }
            other => panic!("expected a classifiable response, got {:?}", other.err()),
        }

        let got = rx.recv_timeout(Duration::from_secs(1)).unwrap();
        assert_eq!(got["body"]["ok"], 1);
        assert!(pending.lock().is_empty());

        // Unknown seq routes nowhere (dropped silently, no panic).
        assert!(pending.lock().remove(&999).is_none());
    }

    /// A frame the router cannot use must leave the pending table untouched and
    /// must NOT unwind - the pump used to panic here and kill the DAP thread.
    #[test]
    fn unusable_frame_leaves_pending_table_intact() {
        let pending = test_pending();
        let (tx, rx) = channel::<Value>();
        pending.lock().insert(1, tx);

        let bad = json!({"type": "mystery", "seq": 2});
        let err = classify(&bad).expect_err("unusable frame must be an error");
        assert!(err.to_string().contains("mystery"));

        // The pump's `Err` arm only logs - nothing is routed, nothing is removed.
        assert!(pending.lock().contains_key(&1));
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn seq_counter_is_monotonic() {
        let next = Arc::new(AtomicU32::new(0));
        assert_eq!(alloc_seq(&next), 1);
        assert_eq!(alloc_seq(&next), 2);
        assert_eq!(alloc_seq(&next), 3);
    }

    #[test]
    fn configuration_done_claimed_exactly_once_after_both_gates() {
        let mut sh = SessionShared::default();

        // Neither gate open yet.
        assert!(!sh.claim_configuration_done());
        sh.initialized_seen = true;
        // launch not yet sent.
        assert!(!sh.claim_configuration_done());
        sh.launch_sent = true;
        assert!(sh.claim_configuration_done());
        // Exactly-once.
        assert!(!sh.claim_configuration_done());
    }

    #[test]
    fn breakpoint_map_replaces_per_path_and_clears() {
        let mut bps: HashMap<String, Vec<StoredBreakpoint>> = HashMap::new();

        bps.insert(
            "a.py".into(),
            vec![
                StoredBreakpoint {
                    line: 4,
                    verified: false,
                    id: None,
                },
                StoredBreakpoint {
                    line: 9,
                    verified: false,
                    id: None,
                },
            ],
        );
        bps.insert(
            "b.rs".into(),
            vec![StoredBreakpoint {
                line: 0,
                verified: false,
                id: None,
            }],
        );

        // Re-setting a path replaces (not merges) its lines.
        bps.insert(
            "a.py".into(),
            vec![StoredBreakpoint {
                line: 12,
                verified: false,
                id: None,
            }],
        );
        assert_eq!(bps["a.py"].len(), 1);
        assert_eq!(bps["a.py"][0].line, 12);
        assert_eq!(bps["b.rs"].len(), 1);

        // Clearing a path removes the entry entirely so the initialized
        // replay doesn't resurrect cleared breakpoints.
        bps.remove("a.py");
        assert!(!bps.contains_key("a.py"));
        assert!(bps.contains_key("b.rs"));
    }

    #[test]
    fn output_ring_caps_at_limit() {
        let mut sh = SessionShared::default();
        for i in 0..(OUTPUT_RING_CAP + 50) {
            sh.push_output(format!("line-{}", i));
        }
        assert_eq!(sh.output.len(), OUTPUT_RING_CAP);
        // Ring keeps the newest OUTPUT_RING_CAP lines...
        assert_eq!(sh.output.front().unwrap(), &format!("line-{}", 50));
        assert_eq!(
            sh.output.back().unwrap(),
            &format!("line-{}", OUTPUT_RING_CAP + 49)
        );
        // ...and status_tail exposes only the newest STATUS_TAIL_LINES of those.
        let tail = sh.status_tail();
        assert_eq!(tail.len(), STATUS_TAIL_LINES);
        assert_eq!(
            tail.first().unwrap(),
            &format!("line-{}", OUTPUT_RING_CAP - STATUS_TAIL_LINES + 50)
        );
        assert_eq!(
            tail.last().unwrap(),
            &format!("line-{}", OUTPUT_RING_CAP + 49)
        );
    }

    #[test]
    fn parse_threads_maps_wire_shape() {
        let body = json!({ "threads": [
            {"id": 7, "name": "MainThread"},
            {"id": 8}
        ]});
        let threads = parse_threads(&body);
        assert_eq!(threads.len(), 2);
        assert_eq!(
            threads[0],
            ThreadDto {
                id: 7,
                name: "MainThread".into()
            }
        );
        assert_eq!(threads[1].name, "thread"); // fallback name
    }

    #[test]
    fn parse_stack_frames_converts_one_based_to_zero_based() {
        let body = json!({ "stackFrames": [
            {
                "id": 3, "name": "main",
                "source": {"path": "/x/main.py", "name": "main.py"},
                "line": 10, "column": 5, "endLine": 11, "endColumn": 20
            },
            {"id": 4, "name": "<anon>", "line": 1, "column": 1}
        ]});
        let frames = parse_stack_frames(&body);
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0].line, 9); // 1-based wire -> 0-based UI
        assert_eq!(frames[0].column, 4);
        assert_eq!(frames[0].end_line, 10);
        assert_eq!(frames[0].end_column, 19);
        assert_eq!(
            frames[0].source.as_ref().unwrap().path.as_deref(),
            Some("/x/main.py")
        );
        assert_eq!(frames[1].line, 0);
        assert_eq!(frames[1].column, 0);
        assert!(frames[1].source.is_none());
    }

    #[test]
    fn variable_ref_bookkeeping_roundtrip() {
        let mut refs: HashMap<i64, VariableRefInfo> = HashMap::new();
        // scopes insert top-level refs with parent -1
        refs.insert(
            1000,
            VariableRefInfo {
                parent: -1,
                name: "Locals".into(),
            },
        );
        // dap_variables inserts children pointing at their container
        refs.insert(
            1001,
            VariableRefInfo {
                parent: 1000,
                name: "counter".into(),
            },
        );

        let child = refs.get(&1001).unwrap();
        assert_eq!(child.parent, 1000);
        assert_eq!(refs.get(&child.parent).unwrap().name, "Locals");
        assert_eq!(refs.len(), 2);
        refs.clear(); // resumed sessions invalidate refs
        assert!(refs.is_empty());
    }

    #[test]
    fn child_exit_message_quotes_the_stderr_tail() {
        let exit = ChildExit {
            code: Some(1),
            os_status: "exit code: 1".into(),
        };
        assert_eq!(exit.describe(&[]), "debug adapter exited (code 1)");
        assert_eq!(
            exit.describe(&["ModuleNotFoundError: No module named 'debugpy'".into()]),
            "debug adapter exited (code 1): ModuleNotFoundError: No module named 'debugpy'"
        );
        // Multiple stderr lines join readably, blanks are dropped.
        let tail = vec![
            "  ".into(),
            "traceback line".into(),
            "ValueError: nope".into(),
        ];
        assert_eq!(
            exit.describe(&tail),
            "debug adapter exited (code 1): traceback line | ValueError: nope"
        );
        // A signal death (no exit code) falls back to the platform status.
        let signalled = ChildExit {
            code: None,
            os_status: "signal: 9".into(),
        };
        assert_eq!(signalled.summary(), "signal: 9");
        assert_eq!(signalled.describe(&[]), "debug adapter exited (signal: 9)");
    }

    #[test]
    fn stderr_ring_is_separate_from_the_output_ring() {
        let mut sh = SessionShared::default();
        sh.push_output("debuggee stdout line".into());
        sh.push_stderr("adapter diagnostic".into());

        // The stderr tail only ever contains adapter stderr, so a crash
        // message cannot quote the debuggee's own output.
        assert_eq!(sh.stderr_tail(), vec!["adapter diagnostic".to_string()]);
        // ...while the status tail keeps showing everything, as before.
        assert_eq!(sh.status_tail().len(), 2);

        for i in 0..(STDERR_RING_CAP + 10) {
            sh.push_stderr(format!("err-{}", i));
        }
        assert_eq!(sh.stderr.len(), STDERR_RING_CAP);
        let tail = sh.stderr_tail();
        assert_eq!(tail.len(), STDERR_TAIL_LINES);
        assert_eq!(
            tail.last().unwrap(),
            &format!("err-{}", STDERR_RING_CAP + 9)
        );
    }

    #[test]
    fn disconnecting_suppresses_the_crash_message() {
        let ctx = TransportCtx {
            writer: Arc::new(Mutex::new(TransportWriter(Box::new(std::io::sink())))),
            pending: test_pending(),
            next_seq: Arc::new(AtomicU32::new(0)),
            shared: Arc::new(Mutex::new(SessionShared::default())),
            child_exit_cv: Arc::new(Condvar::new()),
        };
        let seq = alloc_seq(&ctx.next_seq);
        let (tx, _rx) = channel::<Value>();
        ctx.pending.lock().insert(seq, tx);
        ctx.shared.lock().record_child_exit(ChildExit {
            code: Some(1),
            os_status: String::new(),
        });

        // While connected, a dead adapter is the reason.
        let msg = request_failed(&ctx, seq, "initialize", None, false);
        assert!(
            msg.starts_with("debug adapter exited (code 1)"),
            "got: {}",
            msg
        );
        // The pending entry is dropped on every failure path.
        assert!(ctx.pending.lock().is_empty());

        // A child we killed on purpose is not reported as a crash.
        let seq2 = alloc_seq(&ctx.next_seq);
        let (tx2, _rx2) = channel::<Value>();
        ctx.pending.lock().insert(seq2, tx2);
        ctx.shared.lock().begin_disconnect();
        let msg = request_failed(&ctx, seq2, "initialize", None, true);
        assert_eq!(
            msg,
            "debug adapter closed the connection before answering 'initialize'"
        );
        assert!(ctx.pending.lock().is_empty());
    }

    #[test]
    fn finalize_publishes_the_exit_reason_exactly_once() {
        let ctx = TransportCtx {
            writer: Arc::new(Mutex::new(TransportWriter(Box::new(std::io::sink())))),
            pending: test_pending(),
            next_seq: Arc::new(AtomicU32::new(0)),
            shared: Arc::new(Mutex::new(SessionShared::initializing())),
            child_exit_cv: Arc::new(Condvar::new()),
        };
        {
            let mut sh = ctx.shared.lock();
            sh.push_stderr("ModuleNotFoundError: No module named 'debugpy'".into());
            sh.record_child_exit(ChildExit {
                code: Some(1),
                os_status: "exit code: 1".into(),
            });
        }
        // A waiter is parked on the response channel; finalizing must release it.
        let seq = alloc_seq(&ctx.next_seq);
        let (tx, rx) = channel::<Value>();
        ctx.pending.lock().insert(seq, tx);

        let sink = RecordingSink::default();
        assert!(finalize(&sink, "s-1", &ctx, None));
        // The waiter is not stuck for REQUEST_TIMEOUT.
        assert!(matches!(
            rx.recv_timeout(Duration::from_millis(500)),
            Err(RecvTimeoutError::Disconnected)
        ));

        let events = sink.events();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].0, "terminated");
        assert_eq!(
            events[0].1["message"],
            "debug adapter exited (code 1): ModuleNotFoundError: No module named 'debugpy'"
        );
        assert_eq!(
            ctx.shared.lock().status,
            SessionStatus::Error(events[0].1["message"].as_str().unwrap().into())
        );

        // A second caller (the child waiter) must not republish.
        assert!(!finalize(&sink, "s-1", &ctx, None));
        assert_eq!(sink.events().len(), 1);
    }

    #[test]
    fn finalize_falls_back_to_the_generic_close_message() {
        let ctx = TransportCtx {
            writer: Arc::new(Mutex::new(TransportWriter(Box::new(std::io::sink())))),
            pending: test_pending(),
            next_seq: Arc::new(AtomicU32::new(0)),
            shared: Arc::new(Mutex::new(SessionShared::initializing())),
            child_exit_cv: Arc::new(Condvar::new()),
        };
        let sink = RecordingSink::default();
        // No child is watched (TCP attach): the wait is skipped, not burned.
        assert!(finalize(&sink, "s-2", &ctx, None));
        assert_eq!(
            sink.events()[0].1["message"],
            "Debug adapter closed the connection (during initialization)"
        );
    }
}
