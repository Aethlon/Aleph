//! Supervision control plane: Task → Dispatch → Message, with decision Gates.
//!
//! This maps onto the existing swarm sub-agent runner. A Dispatch stores the
//! `sub_agent_id`; a bus watcher turns `session.subagent.*` completion into a
//! durable inbox entry + `worker_done` message carrying both the task id and
//! dispatch id. Delivery to the parent is owned by `supervision::inbox`.
//!
//! Parent lineage is explicit: `parent_thread_id` is the durable conversation
//! (thread) and `parent_run_id` is the harness run/session that delegated. The
//! UI is a projection of the board, not a second scheduler.

pub mod inbox;
pub mod lineage;

pub use inbox::{
    cancel_inbox_for_parent, inbox_entries, inbox_entry_for_dispatch, inbox_for_parent_thread,
    pending_aggregate_for_parent, pending_inbox_count, InboxBatch, InboxEntry,
};
pub use lineage::{
    migrate_legacy_parent_threads_conn, run_lineage_conn, thread_for_run_conn,
    LegacyMigrationReport, RunLineage,
};

use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use tauri::AppHandle;

static DISPATCH_START: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
static MIGRATION_DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Task {
    pub id: String,
    pub project_dir: String,
    pub parent_thread_id: Option<String>,
    /// Harness run/session id that delegated this task, when known.
    #[serde(default)]
    pub parent_run_id: Option<String>,
    pub title: String,
    pub description: String,
    pub kind: String,
    pub status: String,
    pub worktree: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Dispatch {
    pub id: String,
    pub task_id: String,
    pub sub_agent_id: String,
    pub worktree: Option<String>,
    pub status: String,
    pub started_at_ms: i64,
    pub ended_at_ms: Option<i64>,
    pub summary: Option<String>,
    pub error: Option<String>,
    pub changed_files: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Message {
    pub id: String,
    pub task_id: String,
    pub dispatch_id: Option<String>,
    /// dispatched | status | worker_done | worker_cancelled | question | heartbeat | escalation
    pub kind: String,
    pub body: String,
    pub read: bool,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Gate {
    pub id: String,
    pub task_id: String,
    pub dispatch_id: Option<String>,
    pub title: String,
    pub reason: String,
    /// pending | approved | denied
    pub status: String,
    pub decision_note: Option<String>,
    pub created_at_ms: i64,
    pub resolved_at_ms: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Board {
    pub tasks: Vec<Task>,
    pub dispatches: Vec<Dispatch>,
    pub messages: Vec<Message>,
    pub gates: Vec<Gate>,
}

/// A task and dispatch scoped to a parent thread/run.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScopedWorker {
    pub task: Task,
    pub dispatch: Dispatch,
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

pub(crate) fn ensure_schema_conn(conn: &rusqlite::Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS supervision_tasks (
           id TEXT PRIMARY KEY,
           project_dir TEXT NOT NULL,
           parent_thread_id TEXT,
           parent_run_id TEXT,
           title TEXT NOT NULL,
           description TEXT NOT NULL,
           kind TEXT NOT NULL,
           status TEXT NOT NULL,
           worktree TEXT,
           created_at_ms INTEGER NOT NULL,
           updated_at_ms INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS supervision_dispatches (
           id TEXT PRIMARY KEY,
           task_id TEXT NOT NULL,
           sub_agent_id TEXT NOT NULL,
           worktree TEXT,
           status TEXT NOT NULL,
           started_at_ms INTEGER NOT NULL,
           ended_at_ms INTEGER,
           summary TEXT,
           error TEXT,
           changed_files_json TEXT NOT NULL DEFAULT '[]'
         );
         CREATE TABLE IF NOT EXISTS supervision_messages (
           id TEXT PRIMARY KEY,
           task_id TEXT NOT NULL,
           dispatch_id TEXT,
           kind TEXT NOT NULL,
           body TEXT NOT NULL,
           read INTEGER NOT NULL DEFAULT 0,
           created_at_ms INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS supervision_gates (
           id TEXT PRIMARY KEY,
           task_id TEXT NOT NULL,
           dispatch_id TEXT,
           title TEXT NOT NULL,
           reason TEXT NOT NULL,
           status TEXT NOT NULL,
           decision_note TEXT,
           created_at_ms INTEGER NOT NULL,
           resolved_at_ms INTEGER
         );
         CREATE INDEX IF NOT EXISTS supervision_tasks_project
           ON supervision_tasks(project_dir, updated_at_ms DESC);
         CREATE INDEX IF NOT EXISTS supervision_dispatches_task
           ON supervision_dispatches(task_id, started_at_ms DESC);
         CREATE INDEX IF NOT EXISTS supervision_messages_task
           ON supervision_messages(task_id, created_at_ms DESC);
         CREATE INDEX IF NOT EXISTS supervision_gates_task
           ON supervision_gates(task_id, status);",
    )
    .map_err(|e| e.to_string())?;
    // Older databases predate parent_run_id.
    lineage::ensure_column(conn, "supervision_tasks", "parent_run_id", "TEXT")?;
    inbox::ensure_schema(conn)?;
    Ok(())
}

pub(crate) fn db_conn(app: &AppHandle) -> Result<crate::db::DbPooledConn, String> {
    let conn = crate::db::get_global_db_connection(app)?;
    ensure_schema_conn(&conn)?;
    if !MIGRATION_DONE.load(std::sync::atomic::Ordering::Acquire) {
        if lineage::migrate_legacy_parent_threads_conn(&conn).is_ok() {
            MIGRATION_DONE.store(true, std::sync::atomic::Ordering::Release);
        }
    }
    Ok(conn)
}

fn row_task(row: &rusqlite::Row<'_>) -> rusqlite::Result<Task> {
    Ok(Task {
        id: row.get(0)?,
        project_dir: row.get(1)?,
        parent_thread_id: row.get(2)?,
        parent_run_id: row.get(3)?,
        title: row.get(4)?,
        description: row.get(5)?,
        kind: row.get(6)?,
        status: row.get(7)?,
        worktree: row.get(8)?,
        created_at_ms: row.get(9)?,
        updated_at_ms: row.get(10)?,
    })
}

fn row_dispatch(row: &rusqlite::Row<'_>) -> rusqlite::Result<Dispatch> {
    let files: String = row.get(9)?;
    Ok(Dispatch {
        id: row.get(0)?,
        task_id: row.get(1)?,
        sub_agent_id: row.get(2)?,
        worktree: row.get(3)?,
        status: row.get(4)?,
        started_at_ms: row.get(5)?,
        ended_at_ms: row.get(6)?,
        summary: row.get(7)?,
        error: row.get(8)?,
        changed_files: serde_json::from_str(&files).unwrap_or_default(),
    })
}

fn row_message(row: &rusqlite::Row<'_>) -> rusqlite::Result<Message> {
    Ok(Message {
        id: row.get(0)?,
        task_id: row.get(1)?,
        dispatch_id: row.get(2)?,
        kind: row.get(3)?,
        body: row.get(4)?,
        read: row.get::<_, i64>(5)? != 0,
        created_at_ms: row.get(6)?,
    })
}

fn row_gate(row: &rusqlite::Row<'_>) -> rusqlite::Result<Gate> {
    Ok(Gate {
        id: row.get(0)?,
        task_id: row.get(1)?,
        dispatch_id: row.get(2)?,
        title: row.get(3)?,
        reason: row.get(4)?,
        status: row.get(5)?,
        decision_note: row.get(6)?,
        created_at_ms: row.get(7)?,
        resolved_at_ms: row.get(8)?,
    })
}

const TASK_COLUMNS: &str = "id, project_dir, parent_thread_id, parent_run_id, title, description,
    kind, status, worktree, created_at_ms, updated_at_ms";
const DISPATCH_COLUMNS: &str = "id, task_id, sub_agent_id, worktree, status, started_at_ms,
    ended_at_ms, summary, error, changed_files_json";

fn get_task_conn(conn: &rusqlite::Connection, id: &str) -> Result<Task, String> {
    conn.query_row(
        &format!("SELECT {TASK_COLUMNS} FROM supervision_tasks WHERE id = ?1"),
        params![id],
        row_task,
    )
    .map_err(|e| e.to_string())
}

fn get_task_opt_conn(conn: &rusqlite::Connection, id: &str) -> Result<Option<Task>, String> {
    conn.query_row(
        &format!("SELECT {TASK_COLUMNS} FROM supervision_tasks WHERE id = ?1"),
        params![id],
        row_task,
    )
    .optional()
    .map_err(|e| e.to_string())
}

fn update_task(conn: &rusqlite::Connection, id: &str, status: &str) -> Result<(), String> {
    conn.execute(
        "UPDATE supervision_tasks SET status = ?2, updated_at_ms = ?3 WHERE id = ?1",
        params![id, status, now_ms()],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

fn publish_task(app: &AppHandle, id: &str) {
    if let Ok(conn) = db_conn(app) {
        if let Ok(task) = get_task_conn(&conn, id) {
            crate::event_bus::publish("supervision.task", serde_json::json!(task));
        }
    }
}

fn publish_dispatch(_app: &AppHandle, dispatch: &Dispatch) {
    crate::event_bus::publish("supervision.dispatch", serde_json::json!(dispatch));
}

fn insert_message(
    conn: &rusqlite::Connection,
    task_id: &str,
    dispatch_id: Option<&str>,
    kind: &str,
    body: &str,
) -> Result<Message, String> {
    let msg = Message {
        id: format!("msg-{}", uuid::Uuid::new_v4()),
        task_id: task_id.to_string(),
        dispatch_id: dispatch_id.map(str::to_string),
        kind: kind.to_string(),
        body: body.to_string(),
        read: false,
        created_at_ms: now_ms(),
    };
    conn.execute(
        "INSERT INTO supervision_messages
           (id, task_id, dispatch_id, kind, body, read, created_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, 0, ?6)",
        params![
            &msg.id,
            &msg.task_id,
            &msg.dispatch_id,
            &msg.kind,
            &msg.body,
            msg.created_at_ms
        ],
    )
    .map_err(|e| e.to_string())?;
    Ok(msg)
}

fn publish_message(_app: &AppHandle, msg: &Message) {
    crate::event_bus::publish("supervision.message", serde_json::json!(msg));
    // Parent delivery (running notice vs idle/restart continuation) is owned by
    // the durable inbox so a completion is never lost or delivered twice.
}

pub fn create_task(
    app: &AppHandle,
    project_dir: &str,
    parent_thread_id: Option<&str>,
    title: &str,
    description: &str,
    kind: &str,
    worktree: Option<&str>,
) -> Result<Task, String> {
    create_task_with_parent_run(
        app,
        project_dir,
        parent_thread_id,
        None,
        title,
        description,
        kind,
        worktree,
    )
}

/// Create a task with explicit parent lineage (thread + delegating run id).
#[allow(clippy::too_many_arguments)]
pub fn create_task_with_parent_run(
    app: &AppHandle,
    project_dir: &str,
    parent_thread_id: Option<&str>,
    parent_run_id: Option<&str>,
    title: &str,
    description: &str,
    kind: &str,
    worktree: Option<&str>,
) -> Result<Task, String> {
    if project_dir.trim().is_empty() {
        return Err("project directory is required".to_string());
    }
    if title.trim().is_empty() && description.trim().is_empty() {
        return Err("task title or description is required".to_string());
    }
    let conn = db_conn(app)?;
    let parent_thread_id = parent_thread_id
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let parent_run_id = parent_run_id
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let task = Task {
        id: format!("task-{}", uuid::Uuid::new_v4()),
        project_dir: project_dir.to_string(),
        parent_thread_id,
        parent_run_id,
        title: if title.trim().is_empty() {
            description
                .lines()
                .next()
                .unwrap_or("Task")
                .chars()
                .take(80)
                .collect()
        } else {
            title.trim().to_string()
        },
        description: description.trim().to_string(),
        kind: if kind.trim().is_empty() {
            "edit".to_string()
        } else {
            kind.trim().to_string()
        },
        status: "queued".to_string(),
        worktree: worktree.map(str::to_string),
        created_at_ms: now_ms(),
        updated_at_ms: now_ms(),
    };
    conn.execute(
        "INSERT INTO supervision_tasks
           (id, project_dir, parent_thread_id, parent_run_id, title, description, kind, status,
            worktree, created_at_ms, updated_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        params![
            &task.id,
            &task.project_dir,
            &task.parent_thread_id,
            &task.parent_run_id,
            &task.title,
            &task.description,
            &task.kind,
            &task.status,
            &task.worktree,
            task.created_at_ms,
            task.updated_at_ms
        ],
    )
    .map_err(|e| e.to_string())?;
    publish_task(app, &task.id);
    Ok(task)
}

async fn dispatch_task_inner(
    app: AppHandle,
    task_id: &str,
    worktree: Option<String>,
    provider: Option<String>,
    model: Option<String>,
) -> Result<Dispatch, String> {
    // Serialize only dispatch registration. The workers themselves run concurrently.
    let _start = DISPATCH_START.lock().await;
    let (task, pending_gate) = {
        let conn = db_conn(&app)?;
        let task = get_task_conn(&conn, task_id)?;
        let pending: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM supervision_gates WHERE task_id = ?1 AND status = 'pending'",
                params![task_id],
                |row| row.get(0),
            )
            .unwrap_or(0);
        (task, pending > 0)
    };
    if pending_gate {
        return Err("Task is blocked by a pending decision gate".to_string());
    }
    let running: i64 = {
        let conn = db_conn(&app)?;
        conn.query_row(
            "SELECT COUNT(*) FROM supervision_dispatches WHERE task_id = ?1 AND status IN ('running', 'paused')",
            params![task_id],
            |row| row.get(0),
        )
        .unwrap_or(0)
    };
    if running > 0 {
        return Err("Task already has a running dispatch".to_string());
    }

    let target_worktree = worktree.or(task.worktree.clone());
    if target_worktree
        .as_deref()
        .is_some_and(|path| !std::path::Path::new(path).is_dir())
    {
        return Err("The task's worktree is unavailable.".to_string());
    }
    let options = crate::swarm::runner::SubAgentRunOptions {
        provider,
        endpoint_url: None,
        api_key: None,
        model,
        max_turns: Some(24),
        timeout_ms: Some(900_000),
        temperature: None,
        // Supervised dispatches are spawned by the parent session, never by a
        // sub-agent, so they start at the root of the delegation tree.
        depth: 0,
        worktree: target_worktree.clone(),
        cancel: None,
    };
    // The sub-agent's parent_session_id stays the delegating run when known
    // (legacy rows only have the thread).
    let parent = task
        .parent_run_id
        .clone()
        .or_else(|| task.parent_thread_id.clone())
        .unwrap_or_else(|| task.id.clone());
    let sub_agent_id = crate::swarm::runner::run_sub_agent(
        app.clone(),
        task.project_dir.clone(),
        parent,
        task.description.clone(),
        task.kind.clone(),
        Vec::new(),
        options,
        None,
    )
    .await?;

    let dispatch = Dispatch {
        id: format!("dispatch-{}", uuid::Uuid::new_v4()),
        task_id: task.id.clone(),
        sub_agent_id,
        worktree: target_worktree,
        status: "running".to_string(),
        started_at_ms: now_ms(),
        ended_at_ms: None,
        summary: None,
        error: None,
        changed_files: Vec::new(),
    };
    let register = (|| -> Result<Message, String> {
        let mut conn = db_conn(&app)?;
        let tx = conn.transaction().map_err(|error| error.to_string())?;
        tx.execute(
            "INSERT INTO supervision_dispatches
           (id, task_id, sub_agent_id, worktree, status, started_at_ms, ended_at_ms,
            summary, error, changed_files_json)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, NULL, NULL, NULL, '[]')",
            params![
                &dispatch.id,
                &dispatch.task_id,
                &dispatch.sub_agent_id,
                &dispatch.worktree,
                &dispatch.status,
                dispatch.started_at_ms
            ],
        )
        .map_err(|e| e.to_string())?;
        update_task(&tx, &task.id, "running")?;
        let msg = insert_message(
            &tx,
            &task.id,
            Some(&dispatch.id),
            "dispatched",
            &format!("Worker {} started", dispatch.sub_agent_id),
        )?;
        tx.commit().map_err(|error| error.to_string())?;
        Ok(msg)
    })();
    let msg = match register {
        Ok(msg) => msg,
        Err(error) => {
            crate::swarm::runner::cancel_sub_agent(&dispatch.sub_agent_id);
            return Err(error);
        }
    };
    publish_task(&app, &task.id);
    publish_dispatch(&app, &dispatch);
    publish_message(&app, &msg);

    // A very fast worker can finish before the dispatch row exists. If the
    // result is already durable, settle it now instead of waiting for an event
    // that has already been delivered.
    if let Ok(Some(result)) =
        crate::swarm::runner::get_result(&app, &task.project_dir, &dispatch.sub_agent_id)
    {
        let _ = complete_by_sub_agent(
            &app,
            &dispatch.sub_agent_id,
            result.success,
            &result.summary,
            result.error.as_deref(),
            result.modified_files,
        );
    }
    Ok(dispatch)
}

pub async fn dispatch_task(
    app: AppHandle,
    task_id: String,
    worktree: Option<String>,
    provider: Option<String>,
    model: Option<String>,
) -> Result<Dispatch, String> {
    dispatch_task_inner(app, &task_id, worktree, provider, model).await
}

/// Called from the `delegate_task` tool. Resolves the parent session's base
/// project, worktree, thread and run id, creates a supervised Task, and
/// immediately dispatches a background worker. Returns the ids the parent
/// should echo in its summary.
pub async fn delegate_from_tool(
    app: &AppHandle,
    sandbox_root: &str,
    title: &str,
    task: &str,
    context: &str,
    kind: &str,
    requested_provider: Option<&str>,
    requested_model: Option<&str>,
) -> Result<String, String> {
    // Resolve before creating the task: an explicit but unknown/blocked
    // provider or model must not leave a failed task row behind.
    let explicit = crate::swarm::persona_route::resolve_selection_for_tool(
        requested_provider,
        requested_model,
    )?;
    let parent = crate::swarm::tools::active_tool_session();
    let mut project_dir = sandbox_root.to_string();
    let mut worktree: Option<String> = None;
    let mut provider: Option<String> = None;
    let mut model: Option<String> = None;
    let mut parent_thread_id: Option<String> = None;
    let mut parent_run_id: Option<String> = None;

    if let Some(session_id) = parent.as_deref() {
        // The tool runs inside a harness session; that session id is the
        // durable run id. The board must store the conversation thread in
        // parent_thread_id, not the run id.
        parent_run_id = Some(session_id.to_string());
        let live = crate::agent::harness::SESSIONS
            .lock()
            .get(session_id)
            .cloned();
        if let Some(state) = live {
            project_dir = state.dir.clone();
            worktree = state.worktree.clone();
            provider = state.provider.clone();
            model = state.model.clone();
            let thread = state
                .thread_id
                .clone()
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| session_id.to_string());
            parent_thread_id = Some(thread);
        } else {
            // Not in the live registry (or a fresh process): resolve through the
            // durable harness_runs projection.
            let mut resolved_thread = None;
            if let Ok(conn) = db_conn(app) {
                if let Some(lineage) = lineage::run_lineage_conn(&conn, session_id) {
                    resolved_thread = Some(lineage.thread_id.clone());
                    if let Some(dir) = lineage.project_dir.filter(|dir| !dir.trim().is_empty()) {
                        project_dir = dir;
                    }
                    if worktree.is_none() {
                        worktree = lineage.worktree;
                    }
                }
                if resolved_thread.is_none() {
                    // Unknown run: the session id is its own thread key.
                    resolved_thread = lineage::thread_for_run_conn(&conn, session_id);
                }
            }
            parent_thread_id = Some(resolved_thread.unwrap_or_else(|| session_id.to_string()));
        }
    }
    // Priority: an explicit per-call selection, then the supervised role
    // assignment, then the parent session's model. The role mapping only
    // applies to the kinds this release maps (edit/create, verify, pr,
    // research); explicit selection applies to every kind. Never touch the
    // main harness here.
    let route = crate::swarm::persona_route::effective_route(
        explicit,
        crate::swarm::persona_route::route_for_kind(kind),
    );
    if let Some(route) = route {
        provider = Some(route.provider);
        model = Some(route.model);
    }
    let description = if context.trim().is_empty() {
        task.to_string()
    } else {
        format!("{}\n\nContext:\n{}", task.trim(), context.trim())
    };
    let task_row = create_task_with_parent_run(
        app,
        &project_dir,
        parent_thread_id.as_deref(),
        parent_run_id.as_deref(),
        title,
        &description,
        kind,
        worktree.as_deref(),
    )?;
    let dispatch =
        match dispatch_task_inner(app.clone(), &task_row.id, worktree, provider, model).await {
            Ok(dispatch) => dispatch,
            Err(error) => {
                if let Ok(conn) = db_conn(app) {
                    let _ = update_task(&conn, &task_row.id, "failed");
                    drop(conn);
                    publish_task(app, &task_row.id);
                }
                return Err(error);
            }
        };
    Ok(serde_json::json!({
        "task_id": task_row.id,
        "dispatch_id": dispatch.id,
        "sub_agent_id": dispatch.sub_agent_id,
        "status": "running",
        "message": "Worker dispatched in the background. A worker_done message will carry both ids.",
    })
    .to_string())
}

fn is_cancel_error(error: Option<&str>) -> bool {
    error.is_some_and(|value| {
        let lower = value.trim().to_ascii_lowercase();
        lower == crate::swarm::sub_agent::CANCEL_ERROR || lower.starts_with("cancelled")
    })
}

struct Settlement {
    dispatch: Dispatch,
    task_id: String,
    parent_thread_id: Option<String>,
    message: Option<Message>,
    inbox_enqueued: bool,
}

/// Settle a live dispatch exactly once. Updates dispatch + task, inserts a
/// deduplicated `worker_done`/`worker_cancelled` message, and records the
/// durable inbox entry for parent delivery. Returns `None` when the dispatch
/// was already terminal (duplicate completion event / replay).
#[allow(clippy::too_many_arguments)]
fn settle_dispatch_tx(
    tx: &rusqlite::Connection,
    dispatch_id: &str,
    outcome: &str,
    summary: Option<&str>,
    error: Option<&str>,
    changed_files: &[String],
    _only_live: bool,
) -> Result<Option<Settlement>, String> {
    let dispatch: Option<Dispatch> = tx
        .query_row(
            &format!("SELECT {DISPATCH_COLUMNS} FROM supervision_dispatches WHERE id = ?1"),
            params![dispatch_id],
            row_dispatch,
        )
        .optional()
        .map_err(|e| e.to_string())?;
    let Some(mut dispatch) = dispatch else {
        return Ok(None);
    };
    if !matches!(dispatch.status.as_str(), "running" | "paused") {
        return Ok(None);
    }

    let dispatch_status = if outcome == inbox::OUTCOME_COMPLETED {
        "completed"
    } else {
        "failed"
    };
    let files_json = serde_json::to_string(changed_files).unwrap_or_else(|_| "[]".to_string());
    let ended_at = now_ms();
    let changed = tx
        .execute(
            "UPDATE supervision_dispatches
             SET status = ?2, ended_at_ms = ?3, summary = ?4, error = ?5, changed_files_json = ?6
             WHERE id = ?1 AND status IN ('running', 'paused')",
            params![
                dispatch_id,
                dispatch_status,
                ended_at,
                if outcome == inbox::OUTCOME_COMPLETED {
                    summary
                } else {
                    None
                },
                error,
                files_json
            ],
        )
        .map_err(|e| e.to_string())?;
    if changed == 0 {
        return Ok(None);
    }
    dispatch.status = dispatch_status.to_string();
    dispatch.ended_at_ms = Some(ended_at);
    dispatch.summary = if outcome == inbox::OUTCOME_COMPLETED {
        summary.map(str::to_string)
    } else {
        None
    };
    dispatch.error = error.map(str::to_string);
    dispatch.changed_files = changed_files.to_vec();

    let task = get_task_opt_conn(tx, &dispatch.task_id)?;
    let task_status = if outcome == inbox::OUTCOME_COMPLETED {
        "done"
    } else {
        "failed"
    };
    if task.is_some() {
        update_task(tx, &dispatch.task_id, task_status)?;
    }

    let files_note = if changed_files.is_empty() {
        String::new()
    } else {
        format!("\nFiles: {}", changed_files.join(", "))
    };
    let body = match outcome {
        inbox::OUTCOME_COMPLETED => format!(
            "worker_done task={} dispatch={}\n{}{}",
            dispatch.task_id,
            dispatch.id,
            summary.unwrap_or(""),
            files_note
        ),
        inbox::OUTCOME_CANCELLED => format!(
            "worker_cancelled task={} dispatch={}\nCANCELLED: {}{}",
            dispatch.task_id,
            dispatch.id,
            error.unwrap_or("cancelled"),
            files_note
        ),
        _ => format!(
            "worker_done task={} dispatch={}\nFAILED: {}{}",
            dispatch.task_id,
            dispatch.id,
            error.unwrap_or("unknown error"),
            files_note
        ),
    };
    let kind = if outcome == inbox::OUTCOME_CANCELLED {
        "worker_cancelled"
    } else {
        "worker_done"
    };

    // Dedup the board message too: a replayed completion for the same dispatch
    // must not add a second row.
    let existing_message: Option<String> = tx
        .query_row(
            "SELECT id FROM supervision_messages
             WHERE dispatch_id = ?1 AND kind IN ('worker_done', 'worker_cancelled')
             LIMIT 1",
            params![dispatch.id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    let message = if existing_message.is_none() {
        Some(insert_message(
            tx,
            &dispatch.task_id,
            Some(&dispatch.id),
            kind,
            &body,
        )?)
    } else {
        None
    };

    let mut inbox_enqueued = false;
    if let Some(task) = task.as_ref() {
        let parent_thread = task
            .parent_thread_id
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty());
        let entry = inbox::enqueue_completion_conn(
            tx,
            &inbox::EnqueueCompletion {
                dispatch_id: &dispatch.id,
                task_id: &dispatch.task_id,
                project_dir: &task.project_dir,
                parent_thread_id: parent_thread,
                parent_run_id: task.parent_run_id.as_deref(),
                outcome,
                summary,
                error,
                changed_files,
                body: &body,
            },
            ended_at,
        )?;
        inbox_enqueued = entry.is_some();
    }

    Ok(Some(Settlement {
        task_id: dispatch.task_id.clone(),
        parent_thread_id: task.and_then(|task| task.parent_thread_id),
        dispatch,
        message,
        inbox_enqueued,
    }))
}

fn publish_settlement(app: &AppHandle, settled: &Settlement) {
    publish_task(app, &settled.task_id);
    publish_dispatch(app, &settled.dispatch);
    if let Some(message) = settled.message.as_ref() {
        publish_message(app, message);
    }
    if settled.inbox_enqueued {
        if let Some(thread) = settled.parent_thread_id.as_deref() {
            inbox::spawn_drain_for_parent(app, thread);
        }
    }
}

fn complete_by_sub_agent(
    app: &AppHandle,
    sub_agent_id: &str,
    success: bool,
    summary: &str,
    error: Option<&str>,
    changed_files: Vec<String>,
) -> Result<(), String> {
    let mut conn = db_conn(app)?;
    let dispatch_id: Option<String> = conn
        .query_row(
            "SELECT id FROM supervision_dispatches
             WHERE sub_agent_id = ?1 AND status IN ('running', 'paused')
             ORDER BY started_at_ms DESC LIMIT 1",
            params![sub_agent_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    let Some(dispatch_id) = dispatch_id else {
        return Ok(());
    };
    let outcome = if success {
        inbox::OUTCOME_COMPLETED
    } else if is_cancel_error(error) {
        inbox::OUTCOME_CANCELLED
    } else {
        inbox::OUTCOME_FAILED
    };
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    let settled = settle_dispatch_tx(
        &tx,
        &dispatch_id,
        outcome,
        if success { Some(summary) } else { None },
        error,
        &changed_files,
        true,
    )?;
    tx.commit().map_err(|e| e.to_string())?;
    drop(conn);
    if let Some(settled) = settled {
        publish_settlement(app, &settled);
    }
    Ok(())
}

fn reconcile_stale(app: &AppHandle) {
    let rows: Vec<(String, String, String)> = {
        let Ok(conn) = db_conn(app) else {
            return;
        };
        let Ok(mut stmt) = conn.prepare(
            "SELECT id, task_id, sub_agent_id FROM supervision_dispatches WHERE status IN ('running', 'paused')",
        ) else {
            return;
        };
        stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .ok()
            .map(|it| it.filter_map(Result::ok).collect())
            .unwrap_or_default()
    };
    for (dispatch_id, _task_id, sub_agent_id) in rows {
        let mut settled: Option<Settlement> = None;
        if let Ok(mut conn) = db_conn(app) {
            if let Ok(tx) = conn.transaction() {
                let error = format!("interrupted by app restart (sub-agent {sub_agent_id})");
                match settle_dispatch_tx(
                    &tx,
                    &dispatch_id,
                    inbox::OUTCOME_FAILED,
                    None,
                    Some(error.as_str()),
                    &[],
                    true,
                ) {
                    Ok(result) => {
                        if tx.commit().is_ok() {
                            settled = result;
                        }
                    }
                    Err(error) => {
                        tracing::warn!("supervision reconcile failed for {dispatch_id}: {error}");
                    }
                }
            }
        }
        if let Some(settled) = settled {
            publish_settlement(app, &settled);
        }
    }
}

/// Start the bus watcher, reconcile interrupted dispatches, migrate legacy
/// parent lineage and drain any durable completions left from a previous run.
pub fn init(app: AppHandle) {
    reconcile_stale(&app);
    if let Ok(conn) = db_conn(&app) {
        match lineage::migrate_legacy_parent_threads_conn(&conn) {
            Ok(report) if report.migrated > 0 => {
                tracing::info!(
                    migrated = report.migrated,
                    "migrated legacy supervision parent thread ids"
                );
            }
            Err(error) => tracing::warn!("supervision parent migration failed: {error}"),
            _ => {}
        }
        if let Err(error) = inbox::recover_claimed_conn(&conn, now_ms(), None) {
            tracing::warn!("supervision inbox claim recovery failed: {error}");
        }
    }
    let drain_app = app.clone();
    tauri::async_runtime::spawn(async move {
        if let Err(error) = inbox::drain_all_pending(drain_app).await {
            tracing::warn!("supervision inbox startup drain failed: {error}");
        }
    });

    let mut rx = crate::event_bus::subscribe();
    tauri::async_runtime::spawn(async move {
        loop {
            match rx.recv().await {
                Ok(evt) => {
                    if evt.event != "session.subagent.ended"
                        && evt.event != "session.subagent.failed"
                    {
                        continue;
                    }
                    let Some(sub_id) = evt.payload.get("sub_agent_id").and_then(|v| v.as_str())
                    else {
                        continue;
                    };
                    let success = evt
                        .payload
                        .get("success")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(evt.event == "session.subagent.ended");
                    let summary = evt
                        .payload
                        .get("summary")
                        .and_then(|v| v.as_str())
                        .unwrap_or("worker finished");
                    let error = evt.payload.get("error").and_then(|v| v.as_str());
                    let files = evt
                        .payload
                        .get("modified_files")
                        .and_then(|v| v.as_array())
                        .map(|items| {
                            items
                                .iter()
                                .filter_map(|v| v.as_str().map(str::to_string))
                                .collect::<Vec<_>>()
                        })
                        .unwrap_or_default();
                    if let Err(e) =
                        complete_by_sub_agent(&app, sub_id, success, summary, error, files)
                    {
                        tracing::warn!("supervision completion failed for {sub_id}: {e}");
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(_) => break,
            }
        }
    });
}

// ── Public scoped worker lookup ─────────────────────────────────────────────

/// All dispatches (newest first) for tasks belonging to a parent thread.
pub fn workers_for_parent_thread_conn(
    conn: &rusqlite::Connection,
    parent_thread_id: &str,
) -> Result<Vec<ScopedWorker>, String> {
    let mut stmt = conn
        .prepare(&format!(
            "SELECT d.id, d.task_id, d.sub_agent_id, d.worktree, d.status, d.started_at_ms,
                    d.ended_at_ms, d.summary, d.error, d.changed_files_json
             FROM supervision_dispatches d
             JOIN supervision_tasks t ON t.id = d.task_id
             WHERE t.parent_thread_id = ?1
             ORDER BY d.started_at_ms DESC LIMIT 200"
        ))
        .map_err(|e| e.to_string())?;
    let dispatches: Vec<Dispatch> = stmt
        .query_map(params![parent_thread_id], row_dispatch)
        .map_err(|e| e.to_string())?
        .filter_map(Result::ok)
        .collect();
    drop(stmt);
    let mut out = Vec::with_capacity(dispatches.len());
    for dispatch in dispatches {
        if let Ok(task) = get_task_conn(conn, &dispatch.task_id) {
            out.push(ScopedWorker { task, dispatch });
        }
    }
    Ok(out)
}

/// All dispatches (newest first) for tasks delegated by one parent run.
pub fn workers_for_parent_run_conn(
    conn: &rusqlite::Connection,
    parent_run_id: &str,
) -> Result<Vec<ScopedWorker>, String> {
    let mut stmt = conn
        .prepare(&format!(
            "SELECT d.id, d.task_id, d.sub_agent_id, d.worktree, d.status, d.started_at_ms,
                    d.ended_at_ms, d.summary, d.error, d.changed_files_json
             FROM supervision_dispatches d
             JOIN supervision_tasks t ON t.id = d.task_id
             WHERE t.parent_run_id = ?1
             ORDER BY d.started_at_ms DESC LIMIT 200"
        ))
        .map_err(|e| e.to_string())?;
    let dispatches: Vec<Dispatch> = stmt
        .query_map(params![parent_run_id], row_dispatch)
        .map_err(|e| e.to_string())?
        .filter_map(Result::ok)
        .collect();
    drop(stmt);
    let mut out = Vec::with_capacity(dispatches.len());
    for dispatch in dispatches {
        if let Ok(task) = get_task_conn(conn, &dispatch.task_id) {
            out.push(ScopedWorker { task, dispatch });
        }
    }
    Ok(out)
}

/// The newest dispatch for a sub-agent id and its task.
pub fn worker_for_sub_agent_conn(
    conn: &rusqlite::Connection,
    sub_agent_id: &str,
) -> Result<Option<ScopedWorker>, String> {
    let dispatch: Option<Dispatch> = conn
        .query_row(
            &format!(
                "SELECT {DISPATCH_COLUMNS} FROM supervision_dispatches
                 WHERE sub_agent_id = ?1 ORDER BY started_at_ms DESC LIMIT 1"
            ),
            params![sub_agent_id],
            row_dispatch,
        )
        .optional()
        .map_err(|e| e.to_string())?;
    let Some(dispatch) = dispatch else {
        return Ok(None);
    };
    let task = get_task_opt_conn(conn, &dispatch.task_id)?;
    Ok(task.map(|task| ScopedWorker { task, dispatch }))
}

/// Dispatches for one task, newest first.
pub fn task_dispatches_conn(
    conn: &rusqlite::Connection,
    task_id: &str,
) -> Result<Vec<Dispatch>, String> {
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {DISPATCH_COLUMNS} FROM supervision_dispatches
             WHERE task_id = ?1 ORDER BY started_at_ms DESC LIMIT 100"
        ))
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![task_id], row_dispatch)
        .map_err(|e| e.to_string())?;
    Ok(rows.filter_map(Result::ok).collect())
}

/// Current running/paused dispatch for a task, if any.
pub fn active_worker_for_task_conn(
    conn: &rusqlite::Connection,
    task_id: &str,
) -> Result<Option<Dispatch>, String> {
    conn.query_row(
        &format!(
            "SELECT {DISPATCH_COLUMNS} FROM supervision_dispatches
             WHERE task_id = ?1 AND status IN ('running', 'paused')
             ORDER BY started_at_ms DESC LIMIT 1"
        ),
        params![task_id],
        row_dispatch,
    )
    .optional()
    .map_err(|e| e.to_string())
}

pub fn workers_for_parent_thread(
    app: &AppHandle,
    parent_thread_id: &str,
) -> Result<Vec<ScopedWorker>, String> {
    let conn = db_conn(app)?;
    workers_for_parent_thread_conn(&conn, parent_thread_id)
}

pub fn workers_for_parent_run(
    app: &AppHandle,
    parent_run_id: &str,
) -> Result<Vec<ScopedWorker>, String> {
    let conn = db_conn(app)?;
    workers_for_parent_run_conn(&conn, parent_run_id)
}

pub fn worker_for_sub_agent(
    app: &AppHandle,
    sub_agent_id: &str,
) -> Result<Option<ScopedWorker>, String> {
    let conn = db_conn(app)?;
    worker_for_sub_agent_conn(&conn, sub_agent_id)
}

pub fn task_dispatches(app: &AppHandle, task_id: &str) -> Result<Vec<Dispatch>, String> {
    let conn = db_conn(app)?;
    task_dispatches_conn(&conn, task_id)
}

pub fn active_worker_for_task(app: &AppHandle, task_id: &str) -> Result<Option<Dispatch>, String> {
    let conn = db_conn(app)?;
    active_worker_for_task_conn(&conn, task_id)
}

/// Run the legacy parent-thread migration explicitly.
pub fn migrate_legacy_parent_threads(app: &AppHandle) -> Result<LegacyMigrationReport, String> {
    let conn = db_conn(app)?;
    lineage::migrate_legacy_parent_threads_conn(&conn)
}

/// Cancel a supervised task: stops its live workers, settles live dispatches as
/// cancelled, and cancels any pending inbox rows so no stale result wakes the
/// parent afterwards.
pub fn cancel_task(app: &AppHandle, task_id: &str) -> Result<(), String> {
    let mut conn = db_conn(app)?;
    let live: Vec<(String, String)> = {
        let mut stmt = conn
            .prepare(
                "SELECT id, sub_agent_id FROM supervision_dispatches
                 WHERE task_id = ?1 AND status IN ('running', 'paused')
                 ORDER BY started_at_ms DESC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![task_id], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|e| e.to_string())?;
        rows.filter_map(Result::ok).collect()
    };
    for (_, sub_agent_id) in &live {
        crate::swarm::runner::cancel_sub_agent(sub_agent_id);
    }
    let mut settled_list = Vec::new();
    {
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        for (dispatch_id, _) in &live {
            if let Some(settled) = settle_dispatch_tx(
                &tx,
                dispatch_id,
                inbox::OUTCOME_CANCELLED,
                None,
                Some("Cancelled by user"),
                &[],
                true,
            )? {
                settled_list.push(settled);
            }
        }
        // Cancel every pending/claimed completion for the task, including the
        // cancellation notices just written, so an explicit cancel never wakes
        // the parent with stale work.
        inbox::cancel_pending_for_task_conn(&tx, task_id, "Task cancelled", now_ms())?;
        update_task(&tx, task_id, "failed")?;
        tx.commit().map_err(|e| e.to_string())?;
    }
    drop(conn);
    publish_task(app, task_id);
    for settled in &settled_list {
        publish_dispatch(app, &settled.dispatch);
        if let Some(message) = settled.message.as_ref() {
            publish_message(app, message);
        }
    }
    Ok(())
}

#[tauri::command]
pub fn supervision_create_task(
    app_handle: AppHandle,
    project_dir: String,
    parent_thread_id: Option<String>,
    title: String,
    description: String,
    kind: Option<String>,
    worktree: Option<String>,
) -> Result<Task, String> {
    create_task(
        &app_handle,
        &project_dir,
        parent_thread_id.as_deref(),
        &title,
        &description,
        kind.as_deref().unwrap_or("edit"),
        worktree.as_deref(),
    )
}

#[tauri::command]
pub fn supervision_board(
    app_handle: AppHandle,
    project_dir: Option<String>,
) -> Result<Board, String> {
    let conn = db_conn(&app_handle)?;
    let mut board = Board::default();
    let mut task_stmt = conn
        .prepare(&format!(
            "SELECT {TASK_COLUMNS}
             FROM supervision_tasks
             WHERE (?1 IS NULL OR project_dir = ?1)
             ORDER BY updated_at_ms DESC LIMIT 200"
        ))
        .map_err(|e| e.to_string())?;
    board.tasks = task_stmt
        .query_map(params![project_dir], row_task)
        .map_err(|e| e.to_string())?
        .filter_map(Result::ok)
        .collect();
    let ids: std::collections::HashSet<String> = board.tasks.iter().map(|t| t.id.clone()).collect();

    let mut dispatch_stmt = conn
        .prepare(&format!(
            "SELECT {DISPATCH_COLUMNS} FROM supervision_dispatches
             ORDER BY started_at_ms DESC LIMIT 400"
        ))
        .map_err(|e| e.to_string())?;
    board.dispatches = dispatch_stmt
        .query_map([], row_dispatch)
        .map_err(|e| e.to_string())?
        .filter_map(Result::ok)
        .filter(|d| ids.contains(&d.task_id))
        .collect();

    let mut message_stmt = conn
        .prepare(
            "SELECT id, task_id, dispatch_id, kind, body, read, created_at_ms
             FROM supervision_messages ORDER BY created_at_ms DESC LIMIT 500",
        )
        .map_err(|e| e.to_string())?;
    board.messages = message_stmt
        .query_map([], row_message)
        .map_err(|e| e.to_string())?
        .filter_map(Result::ok)
        .filter(|m| ids.contains(&m.task_id))
        .collect();

    let mut gate_stmt = conn
        .prepare(
            "SELECT id, task_id, dispatch_id, title, reason, status, decision_note,
                    created_at_ms, resolved_at_ms
             FROM supervision_gates ORDER BY created_at_ms DESC LIMIT 200",
        )
        .map_err(|e| e.to_string())?;
    board.gates = gate_stmt
        .query_map([], row_gate)
        .map_err(|e| e.to_string())?
        .filter_map(Result::ok)
        .filter(|g| ids.contains(&g.task_id))
        .collect();
    Ok(board)
}

#[tauri::command]
pub async fn supervision_dispatch(
    app_handle: AppHandle,
    task_id: String,
    worktree: Option<String>,
    provider: Option<String>,
    model: Option<String>,
) -> Result<Dispatch, String> {
    dispatch_task(app_handle, task_id, worktree, provider, model).await
}

fn is_steer_kind(kind: &str) -> bool {
    matches!(
        kind.trim().to_ascii_lowercase().as_str(),
        "steer" | "steer_worker"
    )
}

/// Resolve the live worker a steering message targets. Explicit `dispatch_id`
/// must belong to `task_id` and still be running/paused; otherwise the task's
/// current running/paused dispatch is used.
fn steer_target_dispatch_conn(
    conn: &rusqlite::Connection,
    task_id: &str,
    dispatch_id: Option<&str>,
) -> Result<Dispatch, String> {
    if let Some(dispatch_id) = dispatch_id.map(str::trim).filter(|value| !value.is_empty()) {
        let dispatch = conn
            .query_row(
                &format!("SELECT {DISPATCH_COLUMNS} FROM supervision_dispatches WHERE id = ?1"),
                params![dispatch_id],
                row_dispatch,
            )
            .optional()
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("Dispatch not found: {dispatch_id}"))?;
        if dispatch.task_id != task_id {
            return Err("dispatch does not belong to that task".to_string());
        }
        if !matches!(dispatch.status.as_str(), "running" | "paused") {
            return Err("The worker is no longer running".to_string());
        }
        return Ok(dispatch);
    }
    active_worker_for_task_conn(conn, task_id)?
        .ok_or_else(|| "No running worker for this task".to_string())
}

#[tauri::command]
pub fn supervision_send_message(
    app_handle: AppHandle,
    task_id: String,
    dispatch_id: Option<String>,
    kind: Option<String>,
    body: String,
) -> Result<Message, String> {
    let kind_value = kind.as_deref().unwrap_or("status");
    let conn = db_conn(&app_handle)?;
    if is_steer_kind(kind_value) {
        let target = steer_target_dispatch_conn(&conn, &task_id, dispatch_id.as_deref())?;
        // Steer the live worker by its sub_agent_id (never the dispatch id).
        // steer_sub_agent validates empty/oversized/queue-full/cancelled and
        // queues for the next safe boundary; only record the board message once
        // the steer was accepted.
        crate::swarm::runner::steer_sub_agent(&target.sub_agent_id, &body)
            .map_err(|error| error.to_string())?;
        let msg = insert_message(&conn, &task_id, Some(&target.id), "steer", &body)?;
        drop(conn);
        publish_message(&app_handle, &msg);
        return Ok(msg);
    }
    let msg = insert_message(&conn, &task_id, dispatch_id.as_deref(), kind_value, &body)?;
    drop(conn);
    publish_message(&app_handle, &msg);
    Ok(msg)
}

#[tauri::command]
pub fn supervision_request_gate(
    app_handle: AppHandle,
    task_id: String,
    dispatch_id: Option<String>,
    title: String,
    reason: String,
) -> Result<Gate, String> {
    let conn = db_conn(&app_handle)?;
    let pending: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM supervision_gates WHERE task_id = ?1 AND status = 'pending'",
            params![task_id],
            |row| row.get(0),
        )
        .unwrap_or(0);
    if pending > 0 {
        return Err("This task already has a pending gate".to_string());
    }

    let live_dispatch: Option<(String, String, String)> = conn
        .query_row(
            "SELECT id, sub_agent_id, status FROM supervision_dispatches
             WHERE task_id = ?1 AND status IN ('running', 'paused')
             ORDER BY started_at_ms DESC LIMIT 1",
            params![task_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .ok();
    let gate_dispatch_id = dispatch_id.or_else(|| live_dispatch.as_ref().map(|d| d.0.clone()));

    if let Some((id, sub_agent_id, status)) = live_dispatch.as_ref() {
        if status == "running" {
            if !crate::swarm::runner::pause_sub_agent(sub_agent_id) {
                return Err("The worker is no longer running".to_string());
            }
            conn.execute(
                "UPDATE supervision_dispatches SET status = 'paused' WHERE id = ?1",
                params![id],
            )
            .map_err(|e| e.to_string())?;
        }
    }

    let gate = Gate {
        id: format!("gate-{}", uuid::Uuid::new_v4()),
        task_id: task_id.clone(),
        dispatch_id: gate_dispatch_id,
        title,
        reason,
        status: "pending".to_string(),
        decision_note: None,
        created_at_ms: now_ms(),
        resolved_at_ms: None,
    };
    conn.execute(
        "INSERT INTO supervision_gates
           (id, task_id, dispatch_id, title, reason, status, decision_note,
            created_at_ms, resolved_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, NULL, ?7, NULL)",
        params![
            &gate.id,
            &gate.task_id,
            &gate.dispatch_id,
            &gate.title,
            &gate.reason,
            &gate.status,
            gate.created_at_ms
        ],
    )
    .map_err(|e| e.to_string())?;
    update_task(&conn, &task_id, "blocked")?;
    let msg = live_dispatch.as_ref().map(|(id, _, _)| {
        insert_message(
            &conn,
            &task_id,
            Some(id),
            "paused",
            "Worker paused at a checkpoint for a decision gate",
        )
    });
    drop(conn);
    publish_task(&app_handle, &task_id);
    if let Some(Ok(msg)) = msg {
        publish_message(&app_handle, &msg);
    }
    if let Some((id, _, _)) = live_dispatch {
        crate::event_bus::publish(
            "supervision.dispatch",
            serde_json::json!({ "id": id, "task_id": task_id, "status": "paused" }),
        );
    }
    crate::event_bus::publish("supervision.gate", serde_json::json!(gate));
    Ok(gate)
}

#[tauri::command]
pub fn supervision_pause_worker(app_handle: AppHandle, task_id: String) -> Result<(), String> {
    let conn = db_conn(&app_handle)?;
    let dispatch: (String, String) = conn
        .query_row(
            "SELECT id, sub_agent_id FROM supervision_dispatches
             WHERE task_id = ?1 AND status = 'running'
             ORDER BY started_at_ms DESC LIMIT 1",
            params![task_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(|_| "No running worker for this task".to_string())?;
    if !crate::swarm::runner::pause_sub_agent(&dispatch.1) {
        return Err("The worker is no longer running".to_string());
    }
    conn.execute(
        "UPDATE supervision_dispatches SET status = 'paused' WHERE id = ?1",
        params![dispatch.0],
    )
    .map_err(|e| e.to_string())?;
    update_task(&conn, &task_id, "blocked")?;
    let msg = insert_message(
        &conn,
        &task_id,
        Some(&dispatch.0),
        "paused",
        "Worker paused at a checkpoint",
    )?;
    drop(conn);
    publish_task(&app_handle, &task_id);
    publish_message(&app_handle, &msg);
    crate::event_bus::publish(
        "supervision.dispatch",
        serde_json::json!({ "id": dispatch.0, "task_id": task_id, "status": "paused" }),
    );
    Ok(())
}

#[tauri::command]
pub fn supervision_resume_worker(app_handle: AppHandle, task_id: String) -> Result<(), String> {
    let conn = db_conn(&app_handle)?;
    let pending: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM supervision_gates WHERE task_id = ?1 AND status = 'pending'",
            params![task_id],
            |row| row.get(0),
        )
        .unwrap_or(0);
    if pending > 0 {
        return Err("Resolve the decision gate before resuming this worker".to_string());
    }
    let dispatch: (String, String) = conn
        .query_row(
            "SELECT id, sub_agent_id FROM supervision_dispatches
             WHERE task_id = ?1 AND status = 'paused'
             ORDER BY started_at_ms DESC LIMIT 1",
            params![task_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(|_| "No paused worker for this task".to_string())?;
    if !crate::swarm::runner::resume_sub_agent(&dispatch.1) {
        return Err("The worker is no longer running".to_string());
    }
    conn.execute(
        "UPDATE supervision_dispatches SET status = 'running' WHERE id = ?1",
        params![dispatch.0],
    )
    .map_err(|e| e.to_string())?;
    update_task(&conn, &task_id, "running")?;
    let msg = insert_message(
        &conn,
        &task_id,
        Some(&dispatch.0),
        "resumed",
        "Worker resumed from its checkpoint",
    )?;
    drop(conn);
    publish_task(&app_handle, &task_id);
    publish_message(&app_handle, &msg);
    crate::event_bus::publish(
        "supervision.dispatch",
        serde_json::json!({ "id": dispatch.0, "task_id": task_id, "status": "running" }),
    );
    Ok(())
}

#[tauri::command]
pub fn supervision_resolve_gate(
    app_handle: AppHandle,
    gate_id: String,
    approved: bool,
    note: Option<String>,
) -> Result<Gate, String> {
    let mut conn = db_conn(&app_handle)?;
    let gate: Gate = conn
        .query_row(
            "SELECT id, task_id, dispatch_id, title, reason, status, decision_note,
                    created_at_ms, resolved_at_ms
             FROM supervision_gates WHERE id = ?1",
            params![gate_id],
            row_gate,
        )
        .map_err(|e| e.to_string())?;
    if gate.status != "pending" {
        return Err("Gate is already resolved".to_string());
    }
    let status = if approved { "approved" } else { "denied" };
    conn.execute(
        "UPDATE supervision_gates SET status = ?2, decision_note = ?3, resolved_at_ms = ?4
         WHERE id = ?1",
        params![gate_id, status, note, now_ms()],
    )
    .map_err(|e| e.to_string())?;

    let mut settled_for_publish: Option<Settlement> = None;
    if let Some(dispatch_id) = gate.dispatch_id.as_deref() {
        let dispatch_info: Option<(String, String)> = conn
            .query_row(
                "SELECT sub_agent_id, status FROM supervision_dispatches WHERE id = ?1",
                params![dispatch_id],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        if approved {
            if let Some((sub_agent_id, _)) = dispatch_info.as_ref() {
                if crate::swarm::runner::resume_sub_agent(sub_agent_id) {
                    conn.execute(
                        "UPDATE supervision_dispatches SET status = 'running' WHERE id = ?1",
                        params![dispatch_id],
                    )
                    .map_err(|e| e.to_string())?;
                }
            }
        } else {
            if let Some((sub_agent_id, _)) = dispatch_info.as_ref() {
                crate::swarm::runner::cancel_sub_agent(sub_agent_id);
            }
            let tx = conn.transaction().map_err(|e| e.to_string())?;
            settled_for_publish = settle_dispatch_tx(
                &tx,
                dispatch_id,
                inbox::OUTCOME_CANCELLED,
                None,
                Some("Cancelled by a denied decision gate"),
                &[],
                true,
            )?;
            tx.commit().map_err(|e| e.to_string())?;
        }
    }

    let running: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM supervision_dispatches
             WHERE task_id = ?1 AND status IN ('running', 'paused')",
            params![gate.task_id],
            |row| row.get(0),
        )
        .unwrap_or(0);
    update_task(
        &conn,
        &gate.task_id,
        if approved {
            if running > 0 {
                "running"
            } else {
                "queued"
            }
        } else {
            "failed"
        },
    )?;
    let msg = insert_message(
        &conn,
        &gate.task_id,
        gate.dispatch_id.as_deref(),
        if approved {
            "gate_approved"
        } else {
            "gate_denied"
        },
        &format!(
            "{}: {}{}",
            gate.title,
            if approved { "approved" } else { "denied" },
            note.as_deref()
                .filter(|n| !n.trim().is_empty())
                .map(|n| format!(" - {n}"))
                .unwrap_or_default()
        ),
    )?;
    drop(conn);
    publish_task(&app_handle, &gate.task_id);
    if let Some(settled) = &settled_for_publish {
        publish_dispatch(&app_handle, &settled.dispatch);
        if let Some(message) = settled.message.as_ref() {
            publish_message(&app_handle, message);
        }
        if settled.inbox_enqueued {
            if let Some(thread) = settled.parent_thread_id.as_deref() {
                inbox::spawn_drain_for_parent(&app_handle, thread);
            }
        }
    }
    publish_message(&app_handle, &msg);
    let updated: Gate = {
        let conn = db_conn(&app_handle)?;
        conn.query_row(
            "SELECT id, task_id, dispatch_id, title, reason, status, decision_note,
                    created_at_ms, resolved_at_ms
             FROM supervision_gates WHERE id = ?1",
            params![gate_id],
            row_gate,
        )
        .map_err(|e| e.to_string())?
    };
    crate::event_bus::publish("supervision.gate", serde_json::json!(updated));
    Ok(updated)
}

/// External workers can settle a dispatch with both ids. The bus watcher uses
/// the same path for sub-agents spawned by this process.
#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub fn supervision_worker_done(
    app_handle: AppHandle,
    task_id: String,
    dispatch_id: String,
    success: bool,
    summary: String,
    error: Option<String>,
    changed_files: Option<Vec<String>>,
) -> Result<(), String> {
    let mut conn = db_conn(&app_handle)?;
    let owner: String = conn
        .query_row(
            "SELECT task_id FROM supervision_dispatches WHERE id = ?1",
            params![dispatch_id],
            |row| row.get(0),
        )
        .map_err(|e| e.to_string())?;
    if owner != task_id {
        return Err("dispatch does not belong to that task".to_string());
    }
    let outcome = if success {
        inbox::OUTCOME_COMPLETED
    } else if is_cancel_error(error.as_deref()) {
        inbox::OUTCOME_CANCELLED
    } else {
        inbox::OUTCOME_FAILED
    };
    let files = changed_files.unwrap_or_default();
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    let settled = settle_dispatch_tx(
        &tx,
        &dispatch_id,
        outcome,
        if success {
            Some(summary.as_str())
        } else {
            None
        },
        error.as_deref(),
        &files,
        true,
    )?;
    tx.commit().map_err(|e| e.to_string())?;
    drop(conn);
    if let Some(settled) = settled {
        publish_settlement(&app_handle, &settled);
    }
    Ok(())
}

/// Cancel a supervised task: stop its live workers, settle their dispatches as
/// cancelled and drop pending parent deliveries so no stale result wakes the
/// thread afterwards.
#[tauri::command]
pub fn supervision_cancel_task(app_handle: AppHandle, task_id: String) -> Result<(), String> {
    cancel_task(&app_handle, &task_id)
}

/// Delivery rows for the Supervisor, newest first. `failed` rows carry the
/// reason the parent was never woken in `last_error`.
#[tauri::command]
pub fn supervision_inbox(
    app_handle: AppHandle,
    project_dir: Option<String>,
    parent_thread_id: Option<String>,
    limit: Option<i64>,
) -> Result<Vec<InboxEntry>, String> {
    inbox::inbox_entries(
        &app_handle,
        project_dir.as_deref(),
        parent_thread_id.as_deref(),
        limit,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_conn() -> rusqlite::Connection {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        ensure_schema_conn(&conn).unwrap();
        conn
    }

    fn seed_task(conn: &rusqlite::Connection, id: &str, thread: Option<&str>, run: Option<&str>) {
        conn.execute(
            "INSERT INTO supervision_tasks
               (id, project_dir, parent_thread_id, parent_run_id, title, description, kind, status,
                worktree, created_at_ms, updated_at_ms)
             VALUES (?1, '/proj', ?2, ?3, 'title', 'desc', 'edit', 'running', NULL, 1, 1)",
            params![id, thread, run],
        )
        .unwrap();
    }

    fn seed_dispatch(conn: &rusqlite::Connection, id: &str, task_id: &str, sub_id: &str) {
        conn.execute(
            "INSERT INTO supervision_dispatches
               (id, task_id, sub_agent_id, worktree, status, started_at_ms, ended_at_ms,
                summary, error, changed_files_json)
             VALUES (?1, ?2, ?3, NULL, 'running', 1, NULL, NULL, NULL, '[]')",
            params![id, task_id, sub_id],
        )
        .unwrap();
    }

    #[test]
    fn worker_done_body_carries_both_ids() {
        let task = "task-1";
        let dispatch = "dispatch-2";
        let body = format!("worker_done task={} dispatch={}", task, dispatch);
        assert!(body.contains(task));
        assert!(body.contains(dispatch));
    }

    #[test]
    fn settle_writes_one_message_and_one_inbox_entry_even_when_replayed() {
        let conn = test_conn();
        seed_task(&conn, "task-1", Some("thread-1"), Some("run-1"));
        seed_dispatch(&conn, "dispatch-1", "task-1", "sub-1");

        let tx = conn.unchecked_transaction().unwrap();
        let settled = settle_dispatch_tx(
            &tx,
            "dispatch-1",
            inbox::OUTCOME_COMPLETED,
            Some("all done"),
            None,
            &["src/a.rs".to_string()],
            true,
        )
        .unwrap()
        .unwrap();
        tx.commit().unwrap();
        assert_eq!(settled.dispatch.status, "completed");
        assert_eq!(settled.dispatch.summary.as_deref(), Some("all done"));
        assert!(settled.message.is_some());
        assert!(settled.inbox_enqueued);

        // Replay: dispatch is terminal, so nothing new is written.
        let tx = conn.unchecked_transaction().unwrap();
        let replay = settle_dispatch_tx(
            &tx,
            "dispatch-1",
            inbox::OUTCOME_COMPLETED,
            Some("all done"),
            None,
            &[],
            true,
        )
        .unwrap();
        tx.commit().unwrap();
        assert!(replay.is_none());

        let messages: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM supervision_messages WHERE kind = 'worker_done'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(messages, 1);
        let inbox_rows: i64 = conn
            .query_row("SELECT COUNT(*) FROM supervision_inbox", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(inbox_rows, 1);
        let entry = inbox::entry_by_dispatch_conn(&conn, "dispatch-1")
            .unwrap()
            .unwrap();
        assert_eq!(entry.parent_thread_id.as_deref(), Some("thread-1"));
        assert_eq!(entry.parent_run_id.as_deref(), Some("run-1"));
        assert_eq!(entry.status, inbox::STATUS_PENDING);
        assert_eq!(entry.outcome, inbox::OUTCOME_COMPLETED);
        assert_eq!(entry.changed_files, vec!["src/a.rs".to_string()]);
    }

    #[test]
    fn cancelled_settlement_marks_inbox_outcome_cancelled() {
        let conn = test_conn();
        seed_task(&conn, "task-1", Some("thread-1"), Some("run-1"));
        seed_dispatch(&conn, "dispatch-1", "task-1", "sub-1");
        let tx = conn.unchecked_transaction().unwrap();
        let settled = settle_dispatch_tx(
            &tx,
            "dispatch-1",
            inbox::OUTCOME_CANCELLED,
            None,
            Some(crate::swarm::sub_agent::CANCEL_ERROR),
            &[],
            true,
        )
        .unwrap()
        .unwrap();
        tx.commit().unwrap();
        assert_eq!(settled.dispatch.status, "failed");
        assert_eq!(settled.message.as_ref().unwrap().kind, "worker_cancelled");
        let entry = inbox::entry_by_dispatch_conn(&conn, "dispatch-1")
            .unwrap()
            .unwrap();
        assert_eq!(entry.outcome, inbox::OUTCOME_CANCELLED);
        assert_eq!(entry.status, inbox::STATUS_PENDING);
    }

    #[test]
    fn scoped_worker_lookup_filters_by_parent_thread_run_and_sub_agent() {
        let conn = test_conn();
        seed_task(&conn, "task-a", Some("thread-1"), Some("run-1"));
        seed_task(&conn, "task-b", Some("thread-1"), Some("run-2"));
        seed_task(&conn, "task-c", Some("thread-2"), Some("run-3"));
        seed_dispatch(&conn, "dispatch-a", "task-a", "sub-a");
        seed_dispatch(&conn, "dispatch-b", "task-b", "sub-b");
        seed_dispatch(&conn, "dispatch-c", "task-c", "sub-c");

        let by_thread = workers_for_parent_thread_conn(&conn, "thread-1").unwrap();
        assert_eq!(by_thread.len(), 2);
        assert!(by_thread
            .iter()
            .all(|w| w.task.parent_thread_id.as_deref() == Some("thread-1")));

        let by_run = workers_for_parent_run_conn(&conn, "run-2").unwrap();
        assert_eq!(by_run.len(), 1);
        assert_eq!(by_run[0].dispatch.id, "dispatch-b");

        let by_sub = worker_for_sub_agent_conn(&conn, "sub-c").unwrap().unwrap();
        assert_eq!(by_sub.task.id, "task-c");
        assert_eq!(by_sub.dispatch.id, "dispatch-c");

        let active = active_worker_for_task_conn(&conn, "task-a")
            .unwrap()
            .unwrap();
        assert_eq!(active.id, "dispatch-a");
        assert_eq_dispatch_count(&conn, "task-a", 1);
    }

    fn assert_eq_dispatch_count(conn: &rusqlite::Connection, task_id: &str, expected: usize) {
        assert_eq!(task_dispatches_conn(conn, task_id).unwrap().len(), expected);
    }

    #[test]
    fn is_cancel_error_recognises_runner_cancel_and_gate_denial() {
        assert!(is_cancel_error(Some("cancelled")));
        assert!(is_cancel_error(Some("Cancelled by a denied decision gate")));
        assert!(!is_cancel_error(Some("boom")));
        assert!(!is_cancel_error(None));
    }

    #[test]
    fn steer_kind_is_explicit_only() {
        assert!(is_steer_kind("steer"));
        assert!(is_steer_kind(" STEER "));
        assert!(is_steer_kind("steer_worker"));
        assert!(!is_steer_kind("status"));
        assert!(!is_steer_kind("question"));
    }

    #[test]
    fn steer_target_validates_task_ownership_and_live_status() {
        let conn = test_conn();
        seed_task(&conn, "task-1", Some("thread-1"), Some("run-1"));
        seed_task(&conn, "task-2", Some("thread-1"), Some("run-1"));
        seed_dispatch(&conn, "dispatch-1", "task-1", "sub-1");

        // Explicit dispatch id resolves when it belongs to the task.
        let target = steer_target_dispatch_conn(&conn, "task-1", Some("dispatch-1")).unwrap();
        assert_eq!(target.sub_agent_id, "sub-1");
        // No dispatch id resolves the active dispatch.
        let active = steer_target_dispatch_conn(&conn, "task-1", None).unwrap();
        assert_eq!(active.id, "dispatch-1");
        // Mismatched task is rejected before touching the worker registry.
        assert!(steer_target_dispatch_conn(&conn, "task-2", Some("dispatch-1")).is_err());
        // No active worker is rejected.
        assert!(steer_target_dispatch_conn(&conn, "task-2", None).is_err());
        // Terminal dispatch is rejected.
        conn.execute(
            "UPDATE supervision_dispatches SET status = 'completed' WHERE id = 'dispatch-1'",
            [],
        )
        .unwrap();
        assert!(steer_target_dispatch_conn(&conn, "task-1", Some("dispatch-1")).is_err());
        assert!(steer_target_dispatch_conn(&conn, "task-1", None).is_err());
    }

    #[test]
    fn steer_uses_sub_agent_id_control_and_reports_receipt() {
        let conn = test_conn();
        seed_task(&conn, "task-1", Some("thread-1"), Some("run-1"));
        seed_dispatch(&conn, "dispatch-1", "task-1", "sub-steer-test");
        let target = steer_target_dispatch_conn(&conn, "task-1", None).unwrap();
        let control = crate::swarm::runner::install_test_control(&target.sub_agent_id);
        let receipt = crate::swarm::runner::steer_sub_agent(
            &target.sub_agent_id,
            "focus on the failing test",
        )
        .unwrap();
        assert_eq!(receipt.sub_agent_id, "sub-steer-test");
        assert_eq!(receipt.queued, 1);
        assert_eq!(control.pending_steers(), 1);
        // The dispatch id is not a worker control key.
        assert!(crate::swarm::runner::steer_sub_agent(&target.id, "nope").is_err());
        crate::swarm::runner::remove_test_control(&target.sub_agent_id);
        assert!(crate::swarm::runner::steer_sub_agent(&target.sub_agent_id, "late").is_err());
    }
}
