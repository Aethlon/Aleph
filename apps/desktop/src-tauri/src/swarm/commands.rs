//! Swarm commands — headless sub-agent orchestration + the v2 DAG orchestrator.
//!
//! The DAG orchestrator (`swarm_dag_*`) replaces the old in-memory topology:
//! DAGs are registered in a module-level registry (`DAG_RUNS`) and executed by
//! a detached tokio task that drives `runner::run_sub_agent` stage-by-stage.
//! Progress is published on the event bus (`swarm.dag.*`), and sub-agent runs
//! persist results to the project DB.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use lazy_static::lazy_static;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use crate::event_bus::publish;
use crate::swarm::runner::{run_sub_agent, SubAgentRunOptions};

// --- DAG model ---------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DagTaskSpec {
    pub id: String,
    pub description: String,
    pub kind: Option<String>,
    pub target_files: Option<Vec<String>>,
    pub depends_on: Option<Vec<String>>,
    pub max_turns: Option<u64>,
    pub timeout_ms: Option<u64>,
    pub model: Option<String>,
    /// Delegation depth for the spawned task. Omitted/0 for a DAG launched by
    /// the parent session; a DAG launched by a sub-agent passes its own depth+1
    /// so the runner's depth limit applies across the whole tree.
    #[serde(default)]
    pub depth: Option<u32>,
}

#[derive(Debug, Clone)]
pub struct DagRunState {
    pub dag_id: String,
    pub dir: String,
    pub tasks: Vec<DagTaskSpec>,
    pub started_at_ms: u64,
    pub status: String, // "running" | "completed" | "failed"
    pub results: HashMap<String, serde_json::Value>,
    pub error: Option<String>,
}

// Module-level DAG registry (no tauri managed state).
lazy_static! {
    pub static ref DAG_RUNS: Mutex<HashMap<String, DagRunState>> = Mutex::new(HashMap::new());
}

// --- DAG validation helpers --------------------------------------------------

/// Detect a cycle in `depends_on` edges via DFS coloring. Returns the id of a
/// task involved in a cycle, if any.
fn find_cycle(tasks: &[DagTaskSpec]) -> Option<String> {
    fn dfs<'a>(
        id: &'a str,
        by_id: &HashMap<&'a str, &'a DagTaskSpec>,
        color: &mut HashMap<&'a str, u8>,
    ) -> bool {
        match color.get(id) {
            Some(2) => return false,
            Some(1) => return true,
            _ => {}
        }
        color.insert(id, 1);
        if let Some(task) = by_id.get(id) {
            if let Some(deps) = &task.depends_on {
                for dep in deps {
                    if dfs(dep, by_id, color) {
                        return true;
                    }
                }
            }
        }
        color.insert(id, 2);
        false
    }

    let by_id: HashMap<&str, &DagTaskSpec> = tasks.iter().map(|t| (t.id.as_str(), t)).collect();
    let mut color = HashMap::new();
    for task in tasks {
        if dfs(&task.id, &by_id, &mut color) {
            return Some(task.id.clone());
        }
    }
    None
}

pub fn dag_summary(state: &DagRunState) -> serde_json::Value {
    let completed = state
        .results
        .values()
        .filter(|v| v.get("status").and_then(|s| s.as_str()) == Some("completed"))
        .count();
    let failed = state
        .results
        .values()
        .filter(|v| v.get("status").and_then(|s| s.as_str()) == Some("failed"))
        .count();
    serde_json::json!({
        "dag_id": state.dag_id,
        "status": state.status,
        "started_at_ms": state.started_at_ms,
        "task_count": state.tasks.len(),
        "completed": completed,
        "failed": failed,
        "error": state.error,
        "results": state.results,
    })
}

fn dag_cancelled(dag_id: &str) -> bool {
    DAG_RUNS
        .lock()
        .get(dag_id)
        .map(|r| r.error.as_deref() == Some("cancelled"))
        .unwrap_or(false)
}

// --- DAG commands ------------------------------------------------------------

/// Register a DAG spec (validated: unique ids, deps exist, acyclic). Pending
/// until `swarm_dag_execute` starts it.
#[tauri::command]
pub async fn swarm_dag_define(
    dag_id: String,
    tasks: Vec<DagTaskSpec>,
) -> Result<serde_json::Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let mut ids: HashSet<&str> = HashSet::new();
        for task in &tasks {
            if !ids.insert(&task.id) {
                return Err(format!("Duplicate task id: {}", task.id));
            }
        }
        for task in &tasks {
            if let Some(deps) = &task.depends_on {
                for dep in deps {
                    if !ids.contains(dep.as_str()) {
                        return Err(format!("Task {} depends on unknown task {}", task.id, dep));
                    }
                }
            }
        }
        if let Some(id) = find_cycle(&tasks) {
            return Err(format!("DAG contains a cycle involving task {}", id));
        }

        let task_count = tasks.len();
        DAG_RUNS.lock().insert(
            dag_id.clone(),
            DagRunState {
                dag_id: dag_id.clone(),
                dir: String::new(),
                tasks,
                started_at_ms: chrono::Utc::now().timestamp_millis() as u64,
                status: "pending".to_string(),
                results: HashMap::new(),
                error: None,
            },
        );
        Ok(serde_json::json!({ "dag_id": dag_id, "task_count": task_count }))
    })
    .await
    .map_err(|e| format!("swarm_dag_define join failed: {}", e))?
}

/// Start executing a registered DAG. Returns the dag_id immediately; the run
/// happens on a detached tokio task, streaming progress over
/// `swarm.dag.started` / `swarm.dag.progress` / `swarm.dag.completed` /
/// `swarm.dag.failed` + `background.job.completed`.
///
/// `provider` names the configured provider to run against. Omitted means
/// "whatever the user set up", resolved centrally by
/// `provider_store::resolve_turn`.
#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn swarm_dag_execute(
    app_handle: tauri::AppHandle,
    dir: String,
    dag_id: String,
    parent_session_id: String,
    provider: Option<String>,
    endpoint_url: Option<String>,
    api_key: Option<String>,
    model: Option<String>,
) -> Result<String, String> {
    {
        let runs = DAG_RUNS.lock();
        let run = runs
            .get(&dag_id)
            .ok_or_else(|| format!("DAG {} not found", dag_id))?;
        if run.status == "running" {
            return Err(format!("DAG {} is already running", dag_id));
        }
    }
    {
        let mut runs = DAG_RUNS.lock();
        if let Some(run) = runs.get_mut(&dag_id) {
            run.status = "running".to_string();
            run.dir = dir.clone();
            run.error = None;
            run.results.clear();
            let summary = dag_summary(run);
            crate::world::track_dag_upsert(crate::world::WorldDag {
                dag_id: run.dag_id.clone(),
                dir: run.dir.clone(),
                status: run.status.clone(),
                task_count: summary["task_count"].as_u64().unwrap_or(0) as usize,
                completed: summary["completed"].as_u64().unwrap_or(0) as usize,
                failed: summary["failed"].as_u64().unwrap_or(0) as usize,
                started_at_ms: run.started_at_ms,
                error: run.error.clone(),
            });
        }
    }

    let app = app_handle.clone();
    let dag_id_ret = dag_id.clone();
    tokio::spawn(async move {
        execute_dag(
            app,
            dir,
            dag_id,
            parent_session_id,
            provider,
            endpoint_url,
            api_key,
            model,
        )
        .await;
    });

    Ok(dag_id_ret)
}

/// Stage-loop executor. Runs each topological stage's ready batch concurrently
/// (max 5 at once), polls each sub-agent to completion, and records results.
/// A failed task marks the run failed but only blocks stages that depend on it.
#[allow(clippy::too_many_arguments)]
async fn execute_dag(
    app_handle: tauri::AppHandle,
    dir: String,
    dag_id: String,
    parent_session_id: String,
    provider: Option<String>,
    endpoint_url: Option<String>,
    api_key: Option<String>,
    model: Option<String>,
) {
    let (tasks, started_at_ms) = {
        let runs = DAG_RUNS.lock();
        match runs.get(&dag_id) {
            Some(run) => (run.tasks.clone(), run.started_at_ms),
            None => return,
        }
    };

    publish(
        "swarm.dag.started",
        serde_json::json!({
            "dag_id": dag_id,
            "status": "running",
            "stage": 0,
            "task_count": tasks.len(),
            "started_at_ms": started_at_ms,
        }),
    );

    let mut results: HashMap<String, serde_json::Value> = HashMap::new();
    let mut started_ids: HashSet<String> = HashSet::new();
    let mut stage: u32 = 0;

    // One cancellation signal for the whole DAG. Every task spawned below holds
    // a receiver, so cancelling the DAG reaches work already in flight instead of
    // only stopping the scheduler. Each task is awaited to a terminal state
    // before its stage ends, so by the time this function returns the sender has
    // no readers left; dropping it is inert rather than a signal.
    let (cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
    let cancel_rx = std::sync::Arc::new(cancel_rx);

    loop {
        if dag_cancelled(&dag_id) {
            // Trip the signal before leaving so sub-agents already running
            // stop at their next turn boundary instead of finishing untracked.
            let _ = cancel_tx.send(true);
            return;
        }

        // Ready: not started, all dependencies have a recorded outcome.
        let ready: Vec<&DagTaskSpec> = tasks
            .iter()
            .filter(|t| {
                !started_ids.contains(&t.id)
                    && t.depends_on
                        .as_ref()
                        .is_none_or(|deps| deps.iter().all(|d| results.contains_key(d)))
            })
            .collect();

        if ready.is_empty() {
            break;
        }

        let failed_dep = |t: &DagTaskSpec| {
            t.depends_on.as_ref().is_some_and(|deps| {
                deps.iter().any(|d| {
                    results
                        .get(d)
                        .and_then(|v| v.get("status"))
                        .and_then(|s| s.as_str())
                        == Some("failed")
                })
            })
        };

        // Blocked tasks are recorded as failed (their dependency failed).
        let blocked_ids: Vec<String> = ready
            .iter()
            .filter(|t| failed_dep(t))
            .map(|t| t.id.clone())
            .collect();
        for id in blocked_ids {
            started_ids.insert(id.clone());
            let error = format!("Skipped: dependency failed for task {}", id);
            let result = serde_json::json!({
                "status": "failed",
                "success": false,
                "error": error,
                "skipped": true,
            });
            results.insert(id.clone(), result.clone());
            {
                let mut runs = DAG_RUNS.lock();
                if let Some(run) = runs.get_mut(&dag_id) {
                    run.status = "failed".to_string();
                    run.error = Some(error.clone());
                    run.results.insert(id.clone(), result.clone());
                }
            }
            publish(
                "swarm.dag.progress",
                serde_json::json!({
                    "dag_id": dag_id,
                    "stage": stage,
                    "task_id": id,
                    "status": "failed",
                    "error": error,
                }),
            );
        }

        let runnable: Vec<&DagTaskSpec> = ready
            .iter()
            .filter(|t| !started_ids.contains(&t.id))
            .copied()
            .collect();
        if runnable.is_empty() {
            continue;
        }

        // Run the stage in batches of max 5 concurrently.
        for batch in runnable.chunks(5) {
            if dag_cancelled(&dag_id) {
                let _ = cancel_tx.send(true);
                return;
            }
            for t in batch {
                started_ids.insert(t.id.clone());
                publish(
                    "swarm.dag.progress",
                    serde_json::json!({
                        "dag_id": dag_id,
                        "stage": stage,
                        "task_id": t.id,
                        "status": "started",
                    }),
                );
            }

            let mut handles = Vec::new();
            for t in batch {
                let app = app_handle.clone();
                let run_dir = dir.clone();
                let session = parent_session_id.clone();
                let goal = t.description.clone();
                let kind = t.kind.clone().unwrap_or_else(|| "research".to_string());
                let target_files = t.target_files.clone().unwrap_or_default();
                let options = SubAgentRunOptions {
                    provider: provider.clone(),
                    endpoint_url: endpoint_url.clone(),
                    api_key: api_key.clone(),
                    model: t.model.clone().or_else(|| model.clone()),
                    max_turns: t.max_turns,
                    timeout_ms: t.timeout_ms,
                    temperature: None,
                    depth: t.depth.unwrap_or(0),
                    worktree: None,
                    cancel: Some(cancel_rx.as_ref().clone()),
                };
                let task_id = t.id.clone();
                let task_cancel = cancel_rx.as_ref().clone();
                let handle = tokio::spawn(async move {
                    match run_sub_agent(
                        app.clone(),
                        run_dir.clone(),
                        session,
                        goal,
                        kind,
                        target_files,
                        options,
                        None,
                    )
                    .await
                    {
                        Ok(sub_id) => {
                            let result =
                                poll_sub_agent(&app, &run_dir, &sub_id, &task_cancel).await;
                            (task_id, Some(sub_id), result)
                        }
                        Err(e) => (
                            task_id,
                            None,
                            serde_json::json!({
                                "status": "failed",
                                "success": false,
                                "error": e,
                            }),
                        ),
                    }
                });
                handles.push(handle);
            }

            for handle in handles {
                match handle.await {
                    Ok((task_id, sub_id, result)) => {
                        let status = result
                            .get("status")
                            .and_then(|s| s.as_str())
                            .unwrap_or("failed");
                        results.insert(task_id.clone(), result.clone());
                        {
                            let mut runs = DAG_RUNS.lock();
                            if let Some(run) = runs.get_mut(&dag_id) {
                                run.results.insert(task_id.clone(), result.clone());
                                if status == "failed" && run.status != "failed" {
                                    run.status = "failed".to_string();
                                    run.error = result
                                        .get("error")
                                        .and_then(|e| e.as_str())
                                        .map(|s| s.to_string());
                                }
                            }
                        }
                        publish(
                            "swarm.dag.progress",
                            serde_json::json!({
                                "dag_id": dag_id,
                                "stage": stage,
                                "task_id": task_id,
                                "status": status,
                                "sub_agent_id": sub_id,
                            }),
                        );
                    }
                    Err(e) => {
                        let error = format!("Task join error: {}", e);
                        {
                            let mut runs = DAG_RUNS.lock();
                            if let Some(run) = runs.get_mut(&dag_id) {
                                run.status = "failed".to_string();
                                run.error = Some(error);
                            }
                        }
                    }
                }
            }
            stage += 1;
        }
    }

    let completed = results
        .values()
        .filter(|v| v.get("status").and_then(|s| s.as_str()) == Some("completed"))
        .count();
    let failed = results
        .values()
        .filter(|v| v.get("status").and_then(|s| s.as_str()) == Some("failed"))
        .count();

    let final_status = if failed > 0 { "failed" } else { "completed" };
    {
        let mut runs = DAG_RUNS.lock();
        if let Some(run) = runs.get_mut(&dag_id) {
            if run.error.as_deref() != Some("cancelled") {
                run.status = final_status.to_string();
                run.error = if final_status == "failed" {
                    run.error
                        .clone()
                        .or_else(|| Some("one or more tasks failed".to_string()))
                } else {
                    None
                };
            }
            run.results = results;
        }
    }

    publish(
        "background.job.completed",
        serde_json::json!({
            "dag_id": dag_id,
            "task_count": tasks.len(),
            "completed": completed,
            "failed": failed,
        }),
    );

    if failed > 0 {
        publish(
            "swarm.dag.failed",
            serde_json::json!({
                "dag_id": dag_id,
                "status": "failed",
                "task_count": tasks.len(),
                "completed": completed,
                "failed": failed,
            }),
        );
        crate::world::track_dag_update(&dag_id, "failed", Some(format!("{failed} task(s) failed")));
    } else {
        publish(
            "swarm.dag.completed",
            serde_json::json!({
                "dag_id": dag_id,
                "status": "completed",
                "task_count": tasks.len(),
                "completed": completed,
                "failed": 0,
            }),
        );
        crate::world::track_dag_update(&dag_id, "completed", None);
    }

    // The UI polls `swarm_dag_status` after the terminal event, so a finished run
    // has to outlive that poll - but not the process. Without eviction this map
    // was a permanent leak proportional to how many DAGs a session ever ran.
    prune_finished_dags();
}

/// Drop finished runs, keeping the most recent [`DAG_RETENTION`] so a late
/// `swarm_dag_status`/`swarm_dag_list` still resolves.
const DAG_RETENTION: usize = 32;

/// Evict terminal [`DagRunState`]s beyond the newest [`DAG_RETENTION`].
///
/// Only runs whose status is no longer `"running"` are eligible: evicting a live
/// one would make its own scheduler loop lose its state on the next lock.
fn prune_finished_dags() {
    let mut runs = DAG_RUNS.lock();

    let mut finished: Vec<(u64, String)> = runs
        .values()
        .filter(|r| r.status != "running")
        .map(|r| (r.started_at_ms, r.dag_id.clone()))
        .collect();

    if finished.len() <= DAG_RETENTION {
        return;
    }

    // Newest first, so the tail beyond the retention count is what gets dropped.
    finished.sort_by_key(|(started_at_ms, _)| std::cmp::Reverse(*started_at_ms));
    for (_, dag_id) in finished.into_iter().skip(DAG_RETENTION) {
        runs.remove(&dag_id);
    }
}

/// Poll `load_task` until the sub-agent reaches Completed/Failed (800ms
/// interval, ~10 min cap) and build the result JSON recorded in the DAG state.
///
/// `cancel` lets the DAG scheduler stop waiting: once the sub-agent has been
/// signalled it stops at its next turn boundary, and a 10-minute poll for a task
/// that is already winding down would stall the whole cancellation.
async fn poll_sub_agent(
    app_handle: &tauri::AppHandle,
    dir: &str,
    sub_id: &str,
    cancel: &tokio::sync::watch::Receiver<bool>,
) -> serde_json::Value {
    let deadline = Instant::now() + Duration::from_secs(600);
    loop {
        if let Ok(Some(task)) = crate::swarm::sub_agent::load_task(app_handle, dir, sub_id) {
            match &task.status {
                crate::swarm::sub_agent::SubAgentStatus::Completed { .. } => {
                    let r =
                        task.result
                            .clone()
                            .unwrap_or(crate::swarm::sub_agent::SubAgentResult {
                                success: true,
                                output: String::new(),
                                summary: String::new(),
                                findings: Vec::new(),
                                modified_files: Vec::new(),
                                turns_used: task.turns_used,
                                time_ms: 0,
                                tokens_used: 0,
                                error: None,
                            });
                    return serde_json::json!({
                        "status": "completed",
                        "success": true,
                        "sub_agent_id": sub_id,
                        "summary": r.summary,
                        "output": r.output,
                        "findings": r.findings,
                        "modified_files": r.modified_files,
                        "turns_used": r.turns_used,
                        "time_ms": r.time_ms,
                        "tokens_used": r.tokens_used,
                        "completed_at_ms": task.completed_at_ms,
                    });
                }
                crate::swarm::sub_agent::SubAgentStatus::Failed { error } => {
                    return serde_json::json!({
                        "status": "failed",
                        "success": false,
                        "sub_agent_id": sub_id,
                        "error": error,
                        "turns_used": task.turns_used,
                        "completed_at_ms": task.completed_at_ms,
                    });
                }
                _ => {}
            }
        }
        if *cancel.borrow() {
            return serde_json::json!({
                "status": "cancelled",
                "success": false,
                "sub_agent_id": sub_id,
                "error": "Cancelled".to_string(),
            });
        }
        if Instant::now() > deadline {
            return serde_json::json!({
                "status": "failed",
                "success": false,
                "sub_agent_id": sub_id,
                "error": format!("Timed out waiting for sub-agent {}", sub_id),
            });
        }
        tokio::time::sleep(Duration::from_millis(800)).await;
    }
}

/// Snapshot a DAG run: status, counts and per-task results.
#[tauri::command]
pub async fn swarm_dag_status(dag_id: String) -> Result<Option<serde_json::Value>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let runs = DAG_RUNS.lock();
        Ok(runs.get(&dag_id).map(dag_summary))
    })
    .await
    .map_err(|e| format!("swarm_dag_status join failed: {}", e))?
}

/// List all known DAG runs, newest first.
#[tauri::command]
pub async fn swarm_dag_list() -> Result<Vec<serde_json::Value>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let runs = DAG_RUNS.lock();
        let mut list: Vec<&DagRunState> = runs.values().collect();
        list.sort_by_key(|b| std::cmp::Reverse(b.started_at_ms));
        Ok(list.into_iter().map(dag_summary).collect())
    })
    .await
    .map_err(|e| format!("swarm_dag_list join failed: {}", e))?
}

/// Cancel a DAG run: marks it failed with error "cancelled". Already-spawned
/// sub-agents continue in the background but are no longer tracked.
#[tauri::command]
pub async fn swarm_dag_cancel(dag_id: String) -> Result<serde_json::Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let mut runs = DAG_RUNS.lock();
        let run = runs
            .get_mut(&dag_id)
            .ok_or_else(|| format!("DAG {} not found", dag_id))?;
        run.status = "failed".to_string();
        run.error = Some("cancelled".to_string());
        Ok(serde_json::json!({
            "dag_id": dag_id,
            "status": run.status,
            "cancelled": true,
        }))
    })
    .await
    .map_err(|e| format!("swarm_dag_cancel join failed: {}", e))?
}

// â”€â”€â”€ Single sub-agent orchestration (kept from v1) â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€

/// Build (and cache) the context bundle a sub-agent would receive. Uses the
/// persisted repo snapshot + project memory — no file re-reading.
#[tauri::command]
pub async fn swarm_build_sub_agent_context(
    app_handle: tauri::AppHandle,
    dir: String,
    parent_session_id: String,
    goal: String,
    kind: Option<String>,
    target_files: Option<Vec<String>>,
) -> Result<serde_json::Value, String> {
    let kind = kind.unwrap_or_else(|| "research".to_string());
    let target_files = target_files.unwrap_or_default();
    let sub_id = format!("sub-agent-{}", uuid::Uuid::new_v4());
    let bundle = crate::swarm::context::build_sub_agent_context_budgeted(
        &app_handle,
        &dir,
        &sub_id,
        &kind,
        &goal,
        &target_files,
        crate::agent::compaction::DEFAULT_SECTION_BUDGET_TOKENS,
    )
    .await?;
    Ok(serde_json::json!({
        "sub_agent_id": sub_id,
        "parent_session_id": parent_session_id,
        "kind": kind,
        "goal": goal,
        "target_files": target_files,
        "context_bundle": bundle,
        "prompt_block": bundle.to_prompt_block(),
    }))
}

/// Full headless sub-agent run: context bundle â†’ LLM turns â†’ tool execution â†’
/// memory commit. Returns immediately; progress streams over
/// `agent-stream:subagent_progress` / `session.subagent.*` and the result is
/// persisted to the project DB.
#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn swarm_run_sub_agent(
    app_handle: tauri::AppHandle,
    dir: String,
    parent_session_id: String,
    goal: String,
    kind: Option<String>,
    target_files: Option<Vec<String>>,
    provider: Option<String>,
    endpoint_url: Option<String>,
    api_key: Option<String>,
    model: Option<String>,
    max_turns: Option<u64>,
    timeout_ms: Option<u64>,
    temperature: Option<f64>,
    build_context: Option<bool>,
    // Delegation depth; 0 when omitted. Refused above
    // `swarm::runner::MAX_SUB_AGENT_DEPTH`.
    depth: Option<u32>,
) -> Result<serde_json::Value, String> {
    let kind = kind.unwrap_or_else(|| "research".to_string());
    let target_files = target_files.unwrap_or_default();
    let options = SubAgentRunOptions {
        provider,
        endpoint_url,
        api_key,
        model,
        max_turns,
        timeout_ms,
        temperature,
        depth: depth.unwrap_or(0),
        worktree: None,
        cancel: None,
    };

    // Build the context bundle so the caller gets it back immediately
    // (repo snapshot is cached, so this is cheap).
    let prebuilt = if build_context.unwrap_or(true) {
        let sub_id = format!("sub-agent-{}", uuid::Uuid::new_v4());
        Some(
            crate::swarm::context::build_sub_agent_context_budgeted(
                &app_handle,
                &dir,
                &sub_id,
                &kind,
                &goal,
                &target_files,
                crate::agent::compaction::DEFAULT_SECTION_BUDGET_TOKENS,
            )
            .await?,
        )
    } else {
        None
    };

    let sub_id = crate::swarm::runner::run_sub_agent(
        app_handle.clone(),
        dir.clone(),
        parent_session_id.clone(),
        goal.clone(),
        kind.clone(),
        target_files.clone(),
        options,
        prebuilt,
    )
    .await?;

    Ok(serde_json::json!({
        "sub_agent_id": sub_id,
        "parent_session_id": parent_session_id,
        "goal": goal,
        "kind": kind,
        "target_files": target_files,
        "status": "Running",
        "dir": dir,
    }))
}

/// Pause a live sub-agent at its next cooperative checkpoint.
///
/// Returns `false` when the id is not a live worker (already finished, never
/// started, or unknown) — the registry predicate is the source of truth, so a
/// caller can distinguish "paused" from "nothing to pause" instead of assuming
/// success.
#[tauri::command]
pub async fn swarm_pause_sub_agent(sub_agent_id: String) -> Result<bool, String> {
    Ok(crate::swarm::runner::pause_sub_agent(&sub_agent_id))
}

/// Resume a paused sub-agent. `false` when the id is not a live worker.
#[tauri::command]
pub async fn swarm_resume_sub_agent(sub_agent_id: String) -> Result<bool, String> {
    Ok(crate::swarm::runner::resume_sub_agent(&sub_agent_id))
}

/// Cancel a live sub-agent: it stops at its next safe boundary and the task row
/// is settled as `Failed { error: "cancelled" }` with the partial result
/// preserved. `false` when the id is not a live worker.
#[tauri::command]
pub async fn swarm_cancel_sub_agent(sub_agent_id: String) -> Result<bool, String> {
    Ok(crate::swarm::runner::cancel_sub_agent(&sub_agent_id))
}

/// Queue a steering update for a live sub-agent. The worker drains it at its
/// next safe boundary (before the next model request) and never mid-tool.
#[tauri::command]
pub async fn swarm_steer_sub_agent(
    sub_agent_id: String,
    message: String,
) -> Result<crate::swarm::runner::SteerReceipt, String> {
    crate::swarm::runner::steer_sub_agent(&sub_agent_id, &message)
        .map_err(|error| format!("{}: {error}", error.code()))
}

/// Single LLM turn for a sub-agent (non-streaming, provider-agnostic). Lets a
/// frontend-managed loop delegate its LLM calls to the backend.
#[tauri::command]
pub async fn swarm_llm_turn(
    prompt: String,
    system_prompt: String,
    history: Vec<serde_json::Value>,
    endpoint_url: Option<String>,
    api_key: Option<String>,
    model: Option<String>,
    temperature: Option<f64>,
) -> Result<crate::swarm::llm::TurnResult, String> {
    let cfg = crate::config::load();
    let (url, key, mdl) = if let Some(url) = endpoint_url {
        (
            url,
            api_key,
            model.unwrap_or_else(|| "deepseek-chat".to_string()),
        )
    } else {
        let provider = cfg.ai_provider.as_deref().unwrap_or("openai");
        let key = match provider {
            "deepseek" => cfg.deepseek_api_key.clone(),
            "anthropic" => cfg.anthropic_api_key.clone(),
            "gemini" => cfg.gemini_api_key.clone(),
            _ => cfg.openai_api_key.clone(),
        };
        let url = match provider {
            "deepseek" => "https://api.deepseek.com/chat/completions".to_string(),
            "anthropic" => "https://api.anthropic.com/v1/messages".to_string(),
            "opencode" => "https://api.opencode.ai/chat/completions".to_string(),
            _ => cfg
                .custom_base_url
                .clone()
                .map(|b| {
                    if b.ends_with("/chat/completions") {
                        b
                    } else {
                        format!("{}/chat/completions", b.trim_end_matches('/'))
                    }
                })
                .unwrap_or_else(|| "https://api.openai.com/v1/chat/completions".to_string()),
        };
        (
            url,
            key,
            model.or(cfg.custom_model).unwrap_or_else(|| {
                crate::provider_models::preset(provider)
                    .map(|p| p.default_model.to_string())
                    .filter(|m| !m.is_empty())
                    .unwrap_or_else(|| "deepseek-chat".to_string())
            }),
        )
    };

    crate::swarm::llm::haru_turn_call(crate::swarm::llm::TurnCallArgs {
        endpoint_url: url,
        api_key: key,
        model: mdl,
        prompt,
        system_prompt,
        history,
        max_tokens: None,
        temperature,
        thinking: None,
        provider: None,
        tools: None,
        stream_hooks: None,
        session_id: None,
        images: Vec::new(),
    })
    .await
}

/// Fetch a persisted sub-agent task (with result) by id.
#[tauri::command]
pub async fn swarm_get_sub_agent_task(
    app_handle: tauri::AppHandle,
    dir: String,
    sub_agent_id: String,
) -> Result<Option<crate::swarm::sub_agent::SubAgentTask>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        crate::swarm::sub_agent::load_task(&app_handle, &dir, &sub_agent_id)
    })
    .await
    .map_err(|e| format!("swarm_get_sub_agent_task join failed: {}", e))?
}

/// Fetch just the result of a completed sub-agent run.
#[tauri::command]
pub async fn swarm_get_sub_agent_result(
    app_handle: tauri::AppHandle,
    dir: String,
    sub_agent_id: String,
) -> Result<Option<crate::swarm::sub_agent::SubAgentResult>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        crate::swarm::runner::get_result(&app_handle, &dir, &sub_agent_id)
    })
    .await
    .map_err(|e| format!("swarm_get_sub_agent_result join failed: {}", e))?
}

/// Read a worker's persisted `chat.turn` rows, oldest first, attaching `seq`
/// like `harness_history` does so the UI can order turns deterministically.
fn read_sub_agent_transcript(
    conn: &rusqlite::Connection,
    sub_agent_id: &str,
) -> Result<Vec<serde_json::Value>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT seq, payload FROM agent_events
             WHERE session_id = ?1 AND kind = 'chat.turn' ORDER BY rowid ASC",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(rusqlite::params![sub_agent_id], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for row in rows {
        let (seq, raw) = row.map_err(|e| e.to_string())?;
        if let Ok(mut value) = serde_json::from_str::<serde_json::Value>(&raw) {
            if let Some(object) = value.as_object_mut() {
                object.insert("seq".to_string(), serde_json::json!(seq));
            }
            out.push(value);
        }
    }
    Ok(out)
}

/// Fetch the persisted chat transcript (user goal, steers, assistant turns and
/// tool calls/results) of one sub-agent worker.
#[tauri::command]
pub async fn swarm_get_sub_agent_transcript(
    app_handle: tauri::AppHandle,
    dir: String,
    sub_agent_id: String,
) -> Result<Vec<serde_json::Value>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let conn = crate::db::get_db_connection(&app_handle, &dir)?;
        read_sub_agent_transcript(&conn, &sub_agent_id)
    })
    .await
    .map_err(|e| format!("swarm_get_sub_agent_transcript join failed: {}", e))?
}

/// List persisted sub-agent tasks, optionally filtered by parent session.
#[tauri::command]
pub async fn swarm_list_sub_agent_tasks(
    app_handle: tauri::AppHandle,
    dir: String,
    parent_session_id: Option<String>,
) -> Result<Vec<crate::swarm::sub_agent::SubAgentTask>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        crate::swarm::sub_agent::list_tasks(&app_handle, &dir, parent_session_id.as_deref())
    })
    .await
    .map_err(|e| format!("swarm_list_sub_agent_tasks join failed: {}", e))?
}

/// Commit a finished sub-agent run to project memory (episodic + knowledge +
/// decisions). Idempotent for the UI "commit results" action.
#[tauri::command]
pub async fn swarm_commit_sub_agent_memory(
    app_handle: tauri::AppHandle,
    dir: String,
    sub_agent_id: String,
) -> Result<String, String> {
    let task = crate::swarm::sub_agent::load_task(&app_handle, &dir, &sub_agent_id)?
        .ok_or_else(|| format!("Sub-agent {} not found", sub_agent_id))?;
    let result = task
        .result
        .clone()
        .ok_or_else(|| "Sub-agent has no result yet".to_string())?;
    crate::swarm::sub_agent::commit_to_memory(&app_handle, &dir, &task, &result).await?;
    Ok("Memory commit complete".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `DAG_RUNS` is process-global, so the prune tests must not interleave:
    /// one test's inserts would otherwise be visible to another's assertion.
    static DAG_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn dag_state(id: &str, started_at_ms: u64, status: &str) -> DagRunState {
        DagRunState {
            dag_id: id.to_string(),
            dir: ".".to_string(),
            tasks: Vec::new(),
            started_at_ms,
            status: status.to_string(),
            results: HashMap::new(),
            error: None,
        }
    }

    /// A finished run must not be evicted while it is still inside the retention
    /// window: the UI polls `swarm_dag_status` after the terminal event.
    #[test]
    fn prune_keeps_recent_finished_runs() {
        let _serial = DAG_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        DAG_RUNS.lock().clear();
        for i in 0..DAG_RETENTION {
            DAG_RUNS.lock().insert(
                format!("keep{i}"),
                dag_state(&format!("keep{i}"), i as u64, "completed"),
            );
        }
        prune_finished_dags();
        assert_eq!(DAG_RUNS.lock().len(), DAG_RETENTION);
        DAG_RUNS.lock().clear();
    }

    /// Past the window the oldest go, so a long session cannot grow the registry
    /// without bound.
    #[test]
    fn prune_evicts_oldest_finished_runs() {
        let _serial = DAG_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        DAG_RUNS.lock().clear();
        let total = DAG_RETENTION + 10;
        for i in 0..total {
            let id = format!("dag{i}");
            let at = i as u64;
            DAG_RUNS
                .lock()
                .insert(id.clone(), dag_state(&id, at, "completed"));
        }
        prune_finished_dags();
        let runs = DAG_RUNS.lock();
        assert_eq!(runs.len(), DAG_RETENTION);
        // Newest survive, oldest are gone.
        assert!(runs.contains_key(&format!("dag{}", total - 1)));
        assert!(!runs.contains_key("dag0"));
        drop(runs);
        DAG_RUNS.lock().clear();
    }

    /// Evicting a live run would make its own scheduler loop lose its state, so
    /// running entries are never eligible no matter how old they look.
    #[test]
    fn prune_never_evicts_a_running_dag() {
        let _serial = DAG_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        DAG_RUNS.lock().clear();
        for i in 0..(DAG_RETENTION + 5) {
            let id = format!("live{i}");
            let at = i as u64;
            DAG_RUNS
                .lock()
                .insert(id.clone(), dag_state(&id, at, "running"));
        }
        prune_finished_dags();
        assert_eq!(DAG_RUNS.lock().len(), DAG_RETENTION + 5);
        DAG_RUNS.lock().clear();
    }

    /// A cancelled run is detected by the sentinel error rather than the status,
    /// which is what the scheduler and the cancel signal both key off.
    #[test]
    fn dag_cancelled_reads_the_sentinel_error() {
        let _serial = DAG_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        DAG_RUNS.lock().clear();
        let mut state = dag_state("c1", 0, "running");
        assert!(!dag_cancelled("c1"));

        state.error = Some("cancelled".to_string());
        DAG_RUNS.lock().insert("c1".to_string(), state);
        assert!(dag_cancelled("c1"));
        DAG_RUNS.lock().clear();
    }

    /// Cancellation is observed through the shared watch receiver, and an absent
    /// receiver means "not cancellable" rather than "cancelled".
    #[test]
    fn cancel_signal_is_observed_by_run_options() {
        assert!(!crate::swarm::runner::SubAgentRunOptions::is_cancelled(
            &None
        ));

        let (tx, rx) = tokio::sync::watch::channel(false);
        assert!(!crate::swarm::runner::SubAgentRunOptions::is_cancelled(
            &Some(rx.clone())
        ));

        tx.send(true).unwrap();
        assert!(crate::swarm::runner::SubAgentRunOptions::is_cancelled(
            &Some(rx.clone())
        ));
    }

    /// The control commands act on the registry, not on a copy of the state:
    /// pause/resume/cancel all address the same live worker, and unknown ids are
    /// reported as `false` rather than as a silent success.
    #[tokio::test]
    async fn control_commands_drive_a_live_worker() {
        use std::sync::atomic::Ordering;

        let id = format!("sub-agent-cmd-{}", uuid::Uuid::new_v4());
        let control = crate::swarm::runner::install_test_control(&id);

        assert!(swarm_pause_sub_agent(id.clone()).await.unwrap());
        assert!(control.paused.load(Ordering::SeqCst));

        assert!(swarm_resume_sub_agent(id.clone()).await.unwrap());
        assert!(!control.paused.load(Ordering::SeqCst));

        assert!(swarm_cancel_sub_agent(id.clone()).await.unwrap());
        assert!(control.cancelled.load(Ordering::SeqCst));
        assert!(!control.paused.load(Ordering::SeqCst));

        crate::swarm::runner::remove_test_control(&id);
    }

    #[tokio::test]
    async fn control_commands_report_false_for_unknown_ids() {
        let id = format!("sub-agent-cmd-missing-{}", uuid::Uuid::new_v4());
        assert!(!swarm_pause_sub_agent(id.clone()).await.unwrap());
        assert!(!swarm_resume_sub_agent(id.clone()).await.unwrap());
        assert!(!swarm_cancel_sub_agent(id.clone()).await.unwrap());
        assert!(swarm_steer_sub_agent(id.clone(), "focus".to_string())
            .await
            .is_err());
    }

    #[tokio::test]
    async fn steer_command_queues_for_a_live_worker_and_reports_bad_input() {
        let id = format!("sub-agent-cmd-steer-{}", uuid::Uuid::new_v4());
        let control = crate::swarm::runner::install_test_control(&id);

        let receipt = swarm_steer_sub_agent(id.clone(), "  check the parser test  ".to_string())
            .await
            .unwrap();
        assert_eq!(receipt.sub_agent_id, id);
        assert_eq!(receipt.queued, 1);
        assert_eq!(
            control.drain_steers(),
            vec!["check the parser test".to_string()]
        );

        let err = swarm_steer_sub_agent(id.clone(), "   ".to_string())
            .await
            .unwrap_err();
        assert!(err.contains("swarm_steer_empty"), "{err}");

        assert!(swarm_cancel_sub_agent(id.clone()).await.unwrap());
        let err = swarm_steer_sub_agent(id.clone(), "too late".to_string())
            .await
            .unwrap_err();
        assert!(err.contains("swarm_steer_cancelled"), "{err}");

        crate::swarm::runner::remove_test_control(&id);
    }

    /// A DAG task may carry a depth; omitted means depth 0, which is what a
    /// parent-session DAG wants.
    #[test]
    fn dag_task_spec_depth_defaults_to_zero() {
        let spec: DagTaskSpec =
            serde_json::from_value(serde_json::json!({"id": "a", "description": "do it"})).unwrap();
        assert_eq!(spec.depth, None);

        let spec: DagTaskSpec = serde_json::from_value(serde_json::json!({
            "id": "a",
            "description": "do it",
            "depth": 2
        }))
        .unwrap();
        assert_eq!(spec.depth, Some(2));
    }

    /// The worker transcript is the worker's own `chat.turn` rows, in order,
    /// with `seq` attached the same way `harness_history` exposes it.
    #[test]
    fn sub_agent_transcript_reads_chat_turns_in_order_with_seq() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE agent_events (
               id INTEGER PRIMARY KEY AUTOINCREMENT,
               session_id TEXT NOT NULL,
               seq INTEGER NOT NULL,
               kind TEXT NOT NULL,
               payload TEXT NOT NULL,
               created_at TEXT NOT NULL
             );",
        )
        .unwrap();
        let insert = |seq: i64, payload: serde_json::Value| {
            conn.execute(
                "INSERT INTO agent_events (session_id, seq, kind, payload, created_at)
                 VALUES ('sub-1', ?1, 'chat.turn', ?2, 'now')",
                rusqlite::params![seq, payload.to_string()],
            )
            .unwrap();
        };
        insert(1, serde_json::json!({ "role": "user", "content": "do it" }));
        insert(
            2,
            serde_json::json!({
                "role": "assistant",
                "content": "done",
                "parts": { "tools": [{ "name": "read_file", "status": "ok" }] }
            }),
        );
        conn.execute(
            "INSERT INTO agent_events (session_id, seq, kind, payload, created_at)
             VALUES ('sub-2', 1, 'chat.turn', '{\"role\":\"user\",\"content\":\"other\"}', 'now')",
            [],
        )
        .unwrap();

        let turns = read_sub_agent_transcript(&conn, "sub-1").unwrap();
        assert_eq!(turns.len(), 2);
        assert_eq!(turns[0]["seq"], 1);
        assert_eq!(turns[0]["role"], "user");
        assert_eq!(turns[1]["seq"], 2);
        assert_eq!(turns[1]["parts"]["tools"][0]["name"], "read_file");
    }
}
