//! Sub-agent runner — full sub-agent loop in Rust: context bundle → LLM turns
//! â†’ tool execution â†’ no-progress guards â†’ memory commit. Runs headless in a
//! background tokio task and streams progress over Tauri events.

use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tauri::{AppHandle, Emitter};

use super::context::{
    build_sub_agent_context, build_sub_agent_context_budgeted, build_sub_agent_system_prompt,
    SubAgentContextBundle,
};
use super::control::{WorkerControl, WorkerControlGuard};
use super::llm::{haru_turn_call, TurnCallArgs};
use super::micro::{self, MicroProfile};
use super::sub_agent::{
    commit_to_memory, list_tasks, load_task, persist_task, SubAgentFinding, SubAgentResult,
    SubAgentStatus, SubAgentTask, CANCEL_ERROR,
};
use super::tools::{execute_sub_agent_tool_as, ToolOutput};
use crate::agent::harness::{record_chat_turn, update_chat_turn_tools};
use crate::agent::kernel::dispatch::TurnAction;
use crate::agent::kernel::engine::Kernel as KernelEngine;
use crate::agent::kernel::profile::{KernelBudget, KernelProfile, PermissionSubset, WriteScope};
use crate::agent::kernel::signals::{
    FailureObservation, FailureSite, Observation, ProviderErrorObservation,
    ProviderTurnObservation, TurnStart,
};
use crate::agent::kernel::state::{RetryPolicy, TerminalOutcome};
use crate::agent::kernel::tools::{
    declared_paths, is_write_tool, SettleReason, ToolBatchAction, ToolCallSpec, ToolMode,
};
use crate::event_bus;
use crate::events;
use crate::swarm::llm::ToolCallPayload;
use haru_runtime::retry::RetrySchedule;

/// How many levels of delegation a task tree may have.
///
/// Depth 0 is a task spawned directly by the parent session. A sub-agent that
/// spawns another passes `depth + 1`; four levels deep is refused *before* the
/// row is created, so a delegation loop cannot grow a task tree (or a token
/// bill) without bound. Enforced in [`run_sub_agent`] and in
/// [`check_depth`], which the callers/test can use directly.
pub const MAX_SUB_AGENT_DEPTH: u32 = 3;

/// Machine-readable prefix for the depth-limit error. Callers match on this
/// instead of prose, and it survives being returned through a Tauri command.
pub const DEPTH_LIMIT_ERROR: &str = "sub_agent_depth_exceeded";

/// Refuse a spawn whose delegation depth is beyond [`MAX_SUB_AGENT_DEPTH`].
pub fn check_depth(depth: u32) -> Result<(), String> {
    if depth > MAX_SUB_AGENT_DEPTH {
        return Err(format!(
            "{}: depth {} exceeds the maximum of {}",
            DEPTH_LIMIT_ERROR, depth, MAX_SUB_AGENT_DEPTH
        ));
    }
    Ok(())
}

/// True when a run has outlived its wall-clock budget. Time spent paused is
/// excluded, mirroring the loop's own accounting.
pub fn deadline_exceeded(elapsed_ms: u64, paused_ms: u64, timeout_ms: u64) -> bool {
    elapsed_ms.saturating_sub(paused_ms) > timeout_ms
}

/// Milliseconds left before the timeout, floored at 1 so `tokio::time::timeout`
/// is always given a valid budget.
fn remaining_budget_ms(start: std::time::Instant, paused_ms: u64, timeout_ms: u64) -> u64 {
    let elapsed_ms = start.elapsed().as_millis() as u64;
    if deadline_exceeded(elapsed_ms, paused_ms, timeout_ms) {
        return 1;
    }
    timeout_ms
        .saturating_sub(elapsed_ms.saturating_sub(paused_ms))
        .max(1)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubAgentRunOptions {
    /// Which configured provider to run against. Omitted means "whatever the
    /// user has set up", resolved by `provider_store::resolve_turn`.
    pub provider: Option<String>,
    pub endpoint_url: Option<String>,
    pub api_key: Option<String>,
    pub model: Option<String>,
    pub max_turns: Option<u64>,
    pub timeout_ms: Option<u64>,
    pub temperature: Option<f64>,
    /// Delegation depth of the task being spawned. 0 for a direct child of the
    /// parent session; a spawning sub-agent passes its own depth + 1. Refused
    /// above [`MAX_SUB_AGENT_DEPTH`].
    #[serde(default)]
    pub depth: u32,
    /// Isolated checkout tools should write to. Persistence and memory stay on
    /// the project dir, mirroring the harness split.
    #[serde(default)]
    pub worktree: Option<String>,
    /// Aborts the run at the next turn boundary when set.
    ///
    /// Cancellation used to stop only the DAG scheduler: tasks already running
    /// went on to completion, untracked, still spending tokens and still writing
    /// files. A DAG-wide flag gives every spawned run the same signal, so
    /// cancelling actually stops the work.
    #[serde(skip)]
    pub cancel: Option<tokio::sync::watch::Receiver<bool>>,
}

impl SubAgentRunOptions {
    /// True once a `cancel` sender has been tripped.
    pub fn is_cancelled(cancel: &Option<tokio::sync::watch::Receiver<bool>>) -> bool {
        cancel.as_ref().is_some_and(|rx| *rx.borrow())
    }
}

impl Default for SubAgentRunOptions {
    fn default() -> Self {
        Self {
            provider: None,
            endpoint_url: None,
            api_key: None,
            model: None,
            max_turns: Some(20),
            timeout_ms: Some(180_000),
            temperature: None,
            depth: 0,
            worktree: None,
            cancel: None,
        }
    }
}

// -- Cooperative pause/resume/cancel/steer ------------------------------------
//
// A running worker checks its control at turn and tool safe boundaries. Gates
// and the Supervisor Pause action set `paused`; Resume clears it. Cancellation
// is separate: it unpauses, wakes waiters and makes the next checkpoint return
// a cancelled result, so a denied gate does not leave a zombie worker.
// Steering is queued and drained only before the next model request.

pub use super::control::{
    cancel_sub_agent, is_sub_agent_cancelled, is_sub_agent_paused, pause_sub_agent,
    resume_sub_agent, steer_sub_agent, SteerError, SteerReceipt,
};
#[cfg(test)]
pub(crate) use super::control::{install_test_control, remove_test_control};

/// Last-resort settlement for a worker task.
///
/// The normal paths settle the row themselves. This guard covers the paths that
/// cannot: a panic inside the runner, an aborted task, or a runtime shutdown
/// while the worker is still `Running`. On drop an unsettled row is written as a
/// terminal `Failed` with a clear cancel detail, `completed_at_ms`, and the same
/// failure events the normal path emits — so a dead worker cannot leave a
/// `Running` row behind.
struct RunSettlement {
    app: AppHandle,
    dir: String,
    sub_id: String,
    created_at_ms: u64,
    settled: std::sync::atomic::AtomicBool,
}

impl RunSettlement {
    fn new(app: &AppHandle, dir: &str, sub_id: &str, created_at_ms: u64) -> Self {
        Self {
            app: app.clone(),
            dir: dir.to_string(),
            sub_id: sub_id.to_string(),
            created_at_ms,
            settled: std::sync::atomic::AtomicBool::new(false),
        }
    }

    /// The caller has already written a terminal row.
    fn mark(&self) {
        self.settled
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

impl Drop for RunSettlement {
    fn drop(&mut self) {
        use std::sync::atomic::Ordering;
        if self.settled.load(Ordering::SeqCst) {
            return;
        }
        let mut task = match load_task(&self.app, &self.dir, &self.sub_id) {
            Ok(Some(t)) if t.is_unsettled() => t,
            _ => return,
        };
        let error = format!(
            "{}: worker ended without a terminal result (panic, abort or shutdown)",
            CANCEL_ERROR
        );
        let time_ms = now_ms().saturating_sub(self.created_at_ms);
        let partial = task.result.clone();
        task.settle(SubAgentResult {
            success: false,
            output: String::new(),
            summary: "Run ended before completion; partial state is preserved".to_string(),
            findings: partial
                .as_ref()
                .map(|r| r.findings.clone())
                .unwrap_or_default(),
            modified_files: partial
                .as_ref()
                .map(|r| r.modified_files.clone())
                .unwrap_or_default(),
            turns_used: task.turns_used,
            time_ms,
            tokens_used: partial.as_ref().map(|r| r.tokens_used).unwrap_or(0),
            error: Some(error.clone()),
        });
        let _ = persist_task(&self.app, &self.dir, &task);
        emit_progress(&self.app, &task, "failed", None, None, Some(&error));
        emit_lifecycle(
            &self.app,
            "failed",
            serde_json::json!({
                "sub_agent_id": task.sub_agent_id,
                "parent_session_id": task.parent_session_id,
                "kind": task.kind,
                "goal": task.goal_description,
                "status": task.status.as_str(),
                "success": false,
                "summary": task.result.as_ref().map(|r| r.summary.clone()),
                "error": error,
                "timestamp": chrono::Utc::now().timestamp_millis(),
            }),
        );
    }
}

/// Block at a cooperative checkpoint while paused. Returns true when the worker
/// has been cancelled and should stop. Cancellation wakes a paused worker
/// promptly instead of waiting out the pause poll interval.
async fn wait_if_paused(
    control: &WorkerControl,
    app: &AppHandle,
    task: &SubAgentTask,
) -> (bool, u64) {
    if control.is_cancelled() {
        return (true, 0);
    }
    if !control.is_paused() {
        return (false, 0);
    }
    let started = std::time::Instant::now();
    emit_progress(app, task, "paused", None, None, None);
    let mut cancel_rx = control.cancel_receiver();
    while control.is_paused() && !control.is_cancelled() {
        tokio::select! {
            _ = tokio::time::sleep(std::time::Duration::from_millis(200)) => {}
            _ = wait_worker_cancel_rx(&mut cancel_rx) => {}
        }
    }
    if !control.is_cancelled() {
        emit_progress(app, task, "running", None, None, None);
    }
    (control.is_cancelled(), started.elapsed().as_millis() as u64)
}

/// Wait until the worker-control cancellation watch becomes true.
async fn wait_worker_cancel_rx(rx: &mut tokio::sync::watch::Receiver<bool>) {
    if *rx.borrow() {
        return;
    }
    while rx.changed().await.is_ok() {
        if *rx.borrow() {
            return;
        }
    }
    // The sender was dropped without tripping: not a cancellation.
    std::future::pending::<()>().await
}

async fn wait_worker_cancel(control: &WorkerControl) {
    let mut rx = control.cancel_receiver();
    wait_worker_cancel_rx(&mut rx).await;
}

/// Resolve only once the DAG cancel channel is tripped. With no cancel channel
/// it never resolves, so `select!` behaves exactly like awaiting the other
/// branch.
async fn wait_cancel(cancel: &Option<tokio::sync::watch::Receiver<bool>>) {
    let Some(mut rx) = cancel.clone() else {
        std::future::pending::<()>().await;
        return;
    };
    while rx.changed().await.is_ok() {
        if *rx.borrow() {
            return;
        }
    }
    // The sender was dropped without tripping: not a cancellation.
    std::future::pending::<()>().await
}

/// True when either the live worker control or the DAG signal cancelled the run.
fn run_is_cancelled(
    control: &WorkerControl,
    cancel: &Option<tokio::sync::watch::Receiver<bool>>,
) -> bool {
    control.is_cancelled() || SubAgentRunOptions::is_cancelled(cancel)
}

/// Resolve once either cancellation source trips.
async fn wait_any_cancel(
    control: &WorkerControl,
    cancel: &Option<tokio::sync::watch::Receiver<bool>>,
) {
    if run_is_cancelled(control, cancel) {
        return;
    }
    tokio::select! {
        _ = wait_worker_cancel(control) => {}
        _ = wait_cancel(cancel) => {}
    }
}

/// Sleep unless the run is cancelled first. Returns true when cancelled, so a
/// retry backoff cannot outlive a Stop.
async fn sleep_cancellable(
    delay: std::time::Duration,
    control: &WorkerControl,
    cancel: &Option<tokio::sync::watch::Receiver<bool>>,
) -> bool {
    if run_is_cancelled(control, cancel) {
        return true;
    }
    tokio::select! {
        _ = tokio::time::sleep(delay) => false,
        _ = wait_any_cancel(control, cancel) => true,
    }
}

// -- Child tool batch ---------------------------------------------------------
//
// The child schedules tools through the same kernel `ToolBatch` state machine
// as the main loop: pure reads overlap, writes and opaque calls are barriers,
// conflicting writes serialize, a pause suspends the batch on the current call
// and a cancellation settles every remaining call exactly once. Execution
// stays in `swarm::tools`; nothing here runs a tool itself.

/// How one handed-out call ended.
enum ChildCallOutcome {
    Ran(ToolOutput),
    TimedOut,
}

/// Why a batch stopped early.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChildBatchStop {
    Cancelled,
    TimedOut,
}

/// One turn's tool batch after the kernel scheduled it.
struct ChildBatchReport {
    /// The model-visible result for every call index, in call order.
    results: Vec<Option<String>>,
    /// Files the calls actually modified, unique and in first-seen order.
    modified_files: Vec<String>,
    /// Calls that actually ran.
    ran: usize,
    /// Time the batch spent paused between calls.
    paused_ms: u64,
    stop: Option<ChildBatchStop>,
}

impl ChildBatchReport {
    fn new(calls: usize) -> Self {
        Self {
            results: vec![None; calls],
            modified_files: Vec::new(),
            ran: 0,
            paused_ms: 0,
            stop: None,
        }
    }

    fn record_ran(&mut self, index: usize, output: &ToolOutput) {
        self.ran += 1;
        self.results[index] = Some(format!("Tool {} result:\n{}", output.name, output.output));
        let paths = output
            .modified_files
            .iter()
            .chain(output.modified_file.iter());
        for path in paths {
            if !self.modified_files.contains(path) {
                self.modified_files.push(path.clone());
            }
        }
    }

    fn record_not_run(&mut self, index: usize, name: &str, detail: &str) {
        if self.results.get(index).is_some_and(Option::is_none) {
            self.results[index] = Some(format!("Tool {name} result:\nTool error: {detail}."));
        }
    }
}

/// The reason the child profile refused a call, for the model-visible result.
fn child_denial_reason(kernel: &KernelEngine, call: &ToolCallPayload) -> String {
    if !kernel.permits_tool(&call.name) {
        return format!(
            "`{}` is outside this sub-agent's permission subset",
            call.name
        );
    }
    if is_write_tool(&call.name) {
        if let Some(path) = declared_paths(&call.arguments)
            .into_iter()
            .find(|path| !kernel.permits_write(path))
        {
            return format!("`{path}` is outside this sub-agent's write scope");
        }
    }
    "denied by the child kernel profile".to_string()
}

/// Drive one tool batch through the kernel state machine.
///
/// `execute` performs one call and `checkpoint` is awaited before a handed-out
/// call starts, reporting `(cancelled, paused_ms)`. Reads handed out in a row
/// are executed concurrently; a barrier flushes them first. The kernel owns
/// ordering, overlap, conflicts, the pause suspension and cancellation
/// settlement; this only performs what it hands out.
async fn drive_child_tool_batch<F, Fut, C, CFut>(
    kernel: &mut KernelEngine,
    calls: &[ToolCallPayload],
    mut execute: F,
    mut checkpoint: C,
) -> ChildBatchReport
where
    F: FnMut(usize, u64) -> Fut,
    Fut: std::future::Future<Output = ChildCallOutcome>,
    C: FnMut() -> CFut,
    CFut: std::future::Future<Output = (bool, u64)>,
{
    let specs = calls
        .iter()
        .enumerate()
        .map(|(index, call)| ToolCallSpec::classify(index, &call.name, &call.arguments))
        .collect();
    let mut report = ChildBatchReport::new(calls.len());
    let mut action = kernel.begin_tool_batch(specs);
    let mut reads: Vec<usize> = Vec::new();

    // Settle every call the kernel still holds as not-run.
    macro_rules! settle_remaining {
        () => {{
            for index in kernel.cancel_tool_batch() {
                if let Some(call) = calls.get(index) {
                    report.record_not_run(
                        index,
                        &call.name,
                        "cancelled before execution (session abort)",
                    );
                }
            }
            reads.clear();
        }};
    }

    macro_rules! flush_reads {
        () => {{
            if !reads.is_empty() {
                let indices: Vec<usize> = reads.drain(..).collect();
                let futures: Vec<Fut> = indices
                    .iter()
                    .map(|index| execute(*index, report.paused_ms))
                    .collect();
                let outcomes = futures::future::join_all(futures).await;
                for (index, outcome) in indices.into_iter().zip(outcomes) {
                    match outcome {
                        ChildCallOutcome::Ran(output) => {
                            report.record_ran(index, &output);
                            kernel.settle_tool(index);
                        }
                        ChildCallOutcome::TimedOut => {
                            report.stop = Some(ChildBatchStop::TimedOut);
                            report.record_not_run(index, &calls[index].name, "timed out");
                            kernel.settle_tool(index);
                        }
                    }
                }
                if report.stop.is_some() {
                    settle_remaining!();
                }
            }
        }};
    }

    loop {
        match action {
            ToolBatchAction::Run(step) => {
                // A barrier cannot start while earlier reads are still in
                // flight: it may touch the same files or the same stores.
                if step.mode == ToolMode::Serial {
                    flush_reads!();
                    if report.stop.is_some() {
                        break;
                    }
                }
                // A pause suspends the batch on this call exactly like an
                // approval: resume approves it, cancel settles it not-run.
                kernel.tool_approval_requested(step.index);
                let (cancelled, paused_ms) = checkpoint().await;
                report.paused_ms = report.paused_ms.saturating_add(paused_ms);
                if cancelled {
                    settle_remaining!();
                    report.stop = Some(ChildBatchStop::Cancelled);
                    break;
                }
                kernel.tool_approval_resolved(step.index, true);

                if step.mode == ToolMode::Parallel {
                    reads.push(step.index);
                    action = kernel.next_tool_action();
                    continue;
                }
                match execute(step.index, report.paused_ms).await {
                    ChildCallOutcome::Ran(output) => {
                        report.record_ran(step.index, &output);
                        kernel.settle_tool(step.index);
                    }
                    ChildCallOutcome::TimedOut => {
                        report.stop = Some(ChildBatchStop::TimedOut);
                        report.record_not_run(step.index, &calls[step.index].name, "timed out");
                        kernel.settle_tool(step.index);
                        settle_remaining!();
                        break;
                    }
                }
                action = kernel.next_tool_action();
            }
            ToolBatchAction::SettleNotRun { indices, reason } => {
                for index in indices {
                    if let Some(call) = calls.get(index) {
                        let detail = match reason {
                            SettleReason::Denied => child_denial_reason(kernel, call),
                            SettleReason::Cancelled => {
                                "cancelled before execution (session abort)".to_string()
                            }
                        };
                        report.record_not_run(index, &call.name, &detail);
                    }
                }
                action = kernel.next_tool_action();
            }
            ToolBatchAction::AwaitApproval { index } => {
                // The driver answers its own suspension; this is only
                // reachable if a caller asks while suspended.
                kernel.tool_approval_resolved(index, true);
                action = kernel.next_tool_action();
            }
            ToolBatchAction::Done => {
                flush_reads!();
                break;
            }
        }
    }
    kernel.finish_tool_batch(report.ran);
    report
}

// -- Event emission ----------------------------------------------------------
//
// Everything goes through `event_bus::publish`, never `app.emit`: the bus
// re-broadcasts to the WebView *and* feeds the daemon's SSE stream, so an
// `AppHandle`-only emit is invisible to every non-Tauri client. Event names
// come from the `crate::events` registry - the strings the frontend already
// subscribes to are load-bearing, so they are never inlined here.

/// Publish sub-agent progress under all three names the UI listens for.
///
/// `_app` is retained for call-site stability: `publish` already re-broadcasts
/// to the WebView, so emitting on the handle as well would deliver every
/// event twice.
fn emit_progress(
    _app: &AppHandle,
    task: &SubAgentTask,
    status: &str,
    current_tool: Option<&str>,
    current_file: Option<&str>,
    error: Option<&str>,
) {
    let now = chrono::Utc::now().timestamp_millis() as u64;
    let time_ms = now.saturating_sub(task.created_at_ms);
    let payload = serde_json::json!({
        "task_id": task.sub_agent_id,
        "description": task.goal_description,
        "kind": task.kind,
        "status": status,
        "turns_used": task.turns_used,
        "time_ms": time_ms,
        "current_tool": current_tool,
        "current_file": current_file,
        "error": error,
    });
    // -> WebView `agent-stream:subagent_progress`
    event_bus::publish(events::AGENT_STREAM_SUBAGENT_PROGRESS, payload);

    // Canonical session events (SSE protocol). -> WebView
    // `agent-stream:sub_agent_progress` and `session-subagent-progress`.
    let canonical = serde_json::json!({
        "sub_agent_id": task.sub_agent_id,
        "parent_session_id": task.parent_session_id,
        "kind": task.kind,
        "goal": task.goal_description,
        "status": status,
        "turns_used": task.turns_used,
        "current_tool": current_tool,
        "current_file": current_file,
        "error": error,
        "timestamp": now,
    });
    event_bus::publish(events::AGENT_STREAM_SUB_AGENT_PROGRESS, canonical.clone());
    event_bus::publish(events::SESSION_SUBAGENT_PROGRESS, canonical);
}

/// Publish a sub-agent lifecycle transition for `event` (`started`, `ended`,
/// `failed`).
///
/// The bus name is the canonical dotted `session.subagent.<event>`; the bus
/// rewrites it to the `session-subagent-<event>` Tauri name that
/// `harness-bridge` listens for.
fn emit_lifecycle(_app: &AppHandle, event: &str, payload: serde_json::Value) {
    event_bus::publish(&events::session_subagent(event), payload);
}

fn resolve_endpoint(options: &SubAgentRunOptions) -> (String, Option<String>, String) {
    // The same resolver the main harness uses, against the same encrypted
    // credential store. This used to read `config.toml` only, so a provider
    // configured in Settings worked for the main agent and 401'd for every
    // sub-agent - the two paths could not agree about who the user was.
    let r = crate::provider_store::resolve_turn(
        options.provider.as_deref(),
        options.endpoint_url.as_deref(),
        options.api_key.as_deref(),
        options.model.as_deref(),
    );
    (r.url, r.api_key, r.model)
}

/// Spawn a sub-agent run in the background. Returns immediately with the
/// sub-agent id; progress streams over `agent-stream:subagent_progress` and
/// `session.subagent.*`; the final result is persisted to the project DB.
/// When `prebuilt_bundle` is provided (built by the caller via
/// `build_sub_agent_context`), it is used as-is — otherwise it is built here.
#[allow(clippy::too_many_arguments)]
pub async fn run_sub_agent(
    app_handle: AppHandle,
    dir: String,
    parent_session_id: String,
    goal: String,
    kind: String,
    target_files: Vec<String>,
    options: SubAgentRunOptions,
    prebuilt_bundle: Option<SubAgentContextBundle>,
) -> Result<String, String> {
    // Refused before the task row exists: a rejected spawn must not leave a
    // Pending/Running row (or a registered worker) behind.
    check_depth(options.depth)?;

    // Pure/micro tasks get a lightweight profile (bounded budget, read-only
    // tools, smaller context). Non-pure kinds keep the existing profile.
    let micro_profile = MicroProfile::for_kind(&kind);
    let (max_turns, timeout_ms) = micro::resolve_budget(
        micro_profile.as_ref(),
        options.max_turns,
        options.timeout_ms,
    );

    // Bounded startup admission happens before the task row exists, so a busy
    // startup lane rejects cleanly without leaving a Pending/Running row.
    let startup_permit = crate::swarm::admission::global()
        .acquire_startup()
        .await
        .map_err(|error| format!("{}: {error}", error.code()))?;

    let mut task = SubAgentTask::new(&parent_session_id, &goal, &kind);
    task.target_files = target_files.clone();
    task.max_turns = max_turns;
    task.depth = options.depth;
    task.status = SubAgentStatus::Running;
    persist_task(&app_handle, &dir, &task)?;

    let sub_id = task.sub_agent_id.clone();
    let sub_id_ret = sub_id.clone();
    let control = super::control::register_worker(&sub_id);
    let app_clone = app_handle.clone();
    let dir_clone = dir.clone();
    let work_dir = options
        .worktree
        .clone()
        .filter(|wt| std::path::Path::new(wt).is_dir())
        .unwrap_or_else(|| dir.clone());
    let goal_clone = goal.clone();
    let kind_clone = kind.clone();
    let options_cancel = options.cancel.clone();

    tokio::spawn(async move {
        let _control_guard = WorkerControlGuard::new(sub_id.clone());
        let settlement = RunSettlement::new(&app_clone, &dir_clone, &sub_id, task.created_at_ms);
        let start = std::time::Instant::now();
        let (endpoint, api_key, model) = resolve_endpoint(&options);
        let depth = options.depth;

        // The sub-agent's own schemas, decided once. Pure/micro kinds are
        // mapped to their read-only base and filtered to the pure allowlist.
        // The prompt's tool list is rendered from these same values, so the
        // model is never told about a tool it cannot call.
        let schemas = micro::schemas_for_kind(&kind_clone);

        // Register in the world before the first turn, so a sibling that starts
        // while this one is running can see it — and, through the target files
        // it reserves below, cannot write over it. `RunGuard` settles the
        // lifecycle on every exit path, including the two early returns below.
        let profile = crate::vanta::sub_agent_profile(&sub_id, &kind_clone);
        let mut world = crate::vanta::RunGuard::begin(
            &app_clone,
            &dir_clone,
            &profile,
            crate::vanta::HarnessLifecycle::Planning,
        );
        if let Some(guard) = world.as_mut() {
            guard.track_task(&goal_clone);
        }
        // Pure micro tasks never write files, so they take no target-file
        // claims (keeps startup light and avoids touching the claim store).
        let reservations = if micro_profile.is_some() {
            None
        } else {
            world
                .as_ref()
                .map(|_| reserve_target_files(&app_clone, &dir_clone, &sub_id, &target_files))
        };
        if let Some(service) = world.as_ref().map(|g| g.service().clone()) {
            crate::vanta::prune_finished(&service, crate::vanta::agentlink::BOARD_MAX_AGENTS);
        }

        let mut task = match load_task(&app_clone, &dir_clone, &sub_id) {
            Ok(Some(t)) => t,
            _ => {
                let mut t = SubAgentTask::new(&parent_session_id, &goal_clone, &kind_clone);
                t.sub_agent_id = sub_id.clone();
                t.max_turns = max_turns;
                t.target_files = target_files.clone();
                t
            }
        };
        task.depth = depth;

        // 1. Build the context bundle (repo snapshot + memory, no re-exploration).
        //    Micro tasks use their smaller section budget and the bounded
        //    context admission lane (inside the builder). Cancellation is
        //    observed before the worker enters its turn loop; dropping the build
        //    future also drops its admission permit.
        let bundle = if let Some(mut b) = prebuilt_bundle {
            if run_is_cancelled(&control, &options_cancel) {
                None
            } else {
                if let Some(profile) = micro_profile.as_ref() {
                    b.max_section_tokens = b.max_section_tokens.min(profile.max_section_tokens);
                    b.max_context_chars = b.max_context_chars.min(profile.max_context_chars);
                }
                task.context_bundle = Some(b.clone());
                Some(Ok(b))
            }
        } else {
            let build_context = async {
                match micro_profile.as_ref() {
                    Some(profile) => {
                        build_sub_agent_context_budgeted(
                            &app_clone,
                            &dir_clone,
                            &sub_id,
                            &kind_clone,
                            &goal_clone,
                            &target_files,
                            profile.max_section_tokens,
                        )
                        .await
                    }
                    None => {
                        build_sub_agent_context(
                            &app_clone,
                            &dir_clone,
                            &sub_id,
                            &kind_clone,
                            &goal_clone,
                            &target_files,
                        )
                        .await
                    }
                }
            };
            tokio::select! {
                result = build_context => Some(result),
                _ = wait_any_cancel(&control, &options_cancel) => None,
            }
        };
        let bundle = match bundle {
            None => {
                if let Some(world) = world.as_mut() {
                    world.finish(crate::vanta::HarnessLifecycle::Failed);
                }
                let result = SubAgentResult::cancelled(
                    0,
                    start.elapsed().as_millis() as u64,
                    0,
                    Vec::new(),
                    Vec::new(),
                );
                finish_failed(&app_clone, &dir_clone, &mut task, result).await;
                return;
            }
            Some(Ok(b)) => b,
            Some(Err(e)) => {
                if let Some(world) = world.as_mut() {
                    world.finish(crate::vanta::HarnessLifecycle::Failed);
                }
                let result = SubAgentResult {
                    success: false,
                    output: String::new(),
                    summary: String::new(),
                    findings: Vec::new(),
                    modified_files: Vec::new(),
                    turns_used: 0,
                    time_ms: start.elapsed().as_millis() as u64,
                    tokens_used: 0,
                    error: Some(format!("Context build failed: {}", e)),
                };
                finish_failed(&app_clone, &dir_clone, &mut task, result).await;
                return;
            }
        };
        task.context_bundle = Some(bundle.clone());
        task.status = SubAgentStatus::Running;
        let _ = persist_task(&app_clone, &dir_clone, &task);

        emit_lifecycle(
            &app_clone,
            "started",
            serde_json::json!({
                "sub_agent_id": task.sub_agent_id,
                "parent_session_id": task.parent_session_id,
                "kind": task.kind,
                "goal": task.goal_description,
                "target_files": task.target_files,
                "context_provenance": bundle.provenance,
                "timestamp": chrono::Utc::now().timestamp_millis(),
            }),
        );
        emit_progress(&app_clone, &task, "running", None, None, None);
        // Startup/context preparation is complete: release the startup slot so
        // the next queued worker can begin while this one runs its turns.
        drop(startup_permit);

        let system_prompt = build_sub_agent_system_prompt(
            &kind_clone,
            &goal_clone,
            &target_files,
            &bundle,
            &schemas,
        );
        // Appended rather than threaded through the prompt builder: the
        // contention note is a property of this *run* (what the claim store said
        // when it started), not of the kind, and the builder has no way to know
        // it. `world_board` remains available every turn for the live answer.
        let custom_subagent = if micro_profile.is_some_and(|profile| profile.prompt_only) {
            String::new()
        } else {
            crate::agent::instructions::load_subagent_instructions(
                Some(&app_clone),
                &dir_clone,
                &kind_clone,
            )
        };
        let system_prompt = if custom_subagent.is_empty() {
            system_prompt
        } else {
            format!(
                "{system_prompt}\n\n## Custom Sub-Agent Instructions (User)\n{custom_subagent}\n"
            )
        };
        let system_prompt = match reservations.as_ref() {
            Some(reservations) if !reservations.contested.is_empty() => {
                format!("{system_prompt}{}", reservations.prompt_note())
            }
            _ => system_prompt,
        };

        // 2. The turn loop.
        //
        // The worker's conversation is persisted as `chat.turn` rows against
        // its own sub-agent id, the same record the main harness writes for a
        // chat session. The Supervisor thread view replays it; without these
        // rows a worker's reasoning and tool calls existed only in live events
        // and were gone after the run settled.
        let _ = record_chat_turn(
            &app_clone,
            &dir_clone,
            &sub_id,
            "user",
            &goal_clone,
            serde_json::json!({}),
            serde_json::json!({}),
        );
        let mut history: Vec<serde_json::Value> = Vec::new();
        let mut modified_files: Vec<String> = Vec::new();
        let mut findings: Vec<SubAgentFinding> = Vec::new();
        let mut total_tokens: u64 = 0;
        let mut last_signature = String::new();
        let mut repeated_no_progress = 0u32;
        let mut current_prompt = goal_clone.clone();
        let mut finish: Option<SubAgentResult> = None;
        let mut paused_ms_total: u64 = 0;
        // The child kernel: the same engine and transitions as the main loop,
        // narrowed by the profile the parent handed down. Budget, retry, abort
        // precedence and settlement all come from it - this runner only
        // performs the calls it authorizes.
        let mut kernel = KernelEngine::child(child_kernel_profile_for(
            &goal_clone,
            &sub_id,
            &parent_session_id,
            task.max_turns,
            &work_dir,
            &schemas,
            micro_profile,
        ));

        while finish.is_none() {
            let (cancelled_at_checkpoint, paused_ms) =
                wait_if_paused(&control, &app_clone, &task).await;
            paused_ms_total = paused_ms_total.saturating_add(paused_ms);
            let cancelled = cancelled_at_checkpoint || run_is_cancelled(&control, &options_cancel);
            let elapsed_ms = (start.elapsed().as_millis() as u64).saturating_sub(paused_ms_total);
            let turn_start = TurnStart::observe(
                cancelled,
                false,
                elapsed_ms,
                timeout_ms,
                false,
                task.turns_used.min(u32::MAX as u64) as u32,
                total_tokens,
            );
            match kernel.begin_turn(turn_start).action {
                TurnAction::Stop { .. } => {
                    finish = Some(SubAgentResult::cancelled(
                        task.turns_used,
                        start.elapsed().as_millis() as u64,
                        total_tokens,
                        findings.clone(),
                        modified_files.clone(),
                    ));
                    break;
                }
                TurnAction::Timeout { .. } => {
                    finish = Some(SubAgentResult::timed_out(
                        timeout_ms,
                        task.turns_used,
                        start.elapsed().as_millis() as u64,
                        total_tokens,
                        findings.clone(),
                        modified_files.clone(),
                    ));
                    break;
                }
                TurnAction::BudgetExhausted { max_turns } => {
                    finish = Some(SubAgentResult {
                        success: false,
                        output: String::new(),
                        summary: String::new(),
                        findings: findings.clone(),
                        modified_files: modified_files.clone(),
                        turns_used: task.turns_used,
                        time_ms: start.elapsed().as_millis() as u64,
                        tokens_used: total_tokens,
                        error: Some(format!("Exceeded max turns ({max_turns})")),
                    });
                    break;
                }
                TurnAction::BudgetGrace { .. } => {
                    // One tools-disabled turn so the sub-agent reports what it
                    // actually did. A hard failure here returned an empty
                    // summary and made the parent redo work the child had
                    // already finished.
                    current_prompt = format!(
                        "{} Report the files you changed and the commands you ran with their \
                         results. Set done:true after the report. Task: {}",
                        kernel.grace_prompt(),
                        task.goal_description
                    );
                }
                _ => {}
            }
            kernel.begin_provider_turn();
            if let Some(world) = world.as_mut() {
                world.set(crate::vanta::HarnessLifecycle::Executing);
            }
            // A long run outlives the claim TTL, so the reservation is renewed
            // each turn rather than at start. A renewal that loses the file to a
            // sibling is recorded, not fought over — see `reserve_target_files`.
            if let Some(reservations) = reservations.as_ref() {
                reservations.renew();
            }

            // LLM turn (non-streaming; provider-agnostic). The kernel owns the
            // retry/abort decision and reads the shared retry schedule; this
            // loop only performs the call and waits. A context overflow is
            // compacted once with the existing summarizer before the re-send.
            // Remaining differences (deliberate): no streaming hooks and no
            // provider failover chain.
            kernel.begin_provider_request(RetryPolicy::from_schedule(RetrySchedule::default()));
            let mut turn_steers: Vec<String> = Vec::new();
            let turn = loop {
                // Safe boundary: drain any steering queued while the previous
                // turn/tool batch or retry backoff was in flight. Never inject
                // into an in-flight provider or tool call.
                for steer in control.drain_steers() {
                    let _ = record_chat_turn(
                        &app_clone,
                        &dir_clone,
                        &sub_id,
                        "user",
                        &steer,
                        serde_json::json!({}),
                        serde_json::json!({}),
                    );
                    turn_steers.push(steer);
                }
                let prompt = super::control::apply_steers(&current_prompt, &turn_steers);
                let call = TurnCallArgs {
                    endpoint_url: endpoint.clone(),
                    api_key: api_key.clone(),
                    model: model.clone(),
                    prompt,
                    system_prompt: system_prompt.clone(),
                    history: history.clone(),
                    max_tokens: None,
                    temperature: options.temperature,
                    thinking: None,
                    provider: options.provider.clone(),
                    // The schemas this kind is allowed, not the parent's full set and
                    // not `None`: with `None` the model had no tool declarations at
                    // all and every call came back as prose.
                    tools: if kernel.tools_disabled() {
                        None
                    } else {
                        Some(schemas.clone())
                    },
                    stream_hooks: None,
                    session_id: Some(parent_session_id.clone()),
                    images: Vec::new(),
                };
                let budget_ms = remaining_budget_ms(start, paused_ms_total, timeout_ms);
                let outcome = tokio::select! {
                    result = tokio::time::timeout(
                        std::time::Duration::from_millis(budget_ms),
                        haru_turn_call(call),
                    ) => Some(result),
                    _ = wait_any_cancel(&control, &options_cancel) => None,
                };
                match outcome {
                    // Cancelled mid-call: stop promptly instead of waiting for
                    // the provider or the timeout.
                    None => {
                        finish = Some(SubAgentResult::cancelled(
                            task.turns_used,
                            start.elapsed().as_millis() as u64,
                            total_tokens,
                            findings.clone(),
                            modified_files.clone(),
                        ));
                        break None;
                    }
                    Some(Ok(Ok(t))) => break Some(t),
                    Some(Ok(Err(e))) => {
                        let cancelled = run_is_cancelled(&control, &options_cancel);
                        // A context-size rejection must not be retried
                        // unchanged: it is the one non-retryable failure a
                        // shorter history fixes.
                        let context_overflow =
                            crate::agent::run_loop::is_context_overflow_error(&e);
                        let decision =
                            kernel.observe(Observation::ProviderError(ProviderErrorObservation {
                                aborted: cancelled,
                                retryable: crate::swarm::llm::is_retryable_error(&e)
                                    && !cancelled
                                    && !context_overflow,
                                context_overflow,
                                message: e.clone(),
                                retry_after: None,
                            }));
                        match decision.action {
                            TurnAction::Stop { .. } => {
                                finish = Some(SubAgentResult::cancelled(
                                    task.turns_used,
                                    start.elapsed().as_millis() as u64,
                                    total_tokens,
                                    findings.clone(),
                                    modified_files.clone(),
                                ));
                                break None;
                            }
                            TurnAction::BackoffProvider { wait_secs, .. } => {
                                if sleep_cancellable(
                                    std::time::Duration::from_secs(wait_secs),
                                    &control,
                                    &options_cancel,
                                )
                                .await
                                {
                                    finish = Some(SubAgentResult::cancelled(
                                        task.turns_used,
                                        start.elapsed().as_millis() as u64,
                                        total_tokens,
                                        findings.clone(),
                                        modified_files.clone(),
                                    ));
                                    break None;
                                }
                                continue;
                            }
                            TurnAction::RecoverOverflow => {
                                // The kernel spent its one overflow
                                // recovery: summarize the child history with
                                // the existing compaction API and re-send.
                                emit_progress(&app_clone, &task, "compacting", None, None, None);
                                match crate::agent::compaction::compact_history(
                                    &app_clone,
                                    &dir_clone,
                                    &history,
                                    &endpoint,
                                    api_key.clone(),
                                    &model,
                                    options.provider.as_deref(),
                                )
                                .await
                                {
                                    Ok(compacted) => history = compacted,
                                    Err(error) => {
                                        finish = Some(SubAgentResult {
                                            success: false,
                                            output: String::new(),
                                            summary: String::new(),
                                            findings: findings.clone(),
                                            modified_files: modified_files.clone(),
                                            turns_used: task.turns_used,
                                            time_ms: start.elapsed().as_millis() as u64,
                                            tokens_used: total_tokens,
                                            error: Some(format!(
                                                "Context overflow and compaction failed: {error}"
                                            )),
                                        });
                                        break None;
                                    }
                                }
                                continue;
                            }
                            TurnAction::RetryProvider => continue,
                            TurnAction::Settle(outcome) => {
                                finish = Some(terminal_result(
                                    outcome,
                                    task.turns_used,
                                    start.elapsed().as_millis() as u64,
                                    total_tokens,
                                    findings.clone(),
                                    modified_files.clone(),
                                ));
                                break None;
                            }
                            _ => {
                                finish = Some(SubAgentResult {
                                    success: false,
                                    output: String::new(),
                                    summary: String::new(),
                                    findings: findings.clone(),
                                    modified_files: modified_files.clone(),
                                    turns_used: task.turns_used,
                                    time_ms: start.elapsed().as_millis() as u64,
                                    tokens_used: total_tokens,
                                    error: Some(e),
                                });
                                break None;
                            }
                        }
                    }
                    // The provider never answered. This is the automatic timeout
                    // firing mid-turn rather than at a checkpoint, so it must still
                    // produce the terminal, persisted timeout outcome.
                    Some(Err(_)) => {
                        finish = Some(SubAgentResult::timed_out(
                            timeout_ms,
                            task.turns_used,
                            start.elapsed().as_millis() as u64,
                            total_tokens,
                            findings.clone(),
                            modified_files.clone(),
                        ));
                        break None;
                    }
                }
            };
            let Some(turn) = turn else { break };

            task.turns_used += 1;
            if let Some(u) = &turn.usage {
                total_tokens = total_tokens.saturating_add(u.total_tokens);
            }
            for f in &turn.findings {
                let finding = SubAgentFinding {
                    finding_type: f
                        .finding_type
                        .clone()
                        .unwrap_or_else(|| "finding".to_string()),
                    description: f.description.clone(),
                    file: f.file.clone(),
                    details: f.details.clone(),
                };
                if !findings
                    .iter()
                    .any(|x| x.description == finding.description)
                {
                    findings.push(finding);
                }
            }

            // Durable transcript: one assistant turn per model response,
            // carrying the same `parts` shape the main harness records
            // (text, hidden reasoning, tool calls with `pending` status that
            // the batch completion below fills in with outputs).
            let recorded_turn = task.turns_used;
            let tool_rows: Vec<serde_json::Value> = turn
                .tool_calls
                .iter()
                .enumerate()
                .map(|(index, call)| {
                    serde_json::json!({
                        "call_id": format!("{sub_id}-turn-{recorded_turn}-call-{index}"),
                        "name": call.name,
                        "status": "pending",
                        "arguments": sub_agent_arguments_preview(&call.arguments),
                    })
                })
                .collect();
            let assistant_parts = serde_json::json!({
                "text": turn.explanation.clone(),
                "reasoning": sub_agent_turn_reasoning(turn.reasoning_content.as_deref()),
                "summary": turn.summary.clone(),
                "tools": tool_rows,
                "sources": turn.sources.clone(),
            });
            let assistant_usage = match &turn.usage {
                Some(usage) => serde_json::json!({
                    "prompt_tokens": usage.prompt_tokens,
                    "completion_tokens": usage.completion_tokens,
                    "total_tokens": usage.total_tokens,
                    "cached_tokens": usage.cached_tokens,
                }),
                None => serde_json::json!({}),
            };
            let assistant_seq = record_chat_turn(
                &app_clone,
                &dir_clone,
                &sub_id,
                "assistant",
                &turn.explanation,
                assistant_parts,
                assistant_usage,
            );

            // The same provider-turn contract as the main loop: abort first,
            // then blank/blocked recovery, then tools or a finished turn.
            let blank = turn.tool_calls.is_empty()
                && turn.explanation.trim().is_empty()
                && turn.summary.as_deref().unwrap_or("").trim().is_empty();
            let decision = kernel.observe(Observation::ProviderTurn(ProviderTurnObservation {
                aborted: run_is_cancelled(&control, &options_cancel),
                done: turn.done,
                tool_calls: turn.tool_calls.len(),
                empty: blank,
                truncated: turn.truncated,
                blocked: false,
            }));
            match decision.action {
                TurnAction::Stop { .. } => {
                    finish = Some(SubAgentResult::cancelled(
                        task.turns_used,
                        start.elapsed().as_millis() as u64,
                        total_tokens,
                        findings.clone(),
                        modified_files.clone(),
                    ));
                    break;
                }
                TurnAction::Settle(outcome) => {
                    finish = Some(terminal_result(
                        outcome,
                        task.turns_used,
                        start.elapsed().as_millis() as u64,
                        total_tokens,
                        findings.clone(),
                        modified_files.clone(),
                    ));
                    break;
                }
                // A blank turn is retried by the kernel's bounded counter.
                TurnAction::RetryProvider => {
                    current_prompt = format!(
                        "No tools used. Either use a tool or set done:true. Task: {}",
                        task.goal_description
                    );
                    continue;
                }
                _ => {}
            }

            let signature = format!(
                "done={} tools={}",
                turn.done,
                turn.tool_calls
                    .iter()
                    .map(|t| t.name.clone())
                    .collect::<Vec<_>>()
                    .join(",")
            );
            if turn.tool_calls.is_empty() && signature == last_signature {
                repeated_no_progress += 1;
            } else {
                repeated_no_progress = 0;
                last_signature = signature;
            }
            if repeated_no_progress >= 3 {
                // The guard detects the loop; the kernel classifies it and
                // arbitrates abort vs failure.
                let decision = kernel.observe(Observation::Failure(FailureObservation {
                    aborted: run_is_cancelled(&control, &options_cancel),
                    site: FailureSite::NoProgress,
                    error: "Stopped: repeated no-progress action.".to_string(),
                }));
                finish = Some(match decision.action {
                    TurnAction::Stop { .. } => SubAgentResult::cancelled(
                        task.turns_used,
                        start.elapsed().as_millis() as u64,
                        total_tokens,
                        findings.clone(),
                        modified_files.clone(),
                    ),
                    TurnAction::Settle(outcome) => terminal_result(
                        outcome,
                        task.turns_used,
                        start.elapsed().as_millis() as u64,
                        total_tokens,
                        findings.clone(),
                        modified_files.clone(),
                    ),
                    _ => SubAgentResult {
                        success: false,
                        output: String::new(),
                        summary: String::new(),
                        findings: findings.clone(),
                        modified_files: modified_files.clone(),
                        turns_used: task.turns_used,
                        time_ms: start.elapsed().as_millis() as u64,
                        tokens_used: total_tokens,
                        error: Some("Stopped: repeated no-progress action.".to_string()),
                    },
                });
                break;
            }

            let _ = persist_task(&app_clone, &dir_clone, &task);

            // Safe boundary: a steer that arrived while the model was finishing
            // wins over `done:true`. Keep the explanation as history and let the
            // next turn drain and apply the steering update.
            if turn.done
                && control.has_pending_steers()
                && !run_is_cancelled(&control, &options_cancel)
            {
                if !turn.explanation.trim().is_empty() {
                    history.push(serde_json::json!({
                        "role": "assistant",
                        "content": turn.explanation.clone(),
                    }));
                }
                current_prompt = format!("Continue with the task: {}", task.goal_description);
                continue;
            }

            if turn.done {
                finish = Some(SubAgentResult {
                    success: true,
                    output: turn.explanation.clone(),
                    summary: turn
                        .summary
                        .clone()
                        .unwrap_or_else(|| turn.explanation.clone()),
                    findings: findings.clone(),
                    modified_files: modified_files.clone(),
                    turns_used: task.turns_used,
                    time_ms: start.elapsed().as_millis() as u64,
                    tokens_used: total_tokens,
                    error: None,
                });
                break;
            }

            // A budget-grace turn is the last word by design. If the model still
            // did not set done:true, keep its report as a partial result instead
            // of discarding it; the parent can decide what to redo.
            if kernel.tools_disabled() {
                finish = Some(SubAgentResult {
                    success: false,
                    output: turn.explanation.clone(),
                    summary: turn
                        .summary
                        .clone()
                        .unwrap_or_else(|| turn.explanation.clone()),
                    findings: findings.clone(),
                    modified_files: modified_files.clone(),
                    turns_used: task.turns_used,
                    time_ms: start.elapsed().as_millis() as u64,
                    tokens_used: total_tokens,
                    error: Some(format!(
                        "Exceeded max turns ({}); partial report attached",
                        task.max_turns
                    )),
                });
                break;
            }

            // Execute tool calls through the kernel batch: parallel reads,
            // write barriers and conflicts, pause suspension and cancellation.
            // Tool execution itself stays in `swarm::tools`.
            if !turn.tool_calls.is_empty() {
                let execute = |index: usize, paused_so_far: u64| {
                    let call = turn.tool_calls[index].clone();
                    let app = app_clone.clone();
                    let work = work_dir.clone();
                    let project = dir_clone.clone();
                    let sub = sub_id.clone();
                    let parent = parent_session_id.clone();
                    let progress_task = task.clone();
                    let budget_ms = remaining_budget_ms(
                        start,
                        paused_ms_total.saturating_add(paused_so_far),
                        timeout_ms,
                    );
                    async move {
                        let current_file = call
                            .arguments
                            .get("path")
                            .or_else(|| call.arguments.get("file"))
                            .and_then(|value| value.as_str())
                            .map(str::to_string);
                        emit_progress(
                            &app,
                            &progress_task,
                            "running",
                            Some(&call.name),
                            current_file.as_deref(),
                            None,
                        );
                        let tool = crate::swarm::tools::with_active_project_root(
                            &project,
                            execute_sub_agent_tool_as(
                                &app,
                                &work,
                                &sub,
                                &call.name,
                                &call.arguments,
                            ),
                        );
                        let has_parent =
                            crate::agent::harness::SESSIONS.lock().contains_key(&parent);
                        let call_future = async {
                            if has_parent {
                                crate::swarm::tools::with_active_tool_session(&parent, tool).await
                            } else {
                                tool.await
                            }
                        };
                        match tokio::time::timeout(
                            std::time::Duration::from_millis(budget_ms),
                            call_future,
                        )
                        .await
                        {
                            Ok(output) => ChildCallOutcome::Ran(output),
                            Err(_) => ChildCallOutcome::TimedOut,
                        }
                    }
                };
                let checkpoint = || {
                    let control = control.clone();
                    let app = app_clone.clone();
                    let checkpoint_task = task.clone();
                    let cancel = options_cancel.clone();
                    async move {
                        let (cancelled_at_checkpoint, paused_ms) =
                            wait_if_paused(&control, &app, &checkpoint_task).await;
                        let cancelled =
                            cancelled_at_checkpoint || run_is_cancelled(&control, &cancel);
                        (cancelled, paused_ms)
                    }
                };
                let batch =
                    drive_child_tool_batch(&mut kernel, &turn.tool_calls, execute, checkpoint)
                        .await;
                paused_ms_total = paused_ms_total.saturating_add(batch.paused_ms);
                for path in &batch.modified_files {
                    if !modified_files.contains(path) {
                        modified_files.push(path.clone());
                        let _ = app_clone.emit(
                            "agent-stream:file_changed",
                            serde_json::json!({
                                "type": "file_changed",
                                "path": path,
                                "action": "modified",
                            }),
                        );
                    }
                }
                for (index, result) in batch.results.iter().enumerate() {
                    if let Some(result) = result {
                        history.push(serde_json::json!({
                            "role": "assistant",
                            "content": serde_json::to_string(&turn.tool_calls[index])
                                .unwrap_or_default(),
                        }));
                        history.push(serde_json::json!({
                            "role": "user",
                            "content": result,
                        }));
                    }
                }
                // Attach the real tool outputs and terminal statuses to the
                // recorded assistant turn. The batch also records not-run calls
                // ("Tool error: …" results), so every pending row resolves.
                if let Some(seq) = assistant_seq {
                    update_chat_turn_tools(
                        &app_clone,
                        &dir_clone,
                        &sub_id,
                        seq,
                        &batch.results,
                        &[],
                    );
                }
                match batch.stop {
                    Some(ChildBatchStop::Cancelled) => {
                        finish = Some(SubAgentResult::cancelled(
                            task.turns_used,
                            start.elapsed().as_millis() as u64,
                            total_tokens,
                            findings.clone(),
                            modified_files.clone(),
                        ));
                        break;
                    }
                    Some(ChildBatchStop::TimedOut) => {
                        finish = Some(SubAgentResult::timed_out(
                            timeout_ms,
                            task.turns_used,
                            start.elapsed().as_millis() as u64,
                            total_tokens,
                            findings.clone(),
                            modified_files.clone(),
                        ));
                        break;
                    }
                    None => {}
                }
                current_prompt = format!("Continue with the task: {}", task.goal_description);
            } else {
                current_prompt = format!(
                    "No tools used. Either use a tool or set done:true. Task: {}",
                    task.goal_description
                );
            }
        }

        // 3. Persist result + memory commit + events.
        //
        // Every exit path above lands here, including cancellation and timeout,
        // so the terminal row is written once and with the same shape:
        // `settle` sets status/result/completed_at_ms together.
        if let Some(result) = finish {
            task.settle(result.clone());
            // Mark settled only when the write landed: a failed terminal persist
            // must leave the drop guard free to retry instead of stranding a
            // Running row.
            if persist_task(&app_clone, &dir_clone, &task).is_ok() {
                settlement.mark();
            }

            if let Some(world) = world.as_mut() {
                world.finish(if result.success {
                    crate::vanta::HarnessLifecycle::Done
                } else {
                    crate::vanta::HarnessLifecycle::Failed
                });
            }

            // A pure micro task must not write project memory as a side effect.
            if micro_profile.is_none() {
                let _ = commit_to_memory(&app_clone, &dir_clone, &task, &result).await;
            }

            let status_str = task.status.as_str();
            emit_progress(
                &app_clone,
                &task,
                status_str,
                None,
                None,
                result.error.as_deref(),
            );
            emit_lifecycle(
                &app_clone,
                if result.success { "ended" } else { "failed" },
                serde_json::json!({
                    "sub_agent_id": task.sub_agent_id,
                    "parent_session_id": task.parent_session_id,
                    "kind": task.kind,
                    "goal": task.goal_description,
                    "status": status_str,
                    "success": result.success,
                    "summary": result.summary,
                    "error": result.error,
                    "findings": result.findings,
                    "modified_files": result.modified_files,
                    "turns_used": result.turns_used,
                    "time_ms": result.time_ms,
                    "tokens_used": result.tokens_used,
                    "timestamp": chrono::Utc::now().timestamp_millis(),
                }),
            );
        }
    });

    Ok(sub_id_ret)
}

/// How many `target_files` one sub-agent reserves.
///
/// Bounded because each reservation is a claim row, and a DAG node handed a
/// hundred target paths would pin the whole project for the length of its run.
/// The remaining paths are still written through the normal per-write claim, so
/// the cap costs contention warnings rather than safety.
const MAX_TARGET_FILE_CLAIMS: usize = 16;

/// A sub-agent's hold on its declared target files.
///
/// Two stores, because they answer two different questions. The router's claim
/// store is the *lock*: exclusive, path-prefix aware, TTL'd, and it refuses a
/// second agent, which is what stops two DAG nodes with overlapping
/// `target_files` from interleaving writes. The Vanta world is the *record*: it
/// records the reservation and the contention either way, so a refused
/// reservation still shows up on the board and the collision is visible instead
/// of merely prevented.
///
/// A refused reservation is not fatal. The DAG scheduler owns scheduling and a
/// node that cannot take its files still has work it may legitimately finish —
/// refusing to start would turn a contention into a scheduling deadlock, and the
/// actual write is refused at dispatch time anyway.
struct TargetReservations {
    /// The router's claim store, held so `Drop` can release without an
    /// `AppHandle` — a reservation that leaks on a panic or a cancellation is
    /// the failure `claims.rs` is most careful about.
    store: Arc<dyn crate::router::ClaimStore>,
    agent: String,
    /// Absolute, normalised resource keys held by this agent.
    resources: Vec<String>,
    /// Paths another agent already held when this one asked.
    contested: Vec<String>,
}

impl TargetReservations {
    /// Re-take the reservation so it outlives the claim TTL on a long run.
    ///
    /// Release-then-acquire rather than acquire-then-release: `acquire` is
    /// idempotent for an agent that already holds a claim and does *not* extend
    /// its deadline, so re-acquiring alone would let a five-minute TTL lapse
    /// mid-run.
    fn renew(&self) {
        let now = now_ms();
        for resource in &self.resources {
            let _ = self.store.release(&self.agent, resource);
            let claim = crate::router::Claim::new(
                &self.agent,
                resource.clone(),
                crate::router::ClaimMode::Exclusive,
                now,
            );
            if self.store.acquire(claim, now).is_err() {
                // A sibling took the file while the reservation had lapsed. Not
                // worth fighting for: the write will be refused at dispatch time
                // with a message naming the holder, which is the answer the model
                // needs.
                tracing::warn!(
                    agent = %self.agent,
                    resource = %resource,
                    "sub-agent lost its target-file reservation on renewal"
                );
            }
        }
    }

    /// A prompt section naming the files a sibling already holds.
    fn prompt_note(&self) -> String {
        if self.contested.is_empty() {
            return String::new();
        }
        format!(
            "\n## Contended Files\nThese files were already reserved by another agent when you started: {}\n\
             A write to one of them will be REFUSED. Do the work that is not blocked, and report the \
             conflict in your findings rather than trying to work around it.\n",
            self.contested.join(", ")
        )
    }
}

impl Drop for TargetReservations {
    fn drop(&mut self) {
        for resource in &self.resources {
            let _ = self.store.release(&self.agent, resource);
        }
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Assistant-visible argument preview for the transcript's tool rows.
///
/// Mirrors the main loop's preview: file bodies and patches are dropped so the
/// transcript carries the path/command, not a second copy of the file.
fn sub_agent_arguments_preview(arguments: &serde_json::Value) -> serde_json::Value {
    const DROP: [&str; 6] = [
        "content",
        "patch",
        "new_content",
        "old_content",
        "old_string",
        "new_string",
    ];
    let Some(map) = arguments.as_object() else {
        return serde_json::Value::Null;
    };
    let mut out = serde_json::Map::new();
    for (key, value) in map {
        if DROP.contains(&key.as_str()) {
            continue;
        }
        let rendered = match value {
            serde_json::Value::String(text) => sub_agent_truncate_chars(text, 240),
            serde_json::Value::Null => continue,
            other => other.to_string(),
        };
        out.insert(key.clone(), serde_json::Value::String(rendered));
    }
    serde_json::Value::Object(out)
}

/// Bound the hidden reasoning stored per turn (chars, not bytes).
fn sub_agent_turn_reasoning(reasoning: Option<&str>) -> String {
    reasoning
        .map(|text| sub_agent_truncate_chars(text, 32_000))
        .unwrap_or_default()
}

fn sub_agent_truncate_chars(value: &str, max_chars: usize) -> String {
    if value.chars().count() <= max_chars {
        return value.to_string();
    }
    let mut out: String = value.chars().take(max_chars).collect();
    out.push('…');
    out
}

fn reserve_target_files(
    app: &AppHandle,
    dir: &str,
    agent: &str,
    target_files: &[String],
) -> TargetReservations {
    use crate::router::{Claim, ClaimMode, ClaimStore};
    let claims = crate::router::bridge::shared_router(app);
    let store: Arc<dyn ClaimStore> = claims.claims().clone();
    let now = now_ms();
    let mut resources = Vec::new();
    let mut contested = Vec::new();
    for target in target_files.iter().take(MAX_TARGET_FILE_CLAIMS) {
        let absolute = std::path::Path::new(dir).join(target);
        let resource = crate::router::normalize_resource(&absolute.to_string_lossy());
        if resource.is_empty() {
            continue;
        }
        match store.acquire(
            Claim::new(agent, resource.clone(), ClaimMode::Exclusive, now),
            now,
        ) {
            Ok(_) => {
                resources.push(resource);
                crate::vanta::claim(app, dir, agent, target);
            }
            Err(crate::router::ClaimError::Conflict(conflict)) => {
                tracing::warn!(
                    agent,
                    target,
                    holders = %conflict.agents.join(","),
                    "sub-agent target files are already reserved"
                );
                contested.push(target.clone());
                // Recorded anyway: an unrecorded collision is the failure mode
                // this whole layer exists to remove.
                crate::vanta::claim(app, dir, agent, target);
            }
            Err(e) => tracing::warn!(agent, target, error = %e, "sub-agent claim refused"),
        }
    }
    TargetReservations {
        store,
        agent: agent.to_string(),
        resources,
        contested,
    }
}

/// The profile a sub-agent kernel runs under: its objective, mailbox, the tool
/// subset it was offered, the checkout it may write to and its turn budget.
#[cfg_attr(not(test), allow(dead_code))]
fn child_kernel_profile(
    goal: &str,
    sub_id: &str,
    parent_session_id: &str,
    max_turns: u64,
    work_dir: &str,
    schemas: &[serde_json::Value],
) -> KernelProfile {
    child_kernel_profile_for(
        goal,
        sub_id,
        parent_session_id,
        max_turns,
        work_dir,
        schemas,
        None,
    )
}

/// Like [`child_kernel_profile`], plus the read-only restriction for micro
/// (pure) tasks even if a caller somehow handed it a mutating schema.
fn child_kernel_profile_for(
    goal: &str,
    sub_id: &str,
    parent_session_id: &str,
    max_turns: u64,
    work_dir: &str,
    schemas: &[serde_json::Value],
    micro_profile: Option<MicroProfile>,
) -> KernelProfile {
    let allowed = schemas.iter().filter_map(|schema| {
        schema
            .get("name")
            .and_then(|name| name.as_str())
            .map(str::to_string)
    });
    let permissions = PermissionSubset::only(allowed);
    let permissions = if micro_profile.is_some() {
        permissions.with_read_only()
    } else {
        permissions
    };
    KernelProfile::child(goal, sub_id, KernelBudget::turns(max_turns))
        .with_parent(parent_session_id)
        .with_permissions(permissions)
        .with_write_scope(WriteScope::under(work_dir))
}

/// Map the kernel's arbitrated terminal outcome onto the sub-agent result
/// shape. The kernel already applied abort precedence, so a `Stopped` outcome
/// is the cancellation sentinel - never a failure.
fn terminal_result(
    outcome: TerminalOutcome,
    turns_used: u64,
    time_ms: u64,
    tokens_used: u64,
    findings: Vec<SubAgentFinding>,
    modified_files: Vec<String>,
) -> SubAgentResult {
    match outcome {
        TerminalOutcome::Stopped { .. } => {
            SubAgentResult::cancelled(turns_used, time_ms, tokens_used, findings, modified_files)
        }
        TerminalOutcome::Completed => SubAgentResult {
            success: true,
            output: String::new(),
            summary: String::new(),
            findings,
            modified_files,
            turns_used,
            time_ms,
            tokens_used,
            error: None,
        },
        TerminalOutcome::Failed(error) | TerminalOutcome::Exhausted(error) => SubAgentResult {
            success: false,
            output: String::new(),
            summary: String::new(),
            findings,
            modified_files,
            turns_used,
            time_ms,
            tokens_used,
            error: Some(error),
        },
    }
}

async fn finish_failed(
    app: &AppHandle,
    dir: &str,
    task: &mut SubAgentTask,
    result: SubAgentResult,
) {
    task.settle(result.clone());
    let _ = persist_task(app, dir, task);
    if MicroProfile::for_kind(&task.kind).is_none() {
        let _ = commit_to_memory(app, dir, task, &result).await;
    }
    emit_progress(app, task, "failed", None, None, result.error.as_deref());
    emit_lifecycle(
        app,
        "failed",
        serde_json::json!({
            "sub_agent_id": task.sub_agent_id,
            "parent_session_id": task.parent_session_id,
            "kind": task.kind,
            "goal": task.goal_description,
            "status": task.status.as_str(),
            "success": false,
            "error": result.error,
            "timestamp": chrono::Utc::now().timestamp_millis(),
        }),
    );
}

/// Look up a persisted result (used by commands and the UI).
pub fn get_result(
    app_handle: &AppHandle,
    dir: &str,
    sub_agent_id: &str,
) -> Result<Option<SubAgentResult>, String> {
    Ok(load_task(app_handle, dir, sub_agent_id)?.and_then(|t| t.result))
}

pub fn list_results(
    app_handle: &AppHandle,
    dir: &str,
    parent_session_id: Option<&str>,
) -> Result<Vec<SubAgentTask>, String> {
    list_tasks(app_handle, dir, parent_session_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unique_id(tag: &str) -> String {
        format!("sub-agent-test-{}-{}", tag, uuid::Uuid::new_v4())
    }

    #[test]
    fn worker_controls_pause_resume_and_cancel() {
        let id = unique_id("control");
        let control = install_test_control(&id);

        assert!(pause_sub_agent(&id));
        assert!(is_sub_agent_paused(&id));

        assert!(resume_sub_agent(&id));
        assert!(!is_sub_agent_paused(&id));

        // Cancel unpauses and trips the cancelled flag: a denied gate must not
        // leave a paused zombie behind.
        assert!(cancel_sub_agent(&id));
        assert!(control.is_cancelled());
        assert!(!control.is_paused());

        remove_test_control(&id);
    }

    #[tokio::test]
    async fn worker_cancel_wakes_the_in_flight_wait() {
        let control = Arc::new(WorkerControl::default());
        let waiter = {
            let control = control.clone();
            tokio::spawn(async move {
                wait_any_cancel(&control, &None).await;
                control.is_cancelled()
            })
        };
        tokio::task::yield_now().await;
        assert!(!waiter.is_finished());
        control.request_cancel();
        let woke = tokio::time::timeout(std::time::Duration::from_secs(1), waiter)
            .await
            .expect("cancel must wake the wait")
            .unwrap();
        assert!(woke);
    }

    #[tokio::test]
    async fn retry_backoff_stops_on_worker_cancel() {
        let control = Arc::new(WorkerControl::default());
        let handle = {
            let control = control.clone();
            tokio::spawn(async move {
                sleep_cancellable(std::time::Duration::from_secs(30), &control, &None).await
            })
        };
        tokio::task::yield_now().await;
        control.request_cancel();
        let cancelled = tokio::time::timeout(std::time::Duration::from_secs(1), handle)
            .await
            .expect("cancel must end the backoff")
            .unwrap();
        assert!(cancelled);
    }

    #[test]
    fn marked_micro_child_profile_is_read_only_and_keeps_only_pure_tools() {
        let schemas = crate::swarm::micro::schemas_for_kind("micro-read");
        let work_dir = std::env::temp_dir().join("haru-runner-micro");
        let profile = crate::swarm::micro::MicroProfile::for_kind("micro-read");
        let kernel_profile = child_kernel_profile_for(
            "read the parser",
            "sub-micro",
            "session-1",
            4,
            &work_dir.to_string_lossy(),
            &schemas,
            profile,
        );
        assert!(kernel_profile.permissions.is_read_only());
        let kernel = KernelEngine::child(kernel_profile);
        assert!(kernel.permits_tool("view_file"));
        assert!(!kernel.permits_tool("write_to_file"));
        assert!(!kernel.permits_tool("run_command"));
        // Even if a mutating schema were accidentally offered, the read-only
        // subset refuses its effect.
        let leaky = vec![serde_json::json!({ "name": "write_to_file" })];
        let leaky_profile = child_kernel_profile_for(
            "read",
            "sub-micro",
            "session-1",
            4,
            &work_dir.to_string_lossy(),
            &leaky,
            profile,
        );
        let leaky_kernel = KernelEngine::child(leaky_profile);
        assert!(!leaky_kernel.permits_tool("write_to_file"));
    }

    #[test]
    fn explicit_micro_child_profile_has_no_tools_at_all() {
        let schemas = crate::swarm::micro::schemas_for_kind("micro");
        assert!(schemas.is_empty());
        let work_dir = std::env::temp_dir().join("haru-runner-micro-prompt-only");
        let profile = crate::swarm::micro::MicroProfile::for_kind("micro");
        assert!(profile.unwrap().prompt_only);
        let kernel_profile = child_kernel_profile_for(
            "count 12 items",
            "sub-micro",
            "session-1",
            2,
            &work_dir.to_string_lossy(),
            &schemas,
            profile,
        );
        assert!(kernel_profile.permissions.is_read_only());
        let kernel = KernelEngine::child(kernel_profile);
        assert!(!kernel.permits_tool("view_file"));
        assert!(!kernel.permits_tool("grep_search"));
        assert!(!kernel.permits_tool("write_to_file"));
        assert!(!kernel.permits_tool("run_command"));
    }

    /// The registry predicates answer `false` for an id that is not a live
    /// worker, and the commands rely on that to report "nothing was controlled"
    /// instead of pretending success.
    #[test]
    fn controls_report_false_for_unknown_ids() {
        let id = unique_id("missing");
        assert!(!pause_sub_agent(&id));
        assert!(!resume_sub_agent(&id));
        assert!(!cancel_sub_agent(&id));
        assert!(!is_sub_agent_paused(&id));
    }

    /// A paused worker stays paused (resume is the only way out), and resume on
    /// an unpaused worker is a no-op success — the Supervisor sends both
    /// unconditionally after a gate decision.
    #[test]
    fn pause_is_idempotent_and_resume_is_harness_safe() {
        let id = unique_id("idempotent");
        install_test_control(&id);

        assert!(pause_sub_agent(&id));
        assert!(pause_sub_agent(&id));
        assert!(is_sub_agent_paused(&id));
        assert!(resume_sub_agent(&id));
        assert!(resume_sub_agent(&id));
        assert!(!is_sub_agent_paused(&id));

        remove_test_control(&id);
    }

    #[test]
    fn depth_limit_accepts_up_to_the_max_and_refuses_beyond_it() {
        assert!(check_depth(0).is_ok());
        assert!(check_depth(MAX_SUB_AGENT_DEPTH).is_ok());

        let err = check_depth(MAX_SUB_AGENT_DEPTH + 1).unwrap_err();
        assert!(
            err.starts_with(DEPTH_LIMIT_ERROR),
            "depth error must be machine-readable, got: {err}"
        );
        assert!(err.contains("exceeds the maximum"));
    }

    /// The timeout check ignores paused time, so a gate that held the worker for
    /// an hour does not count against the run's budget.
    #[test]
    fn deadline_ignores_paused_time() {
        assert!(!deadline_exceeded(100_000, 0, 180_000));
        assert!(deadline_exceeded(200_000, 0, 180_000));
        // 200s elapsed but 100s of it paused → 100s of work, under budget.
        assert!(!deadline_exceeded(200_000, 100_000, 180_000));
        // Saturating subtraction: paused > elapsed must not underflow.
        assert!(!deadline_exceeded(10, 500, 180_000));
    }

    /// The remaining budget is never zero, so `tokio::time::timeout` always gets
    /// a valid duration even when the deadline has already passed.
    #[test]
    fn remaining_budget_is_floored_at_one_ms() {
        let start = std::time::Instant::now();
        assert_eq!(remaining_budget_ms(start, 0, 0), 1);
        assert!(remaining_budget_ms(start, 0, 60_000) > 0);
    }

    /// The child kernel is the same engine as the main loop, narrowed by what
    /// the parent offered: its schemas, its checkout and its turn budget.
    #[test]
    fn child_profile_narrows_to_the_offered_tools_checkout_and_budget() {
        let schemas = vec![
            serde_json::json!({ "name": "view_file" }),
            serde_json::json!({ "name": "write_to_file" }),
        ];
        let work_dir = std::env::temp_dir().join("haru-runner-child");
        let profile = child_kernel_profile(
            "fix it",
            "sub-1",
            "session-1",
            5,
            &work_dir.to_string_lossy(),
            &schemas,
        );
        assert_eq!(profile.mailbox_id.as_deref(), Some("sub-1"));
        assert_eq!(profile.parent_mailbox_id.as_deref(), Some("session-1"));
        assert_eq!(profile.max_turns(), Some(5));
        assert_eq!(profile.permissions.allowed_tools().unwrap().len(), 2);

        let kernel = KernelEngine::child(profile);
        assert!(kernel.permits_tool("view_file"));
        assert!(kernel.permits_tool("write_to_file"));
        assert!(!kernel.permits_tool("run_command"));
        assert!(kernel.permits_write("src/main.rs"));
        assert!(!kernel.permits_write("../../escape.rs"));
    }

    /// Every kernel terminal outcome lands in exactly one result shape, and a
    /// Stop can never be reported as a failure.
    #[test]
    fn terminal_outcomes_map_once_with_abort_precedence() {
        let stopped = terminal_result(
            TerminalOutcome::Stopped { reason: None },
            2,
            10,
            20,
            Vec::new(),
            vec!["a.rs".into()],
        );
        assert!(!stopped.success);
        assert_eq!(stopped.error.as_deref(), Some(CANCEL_ERROR));
        assert_eq!(stopped.modified_files, vec!["a.rs".to_string()]);

        let failed = terminal_result(
            TerminalOutcome::Failed("boom".into()),
            1,
            2,
            3,
            Vec::new(),
            Vec::new(),
        );
        assert!(!failed.success);
        assert_eq!(failed.error.as_deref(), Some("boom"));

        let exhausted = terminal_result(
            TerminalOutcome::Exhausted("Exceeded max turns (3)".into()),
            1,
            2,
            3,
            Vec::new(),
            Vec::new(),
        );
        assert!(!exhausted.success);
        assert!(exhausted
            .error
            .as_deref()
            .unwrap()
            .contains("Exceeded max turns"));

        let completed =
            terminal_result(TerminalOutcome::Completed, 1, 2, 3, Vec::new(), Vec::new());
        assert!(completed.success);
        assert!(completed.error.is_none());
    }

    // -- Child tool batch ----------------------------------------------------

    fn call(name: &str, arguments: serde_json::Value) -> ToolCallPayload {
        ToolCallPayload {
            id: None,
            name: name.to_string(),
            arguments,
        }
    }

    fn tool_output(name: &str, text: &str) -> ToolOutput {
        ToolOutput {
            name: name.to_string(),
            output: text.to_string(),
            modified_file: None,
            modified_files: Vec::new(),
            outcome: crate::swarm::tools::ToolOutcome::Succeeded,
            full_output_path: None,
        }
    }

    fn no_pause() -> impl std::future::Future<Output = (bool, u64)> {
        async { (false, 0) }
    }

    /// Independent pure reads are handed out together and actually overlap.
    #[tokio::test]
    async fn child_batch_overlaps_independent_reads() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let mut kernel = KernelEngine::new(None);
        let calls = vec![
            call("view_file", serde_json::json!({ "path": "src/a.rs" })),
            call("grep_search", serde_json::json!({ "pattern": "needle" })),
        ];
        let active = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let execute = {
            let active = active.clone();
            let peak = peak.clone();
            move |index: usize, _: u64| {
                let active = active.clone();
                let peak = peak.clone();
                async move {
                    let now = active.fetch_add(1, Ordering::SeqCst) + 1;
                    peak.fetch_max(now, Ordering::SeqCst);
                    tokio::task::yield_now().await;
                    active.fetch_sub(1, Ordering::SeqCst);
                    ChildCallOutcome::Ran(tool_output("tool", &format!("read {index}")))
                }
            }
        };
        let report = drive_child_tool_batch(&mut kernel, &calls, execute, no_pause).await;
        assert_eq!(report.ran, 2);
        assert_eq!(peak.load(Ordering::SeqCst), 2, "reads must overlap");
        assert!(report.stop.is_none());
        assert!(report.results.iter().all(Option::is_some));
    }

    /// Conflicting writes are serialized by the kernel and named in the
    /// batch's one observation.
    #[tokio::test]
    async fn child_batch_serializes_conflicting_writes() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let mut kernel = KernelEngine::new(None);
        let calls = vec![
            call(
                "write_to_file",
                serde_json::json!({ "path": "src/lib.rs", "content": "a" }),
            ),
            call(
                "write_to_file",
                serde_json::json!({ "path": "src/lib.rs", "content": "b" }),
            ),
        ];
        let active = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let order = Arc::new(parking_lot::Mutex::new(Vec::new()));
        let execute = {
            let active = active.clone();
            let peak = peak.clone();
            let order = order.clone();
            move |index: usize, _: u64| {
                let active = active.clone();
                let peak = peak.clone();
                let order = order.clone();
                async move {
                    let now = active.fetch_add(1, Ordering::SeqCst) + 1;
                    peak.fetch_max(now, Ordering::SeqCst);
                    order.lock().push(index);
                    tokio::task::yield_now().await;
                    active.fetch_sub(1, Ordering::SeqCst);
                    ChildCallOutcome::Ran(tool_output("write_to_file", "ok"))
                }
            }
        };
        let report = drive_child_tool_batch(&mut kernel, &calls, execute, no_pause).await;
        assert_eq!(report.ran, 2);
        assert_eq!(peak.load(Ordering::SeqCst), 1, "writes must never overlap");
        assert_eq!(*order.lock(), vec![0, 1]);
        let observation = kernel.state().last_tool_batch.as_ref().unwrap();
        assert_eq!(observation.conflicts, vec![(0, 1)]);
    }

    /// A pause suspends the batch on the current call and resumes it after.
    #[tokio::test]
    async fn child_batch_suspends_on_a_pause_and_resumes() {
        use std::sync::atomic::{AtomicU32, Ordering};

        let mut kernel = KernelEngine::new(None);
        let calls = vec![
            call("view_file", serde_json::json!({ "path": "a.rs" })),
            call("view_file", serde_json::json!({ "path": "b.rs" })),
        ];
        let pauses = Arc::new(AtomicU32::new(1));
        let checkpoint = {
            let pauses = pauses.clone();
            move || {
                let pauses = pauses.clone();
                async move {
                    if pauses.load(Ordering::SeqCst) > 0 {
                        pauses.fetch_sub(1, Ordering::SeqCst);
                        (false, 7)
                    } else {
                        (false, 0)
                    }
                }
            }
        };
        let execute = |index: usize, _: u64| async move {
            ChildCallOutcome::Ran(tool_output("view_file", &format!("{index}")))
        };
        let report = drive_child_tool_batch(&mut kernel, &calls, execute, checkpoint).await;
        assert_eq!(report.paused_ms, 7);
        assert_eq!(report.ran, 2);
        assert!(report.stop.is_none());
    }

    /// A cancel while the batch is suspended settles the suspended call and
    /// every remaining call exactly once.
    #[tokio::test]
    async fn child_batch_cancel_settles_remaining_calls_once() {
        use std::sync::atomic::{AtomicU32, Ordering};

        let mut kernel = KernelEngine::new(None);
        let calls = vec![
            call("view_file", serde_json::json!({ "path": "a.rs" })),
            call(
                "write_to_file",
                serde_json::json!({ "path": "b.rs", "content": "x" }),
            ),
            call("view_file", serde_json::json!({ "path": "c.rs" })),
        ];
        let checkpoints = Arc::new(AtomicU32::new(0));
        let checkpoint = {
            let checkpoints = checkpoints.clone();
            move || {
                let checkpoints = checkpoints.clone();
                async move {
                    let n = checkpoints.fetch_add(1, Ordering::SeqCst);
                    if n == 1 {
                        (true, 3)
                    } else {
                        (false, 0)
                    }
                }
            }
        };
        let execute = |_: usize, _: u64| async { ChildCallOutcome::Ran(tool_output("tool", "ok")) };
        let report = drive_child_tool_batch(&mut kernel, &calls, execute, checkpoint).await;
        assert_eq!(report.stop, Some(ChildBatchStop::Cancelled));
        assert_eq!(report.ran, 1);
        assert_eq!(report.paused_ms, 3);
        assert!(
            report.results.iter().all(Option::is_some),
            "every call must get a paired result"
        );
        let observation = kernel.state().last_tool_batch.as_ref().unwrap();
        assert_eq!(observation.calls, 3);
        assert_eq!(observation.ran, 1);
        assert_eq!(observation.cancelled, 2);
    }

    /// The child profile is the approval authority: a call outside it gets a
    /// model-visible denial and never runs.
    #[tokio::test]
    async fn child_batch_refuses_calls_outside_the_profile() {
        let profile = KernelProfile::child("audit", "sub-1", KernelBudget::turns(1))
            .with_permissions(PermissionSubset::only(["view_file"]));
        let mut kernel = KernelEngine::child(profile);
        let calls = vec![call(
            "run_command",
            serde_json::json!({ "command": "rm -rf target" }),
        )];
        let execute =
            |_: usize, _: u64| async { ChildCallOutcome::Ran(tool_output("run_command", "ran")) };
        let report = drive_child_tool_batch(&mut kernel, &calls, execute, no_pause).await;
        assert_eq!(report.ran, 0);
        let result = report.results[0].as_deref().unwrap();
        assert!(result.contains("permission subset"), "{result}");
        assert_eq!(kernel.state().last_tool_batch.as_ref().unwrap().denied, 1);
    }

    /// A context-size rejection spends the one kernel overflow recovery, and a
    /// second one settles: the child compacts at most once per turn.
    #[test]
    fn child_overflow_recovers_once_then_settles() {
        let mut kernel = KernelEngine::new(None);
        kernel.begin_provider_request(RetryPolicy::from_schedule(RetrySchedule::default()));
        let overflow = || {
            Observation::ProviderError(ProviderErrorObservation {
                aborted: false,
                retryable: false,
                context_overflow: true,
                message: "prompt is too long: 210000 tokens > 200000 maximum".into(),
                retry_after: None,
            })
        };
        assert_eq!(
            kernel.observe(overflow()).action,
            TurnAction::RecoverOverflow
        );
        assert!(matches!(
            kernel.observe(overflow()).action,
            TurnAction::Settle(_)
        ));
    }

    /// The overflow detector the runner feeds the kernel is the run loop's,
    /// so the child and the main loop recover from the same vendor shapes.
    #[test]
    fn a_child_overflow_message_is_recognized() {
        assert!(crate::agent::run_loop::is_context_overflow_error(
            "prompt is too long: 210000 tokens > 200000 maximum"
        ));
        assert!(!crate::agent::run_loop::is_context_overflow_error(
            "invalid api key"
        ));
    }
}
