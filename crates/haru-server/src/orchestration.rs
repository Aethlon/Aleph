//! Headless orchestration: run a `haru-orchestrator` DAG with the shared
//! runtime.
//!
//! Vanta is the user-facing lead. Each ready work item becomes a scoped worker
//! run with its own host, access mode and tool set; results flow back into the
//! plan, and Vanta writes one final report. The DAG, roster and state machine
//! live in `haru-orchestrator`; the loop lives in `haru-runtime`.

use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::stream::{FuturesUnordered, StreamExt};
use haru_gateway::TaskKind;
use haru_host::async_trait;
use haru_host::Access;
use haru_orchestrator::{
    agent, AgentRole, AgentSpec, OrchestrationPlan, Orchestrator, PlanKind, PlanSummary, WorkItem,
};
use haru_runtime::{EventSink, ExecutorSnapshot, RunEvent, RunRequest, ToolExecutor};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::host::{HostSink, LocalHost};
use crate::provider::{self, OpenAiProvider};
use crate::tools::{self, ToolContext};
use crate::{now_ms, Config};

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct CreateOrchestration {
    pub goal: String,
    #[serde(default)]
    pub kind: Option<String>,
    pub dir: String,
    /// Allow the write-capable roles to edit the tree. Default is read-only.
    #[serde(default)]
    pub apply: bool,
    #[serde(default)]
    pub max_parallel: Option<usize>,
    #[serde(default)]
    pub max_turns: Option<u32>,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
    #[serde(default)]
    pub model: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct OrchestrationEvent {
    pub at_ms: i64,
    pub item: Option<String>,
    pub kind: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct OrchestrationView {
    pub id: String,
    pub goal: String,
    pub kind: String,
    pub dir: String,
    pub status: String,
    pub apply: bool,
    pub created_at_ms: i64,
    pub finished_at_ms: Option<i64>,
    pub error: Option<String>,
    pub plan: OrchestrationPlan,
    pub summary: PlanSummary,
    pub events: Vec<OrchestrationEvent>,
    pub report: Option<String>,
}

pub(crate) struct OrchestrationRecord {
    pub view: OrchestrationView,
    pub cancel: Arc<AtomicBool>,
}

pub(crate) type OrchestrationStore = Arc<Mutex<HashMap<String, OrchestrationRecord>>>;

pub(crate) fn plan_kind(raw: Option<&str>) -> Result<PlanKind, String> {
    match raw.map(str::trim).filter(|value| !value.is_empty()) {
        Some(raw) => PlanKind::parse(raw)
            .ok_or_else(|| "kind must be feature, bug, research, review or general".to_string()),
        None => Ok(PlanKind::General),
    }
}

/// Build the initial plan and view. The HTTP layer validates the directory and
/// inserts the record before spawning [`run`].
pub(crate) fn prepare(
    id: String,
    request: &CreateOrchestration,
    dir: &Path,
    kind: PlanKind,
) -> Result<OrchestrationView, String> {
    let mut plan = haru_orchestrator::plan(request.goal.trim(), kind);
    if let Some(max) = request.max_parallel {
        plan.max_parallel = max.clamp(1, 8);
    }
    let orchestrator = Orchestrator::new(plan.clone()).map_err(|error| error.to_string())?;
    Ok(OrchestrationView {
        id,
        goal: request.goal.trim().to_string(),
        kind: format!("{kind:?}").to_ascii_lowercase(),
        dir: crate::display_path(dir),
        status: "queued".to_string(),
        apply: request.apply,
        created_at_ms: now_ms(),
        finished_at_ms: None,
        error: None,
        plan,
        summary: orchestrator.summary(),
        events: Vec::new(),
        report: None,
    })
}

pub(crate) fn push_event(
    store: &OrchestrationStore,
    id: &str,
    item: Option<&str>,
    kind: &str,
    message: impl Into<String>,
) {
    let Ok(mut guard) = store.lock() else {
        return;
    };
    if let Some(record) = guard.get_mut(id) {
        if record.view.events.len() < 1_000 {
            record.view.events.push(OrchestrationEvent {
                at_ms: now_ms(),
                item: item.map(str::to_string),
                kind: kind.to_string(),
                message: message.into(),
            });
        }
    }
}

fn update_view(store: &OrchestrationStore, id: &str, update: impl FnOnce(&mut OrchestrationView)) {
    if let Ok(mut guard) = store.lock() {
        if let Some(record) = guard.get_mut(id) {
            update(&mut record.view);
        }
    }
}

fn sync_plan(store: &OrchestrationStore, id: &str, orchestrator: &Orchestrator) {
    update_view(store, id, |view| {
        view.plan = orchestrator.plan().clone();
        view.summary = orchestrator.summary();
    });
}

fn cancelled(store: &OrchestrationStore, id: &str) -> bool {
    store
        .lock()
        .ok()
        .and_then(|guard| {
            guard
                .get(id)
                .map(|record| record.cancel.load(Ordering::SeqCst))
        })
        .unwrap_or(false)
}

enum Finish {
    Completed { report: String, failed: bool },
    Cancelled,
}

/// Drive one orchestration run to completion.
pub(crate) async fn run(
    config: Arc<Config>,
    store: OrchestrationStore,
    id: String,
    request: CreateOrchestration,
    dir: PathBuf,
    plan: OrchestrationPlan,
) {
    update_view(&store, &id, |view| view.status = "running".to_string());
    push_event(&store, &id, None, "status", "orchestration started");

    let finish = run_plan(&config, &store, &id, &request, &dir, plan).await;
    let (mut status, mut report, mut error) = match finish {
        Ok(Finish::Completed { report, failed }) => {
            if failed {
                (
                    "failed".to_string(),
                    Some(report),
                    Some("one or more workers failed; see the report".to_string()),
                )
            } else {
                ("completed".to_string(), Some(report), None)
            }
        }
        Ok(Finish::Cancelled) => ("cancelled".to_string(), None, None),
        Err(error) => ("failed".to_string(), None, Some(error)),
    };
    let has_report;
    {
        // The cancellation endpoint sets the flag under this same lock.
        let Ok(mut guard) = store.lock() else {
            return;
        };
        let Some(record) = guard.get_mut(&id) else {
            return;
        };
        if record.cancel.load(Ordering::SeqCst) {
            status = "cancelled".to_string();
            report = None;
            error = None;
        }
        has_report = report.is_some();
        record.view.status = status.clone();
        record.view.report = report;
        record.view.error = error.clone();
        record.view.finished_at_ms = Some(now_ms());
    }
    if has_report {
        push_event(&store, &id, None, "report", "final report ready");
    } else if let Some(error) = error {
        push_event(&store, &id, None, "error", error);
    }
    push_event(&store, &id, None, "status", status);
}

async fn run_plan(
    config: &Config,
    store: &OrchestrationStore,
    run_id: &str,
    request: &CreateOrchestration,
    dir: &Path,
    plan: OrchestrationPlan,
) -> Result<Finish, String> {
    let mut orchestrator = Orchestrator::new(plan).map_err(|error| error.to_string())?;
    run_workers(
        store,
        run_id,
        &mut orchestrator,
        |item, upstream| async move {
            run_item(config, store, run_id, request, dir, &item, &upstream).await
        },
    )
    .await?;

    if cancelled(store, run_id) {
        cancel_remaining(&mut orchestrator);
        sync_plan(store, run_id, &orchestrator);
        push_event(store, run_id, None, "status", "cancelled by user");
        return Ok(Finish::Cancelled);
    }

    let plan = orchestrator.plan();
    let summary = orchestrator.summary();
    // Unlike workers, the tool-free report can be dropped without interrupting
    // workspace cleanup. The HTTP endpoint exposes cancellation as a flag.
    let report = tokio::select! {
        biased;
        _ = wait_for_cancellation(store, run_id) => return Ok(Finish::Cancelled),
        report = synthesize(config, store, run_id, request, plan) => report,
    };
    if cancelled(store, run_id) {
        return Ok(Finish::Cancelled);
    }
    let report = report.unwrap_or_else(|error| {
        push_event(
            store,
            run_id,
            None,
            "warning",
            format!("report synthesis: {error}"),
        );
        fallback_report(plan)
    });
    Ok(Finish::Completed {
        report,
        failed: summary.failed > 0 || summary.blocked > 0,
    })
}

async fn wait_for_cancellation(store: &OrchestrationStore, run_id: &str) {
    while !cancelled(store, run_id) {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn run_workers<F>(
    store: &OrchestrationStore,
    run_id: &str,
    orchestrator: &mut Orchestrator,
    execute: impl Fn(WorkItem, String) -> F,
) -> Result<(), String>
where
    F: Future<Output = Result<String, String>>,
{
    let mut workers = FuturesUnordered::new();
    loop {
        // Stop dispatching on cancellation, but keep polling workers through
        // cleanup and recording their successful results.
        let ready: Vec<WorkItem> = if cancelled(store, run_id) {
            Vec::new()
        } else {
            orchestrator.ready().into_iter().cloned().collect()
        };
        let mut accepted_plan = false;
        for item in ready {
            if item.id == "vanta-plan" {
                orchestrator
                    .start(&item.id)
                    .map_err(|error| error.to_string())?;
                orchestrator
                    .complete(
                        &item.id,
                        format!("plan accepted: {} items", orchestrator.plan().items.len()),
                    )
                    .map_err(|error| error.to_string())?;
                push_event(store, run_id, Some(&item.id), "plan", "plan accepted");
                accepted_plan = true;
                continue;
            }
            let upstream = upstream_results(orchestrator.plan(), &item);
            orchestrator
                .start(&item.id)
                .map_err(|error| error.to_string())?;
            push_event(
                store,
                run_id,
                Some(&item.id),
                "start",
                format!("{} started", agent(item.role).name),
            );
            let item_id = item.id.clone();
            let role = item.role;
            let work = execute(item, upstream);
            workers.push(async move { (item_id, role, work.await) });
        }
        sync_plan(store, run_id, orchestrator);
        if accepted_plan {
            continue;
        }

        let Some((item_id, role, result)) = workers.next().await else {
            return Ok(());
        };
        match result {
            Ok(answer) => {
                orchestrator
                    .complete(&item_id, answer)
                    .map_err(|error| error.to_string())?;
                push_event(
                    store,
                    run_id,
                    Some(&item_id),
                    "done",
                    format!("{} finished", agent(role).name),
                );
            }
            Err(_) if cancelled(store, run_id) => {
                orchestrator
                    .skip(&item_id)
                    .map_err(|error| error.to_string())?;
            }
            Err(error) => {
                push_event(
                    store,
                    run_id,
                    Some(&item_id),
                    "error",
                    format!("{} failed: {error}", agent(role).name),
                );
                orchestrator
                    .fail(&item_id, error)
                    .map_err(|error| error.to_string())?;
            }
        }
    }
}

fn cancel_remaining(orchestrator: &mut Orchestrator) {
    let pending: Vec<String> = orchestrator
        .plan()
        .items
        .iter()
        .filter(|item| !item.status.is_terminal())
        .map(|item| item.id.clone())
        .collect();
    for id in pending {
        let _ = orchestrator.skip(&id);
    }
}

async fn run_item(
    config: &Config,
    store: &OrchestrationStore,
    run_id: &str,
    request: &CreateOrchestration,
    dir: &Path,
    item: &WorkItem,
    upstream: &str,
) -> Result<String, String> {
    let spec = agent(item.role);
    let writable = spec.write_access && request.apply;
    let access = if writable {
        Access::ReadWrite
    } else {
        Access::ReadOnly
    };
    let target = provider::resolve(
        config,
        request.model.as_deref(),
        task_kind(item.role),
        writable,
    )?;
    let provider = OpenAiProvider::new(&target)?;

    let cancel = store
        .lock()
        .ok()
        .and_then(|guard| guard.get(run_id).map(|record| record.cancel.clone()))
        .unwrap_or_default();
    let sink = Arc::new(WorkerSink {
        store: store.clone(),
        run_id: run_id.to_string(),
        item: item.id.clone(),
    });
    let host = LocalHost::new(
        dir.to_path_buf(),
        config.data_dir.clone(),
        access,
        sink.clone(),
        cancel,
    );
    let mut executor = ItemExecutor {
        ctx: ToolContext {
            host: &host,
            checkpoint: None,
            tool_calls: 0,
            writes: 0,
            ran_command: false,
        },
    };

    let mut run_request = RunRequest::new(
        worker_system(spec, access),
        worker_user(request, item, upstream),
    );
    run_request.tools = role_tools(item.role, access);
    run_request.max_turns = request.max_turns.unwrap_or(8).clamp(1, 30);
    run_request.timeout_ms = request
        .timeout_ms
        .unwrap_or(300_000)
        .clamp(10_000, 3_600_000);

    let outcome = haru_runtime::run(&provider, &mut executor, sink.as_ref(), run_request).await?;
    if outcome.cancelled {
        return Err("cancelled".to_string());
    }
    if outcome.answer.trim().is_empty() {
        return Err("worker returned an empty result".to_string());
    }
    Ok(outcome.answer)
}

async fn synthesize(
    config: &Config,
    store: &OrchestrationStore,
    run_id: &str,
    request: &CreateOrchestration,
    plan: &OrchestrationPlan,
) -> Result<String, String> {
    let target = provider::resolve(
        config,
        request.model.as_deref(),
        TaskKind::Orchestrator,
        false,
    )?;
    let provider = OpenAiProvider::new(&target)?;
    let sink = WorkerSink {
        store: store.clone(),
        run_id: run_id.to_string(),
        item: "vanta-report".to_string(),
    };
    let mut executor = NoTools;

    let mut user = format!("## Goal\n{}\n\n## Worker results\n", plan.goal.trim());
    for item in &plan.items {
        user.push_str(&format!(
            "### {} ({}) - {:?}\n{}\n\n",
            agent(item.role).name,
            item.id,
            item.status,
            item.result.as_deref().unwrap_or("(no result)")
        ));
    }
    user.push_str(
        "Write the final report for the user. Use ## Summary, ## What changed, ## Verification and ## Open questions when they apply. State failures plainly. Do not invent commands, tests or files that are not in the worker results.",
    );

    let mut run_request = RunRequest::new(
        "You are Vanta, HARU's lead agent. You planned the work, the specialists executed it, and now you report once to the user. Be concise and factual.",
        user,
    );
    run_request.json_fallback = false;
    let outcome = haru_runtime::run(&provider, &mut executor, &sink, run_request).await?;
    if outcome.answer.trim().is_empty() {
        return Err("empty report".to_string());
    }
    Ok(outcome.answer)
}

fn fallback_report(plan: &OrchestrationPlan) -> String {
    let mut out = format!("# {}\n\n", plan.goal);
    for item in &plan.items {
        out.push_str(&format!(
            "## {} ({})\n{}\n\n",
            agent(item.role).name,
            item.id,
            item.result.as_deref().unwrap_or("(no result)")
        ));
    }
    out
}

fn upstream_results(plan: &OrchestrationPlan, item: &WorkItem) -> String {
    item.depends_on
        .iter()
        .filter_map(|dependency| {
            plan.items
                .iter()
                .find(|candidate| &candidate.id == dependency)
        })
        .map(|dependency| {
            format!(
                "### {} ({})\n{}",
                agent(dependency.role).name,
                dependency.id,
                dependency.result.as_deref().unwrap_or("(no result)")
            )
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

fn worker_system(spec: &'static AgentSpec, access: Access) -> String {
    let rules = match access {
        Access::ReadOnly => {
            "This worker is READ-ONLY: write_file, apply_patch and run_command are disabled. Produce an analysis or a proposed change; never claim you edited a file."
        }
        Access::ReadWrite => {
            "Writes and commands are enabled. A git checkpoint is created before the first write. Keep the change scoped to your task and verify it with a real command."
        }
    };
    format!(
        "You are {}, the {} on HARU's agent team. Your mandate: {}\n\n{rules}\n\nWork only on the task you are given. Inspect before you change. Use tools for evidence and never claim a command or test passed unless you ran it. When you are done, reply with a concise result: what you found or changed, and how it was verified. Do not plan work for other agents.",
        spec.name, spec.title, spec.mandate
    )
}

fn worker_user(request: &CreateOrchestration, item: &WorkItem, upstream: &str) -> String {
    let mut user = format!(
        "## Overall goal\n{}\n\n## Your task\n{}\n",
        request.goal.trim(),
        item.goal
    );
    if !upstream.trim().is_empty() {
        user.push_str("\n## Completed upstream work\n");
        user.push_str(upstream);
        user.push('\n');
    }
    if item.role == AgentRole::Echo {
        user.push_str("\nWrite the documentation result directly. Do not edit unrelated files.\n");
    }
    user
}

fn task_kind(role: AgentRole) -> TaskKind {
    match role {
        AgentRole::Vanta | AgentRole::Rune => TaskKind::Orchestrator,
        AgentRole::Byte | AgentRole::Patch | AgentRole::Tick | AgentRole::Flux => TaskKind::Coding,
        AgentRole::Mochi => TaskKind::Design,
        AgentRole::Sentry => TaskKind::Security,
        AgentRole::Orbit => TaskKind::Search,
        AgentRole::Echo => TaskKind::Documentation,
        AgentRole::Dock => TaskKind::DevOps,
        AgentRole::Pip => TaskKind::General,
    }
}

fn role_tools(role: AgentRole, access: Access) -> Vec<Value> {
    let allowed = role_tool_names(role);
    let schemas = tools::schemas(access);
    let filtered: Vec<Value> = schemas
        .into_iter()
        .filter(|schema| {
            schema
                .pointer("/function/name")
                .and_then(Value::as_str)
                .map(|name| allowed.contains(&name))
                .unwrap_or(false)
        })
        .collect();
    if filtered.is_empty() {
        tools::schemas(access)
    } else {
        filtered
    }
}

fn role_tool_names(role: AgentRole) -> Vec<&'static str> {
    match role {
        AgentRole::Vanta | AgentRole::Rune | AgentRole::Pip => vec![
            "list_files",
            "read_file",
            "grep",
            "repo_map",
            "git_status",
            "git_diff",
        ],
        AgentRole::Sentry => vec![
            "list_files",
            "read_file",
            "grep",
            "repo_map",
            "git_status",
            "git_diff",
        ],
        AgentRole::Orbit => vec!["list_files", "read_file", "grep", "search_web", "web_fetch"],
        AgentRole::Echo => vec!["list_files", "read_file", "grep", "write_file"],
        AgentRole::Mochi => vec![
            "list_files",
            "read_file",
            "grep",
            "write_file",
            "apply_patch",
            "run_command",
        ],
        AgentRole::Byte
        | AgentRole::Patch
        | AgentRole::Tick
        | AgentRole::Flux
        | AgentRole::Dock => vec![
            "list_files",
            "read_file",
            "grep",
            "repo_map",
            "git_status",
            "git_diff",
            "write_file",
            "apply_patch",
            "run_command",
        ],
    }
}

struct ItemExecutor<'a> {
    ctx: ToolContext<'a>,
}

#[async_trait]
impl ToolExecutor for ItemExecutor<'_> {
    async fn execute(&mut self, name: &str, args: &Value) -> Result<String, String> {
        // The runtime's JSON fallback can arrive after cancellation while a
        // provider reply is in flight.
        if self.cancelled() {
            return Err("cancelled".to_string());
        }
        Ok(tools::execute(&mut self.ctx, name, args).await)
    }

    fn cancelled(&self) -> bool {
        self.ctx.host.cancelled()
    }

    fn snapshot(&self) -> ExecutorSnapshot {
        ExecutorSnapshot {
            tool_calls: self.ctx.tool_calls,
            writes: self.ctx.writes,
            checkpoint: self.ctx.checkpoint.as_ref().map(|cp| cp.id.clone()),
            checkpoint_short: self.ctx.checkpoint.as_ref().map(|cp| cp.short.clone()),
        }
    }
}

/// Report synthesis must not touch the tree.
struct NoTools;

#[async_trait]
impl ToolExecutor for NoTools {
    async fn execute(&mut self, _name: &str, _args: &Value) -> Result<String, String> {
        Err("this report step has no tools".to_string())
    }
}

/// Worker progress goes to the orchestration event log; the same sink is also
/// the host sink so checkpoints and verification messages land there too.
struct WorkerSink {
    store: OrchestrationStore,
    run_id: String,
    item: String,
}

impl HostSink for WorkerSink {
    fn emit(&self, kind: &str, message: &str) {
        push_event(&self.store, &self.run_id, Some(&self.item), kind, message);
    }
}

impl EventSink for WorkerSink {
    fn event(&self, event: RunEvent<'_>) {
        match event {
            RunEvent::Turn { turn } => {
                push_event(
                    &self.store,
                    &self.run_id,
                    Some(&self.item),
                    "turn",
                    format!("turn {turn}"),
                );
            }
            RunEvent::Tool { name, ok, .. } => {
                push_event(
                    &self.store,
                    &self.run_id,
                    Some(&self.item),
                    "tool",
                    format!("{name} {}", if ok { "ok" } else { "error" }),
                );
            }
            RunEvent::EmptyReply { .. } => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_completed_worker_unblocks_its_dependents_immediately() {
        let mut plan = OrchestrationPlan::new(
            "test scheduling",
            PlanKind::General,
            vec![
                WorkItem::new("slow", AgentRole::Pip, "slow branch", [] as [&str; 0]),
                WorkItem::new("fast", AgentRole::Rune, "fast branch", [] as [&str; 0]),
                WorkItem::new("follow-up", AgentRole::Pip, "use fast result", ["fast"]),
            ],
        );
        plan.max_parallel = 2;
        let mut orchestrator = Orchestrator::new(plan).unwrap();
        let store = OrchestrationStore::default();
        let (release_slow, wait_for_follow_up) = tokio::sync::oneshot::channel();
        let release_slow = Mutex::new(Some(release_slow));
        let wait_for_follow_up = Mutex::new(Some(wait_for_follow_up));

        tokio::time::timeout(
            std::time::Duration::from_secs(2),
            run_workers(
                &store,
                "scheduler-test",
                &mut orchestrator,
                |item, upstream| {
                    let release_slow = &release_slow;
                    let wait_for_follow_up = &wait_for_follow_up;
                    async move {
                        match item.id.as_str() {
                            "slow" => {
                                let wait = wait_for_follow_up.lock().unwrap().take().unwrap();
                                wait.await.unwrap();
                            }
                            "follow-up" => {
                                assert!(upstream.contains("fast finished"));
                                release_slow
                                    .lock()
                                    .unwrap()
                                    .take()
                                    .unwrap()
                                    .send(())
                                    .unwrap();
                            }
                            _ => {}
                        }
                        Ok(format!("{} finished", item.id))
                    }
                },
            ),
        )
        .await
        .expect("the follow-up should start before the slow sibling finishes")
        .unwrap();

        assert_eq!(orchestrator.summary().done, 3);
    }

    #[tokio::test]
    async fn cancellation_drains_workers_without_dispatching_more() {
        let mut plan = OrchestrationPlan::new(
            "test cancellation",
            PlanKind::General,
            vec![
                WorkItem::new(
                    "active",
                    AgentRole::Pip,
                    "wait for cancellation",
                    [] as [&str; 0],
                ),
                WorkItem::new(
                    "finishing",
                    AgentRole::Rune,
                    "finish during cancellation",
                    [] as [&str; 0],
                ),
                WorkItem::new(
                    "queued",
                    AgentRole::Pip,
                    "excess ready work",
                    [] as [&str; 0],
                ),
                WorkItem::new(
                    "dependent",
                    AgentRole::Pip,
                    "use completed work",
                    ["finishing"],
                ),
            ],
        );
        plan.max_parallel = 2;
        let mut orchestrator = Orchestrator::new(plan).unwrap();
        let store = OrchestrationStore::default();
        let view = prepare(
            "cancel-test".to_string(),
            &CreateOrchestration {
                goal: "test cancellation".to_string(),
                kind: None,
                dir: ".".to_string(),
                apply: false,
                max_parallel: Some(2),
                max_turns: None,
                timeout_ms: None,
                model: None,
            },
            Path::new("."),
            PlanKind::General,
        )
        .unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        store.lock().unwrap().insert(
            view.id.clone(),
            OrchestrationRecord {
                view,
                cancel: cancel.clone(),
            },
        );
        let active_started = tokio::sync::Notify::new();
        let release_active = tokio::sync::Notify::new();

        tokio::time::timeout(
            Duration::from_secs(2),
            run_workers(&store, "cancel-test", &mut orchestrator, |item, _| {
                let (active_started, release_active, cancel) =
                    (&active_started, &release_active, &cancel);
                async move {
                    match item.id.as_str() {
                        "active" => {
                            active_started.notify_one();
                            release_active.notified().await;
                            Err("cancelled".to_string())
                        }
                        "finishing" => {
                            active_started.notified().await;
                            cancel.store(true, Ordering::SeqCst);
                            release_active.notify_one();
                            Ok("finished".to_string())
                        }
                        _ => panic!("unexpected dispatch: {}", item.id),
                    }
                }
            }),
        )
        .await
        .expect("cancellation should drain the active workers")
        .unwrap();

        cancel_remaining(&mut orchestrator);
        assert_eq!(
            orchestrator.item("finishing").unwrap().result.as_deref(),
            Some("finished")
        );
        assert_eq!(orchestrator.item("queued").unwrap().attempts, 0);
        assert_eq!(orchestrator.item("dependent").unwrap().attempts, 0);
        let summary = orchestrator.summary();
        assert_eq!(summary.skipped, 3);
        assert_eq!(summary.failed, 0);
    }

    #[test]
    fn every_roster_role_maps_to_a_gateway_task() {
        for spec in haru_orchestrator::roster() {
            let kind = task_kind(spec.role);
            assert!(matches!(
                kind,
                TaskKind::Orchestrator
                    | TaskKind::Coding
                    | TaskKind::Search
                    | TaskKind::Security
                    | TaskKind::Documentation
                    | TaskKind::Testing
                    | TaskKind::DevOps
                    | TaskKind::Design
                    | TaskKind::General
            ));
        }
    }

    #[test]
    fn read_only_roles_never_receive_write_tools() {
        for role in [
            AgentRole::Vanta,
            AgentRole::Pip,
            AgentRole::Sentry,
            AgentRole::Orbit,
            AgentRole::Rune,
        ] {
            let schemas = role_tools(role, Access::ReadOnly);
            let names: Vec<&str> = schemas
                .iter()
                .filter_map(|schema| schema.pointer("/function/name").and_then(Value::as_str))
                .collect();
            assert!(!names.contains(&"write_file"), "{role:?}");
            assert!(!names.contains(&"run_command"), "{role:?}");
            assert!(names.contains(&"read_file"), "{role:?}");
        }
    }

    #[test]
    fn write_roles_receive_write_tools_when_the_host_allows_them() {
        let schemas = role_tools(AgentRole::Byte, Access::ReadWrite);
        let names: Vec<&str> = schemas
            .iter()
            .filter_map(|schema| schema.pointer("/function/name").and_then(Value::as_str))
            .collect();
        assert!(names.contains(&"write_file"));
        assert!(names.contains(&"run_command"));
        let read_only = role_tools(AgentRole::Byte, Access::ReadOnly);
        assert!(read_only.iter().all(|schema| schema
            .pointer("/function/name")
            .and_then(Value::as_str)
            != Some("write_file")));
    }

    #[test]
    fn plan_kind_aliases_are_accepted() {
        assert_eq!(plan_kind(Some("edit")).unwrap(), PlanKind::Feature);
        assert_eq!(plan_kind(Some("bug_fix")).unwrap(), PlanKind::Bug);
        assert_eq!(plan_kind(None).unwrap(), PlanKind::General);
        assert!(plan_kind(Some("unknown")).is_err());
    }

    #[test]
    fn read_only_worker_prompt_forbids_edit_claims() {
        let prompt = worker_system(agent(AgentRole::Byte), Access::ReadOnly);
        assert!(prompt.contains("READ-ONLY"));
        assert!(prompt.contains("never claim you edited a file"));
        let writable = worker_system(agent(AgentRole::Byte), Access::ReadWrite);
        assert!(writable.contains("Writes and commands are enabled"));
    }

    #[test]
    fn prepared_view_has_a_valid_dag() {
        let request = CreateOrchestration {
            goal: "add search".to_string(),
            kind: Some("feature".to_string()),
            dir: ".".to_string(),
            apply: false,
            max_parallel: Some(2),
            max_turns: None,
            timeout_ms: None,
            model: None,
        };
        let view = prepare(
            "orch-1".to_string(),
            &request,
            Path::new("."),
            PlanKind::Feature,
        )
        .unwrap();
        assert_eq!(view.summary.total, 7);
        assert_eq!(view.plan.max_parallel, 2);
        assert_eq!(view.status, "queued");
    }
}
