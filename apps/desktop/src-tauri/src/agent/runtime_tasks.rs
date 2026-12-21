//! Durable task graph + autonomous supervisor for Aleph Code.
//!
//! State lives in the user-global database (`runtime_tasks`,
//! `runtime_task_deps`, `runtime_autonomy`, `runtime_autonomy_events`). The
//! tables are additive and created lazily with `CREATE TABLE IF NOT EXISTS`.
//!
//! The supervisor promotes dependency-ready tasks to `ready`, gates dispatch on
//! `max_concurrent` running tasks, and starts either a Crew bot run
//! (`run_bot_by_name_or_id`) or a fresh generic harness session. Task outcome
//! reconciliation checks the live harness session registry and, when the
//! session is no longer live, the durable `haru_crew_tasks` row. If neither
//! source has a terminal outcome the task is deliberately left `running`: a
//! session may still be starting or its persisted `session.meta` row may be
//! the only remaining record, and marking it failed would be a false outcome.

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

const TASK_COLUMNS: &str = "id, project_dir, thread_id, parent_id, title, prompt, status, \
    priority, assigned_bot_id, session_id, result, evidence, error, created_at_ms, \
    updated_at_ms, started_at_ms, ended_at_ms";
const AUTONOMY_COLUMNS: &str = "id, project_dir, objective, status, max_concurrent, \
    last_tick_at_ms, created_at_ms, updated_at_ms";

const EVENT_RETENTION_PER_AUTONOMY: i64 = 200;
const EVENT_RETENTION_GLOBAL: i64 = 2000;
const SCHEDULER_INTERVAL_SECS: u64 = 15;

// -- Public types ------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RuntimeTask {
    pub id: String,
    pub project_dir: String,
    pub thread_id: Option<String>,
    pub parent_id: Option<String>,
    pub title: String,
    pub prompt: String,
    pub status: String,
    pub priority: i64,
    pub assigned_bot_id: Option<String>,
    pub session_id: Option<String>,
    pub result: Option<String>,
    pub evidence: Option<String>,
    pub error: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub started_at_ms: Option<i64>,
    pub ended_at_ms: Option<i64>,
    #[serde(default)]
    pub depends_on: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct RuntimeTaskInput {
    pub project_dir: String,
    pub title: String,
    pub prompt: String,
    #[serde(default)]
    pub parent_id: Option<String>,
    #[serde(default)]
    pub thread_id: Option<String>,
    #[serde(default)]
    pub assigned_bot_id: Option<String>,
    #[serde(default)]
    pub priority: Option<i64>,
    #[serde(default)]
    pub depends_on: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct RuntimeTaskPatch {
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub prompt: Option<String>,
    #[serde(default)]
    pub priority: Option<i64>,
    #[serde(default)]
    pub assigned_bot_id: Option<String>,
    #[serde(default)]
    pub result: Option<String>,
    #[serde(default)]
    pub evidence: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RuntimeAutonomy {
    pub id: String,
    pub project_dir: String,
    pub objective: String,
    pub status: String,
    pub max_concurrent: u32,
    pub last_tick_at_ms: Option<i64>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RuntimeAutonomyEvent {
    pub id: String,
    pub autonomy_id: String,
    pub task_id: Option<String>,
    pub kind: String,
    pub detail_json: Option<String>,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct RuntimeTickReport {
    pub ticked_at_ms: i64,
    pub autonomies: usize,
    pub reconciled: Vec<String>,
    pub promoted: Vec<String>,
    pub dispatched: Vec<String>,
    pub failed: Vec<String>,
}

// -- Pure helpers ------------------------------------------------------------

pub fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

pub fn is_valid_task_status(status: &str) -> bool {
    matches!(
        status,
        "queued" | "ready" | "running" | "blocked" | "completed" | "failed" | "cancelled"
    )
}

pub fn is_valid_autonomy_status(status: &str) -> bool {
    matches!(status, "active" | "paused" | "completed")
}

/// Validate a task status transition. Same-status updates are no-ops and
/// allowed. Terminal `completed` is closed; `failed`/`cancelled` may be retried
/// by moving back to `queued`/`ready`.
pub fn can_transition_task_status(from: &str, to: &str) -> bool {
    if !is_valid_task_status(from) || !is_valid_task_status(to) {
        return false;
    }
    if from == to {
        return true;
    }
    match from {
        "queued" => matches!(
            to,
            "ready" | "blocked" | "running" | "completed" | "cancelled" | "failed"
        ),
        "ready" => matches!(
            to,
            "queued" | "blocked" | "running" | "completed" | "cancelled" | "failed"
        ),
        "blocked" => matches!(
            to,
            "queued" | "ready" | "completed" | "cancelled" | "failed"
        ),
        "running" => matches!(to, "completed" | "failed" | "cancelled" | "blocked"),
        "completed" => false,
        "failed" | "cancelled" => matches!(to, "queued" | "ready"),
        _ => false,
    }
}

/// `edges` are `(task_id, depends_on_task_id)` pairs. Adding
/// `task_id -> depends_on_task_id` creates a cycle when `task_id` is already
/// reachable from `depends_on_task_id` (or when it is a self-edge).
pub fn would_create_dependency_cycle(
    edges: &[(String, String)],
    task_id: &str,
    depends_on_task_id: &str,
) -> bool {
    if task_id == depends_on_task_id {
        return true;
    }
    let mut adjacency: HashMap<&str, Vec<&str>> = HashMap::new();
    for (task, dep) in edges {
        adjacency
            .entry(task.as_str())
            .or_default()
            .push(dep.as_str());
    }
    let mut stack = vec![depends_on_task_id];
    let mut visited: HashSet<&str> = HashSet::new();
    while let Some(current) = stack.pop() {
        if current == task_id {
            return true;
        }
        if !visited.insert(current) {
            continue;
        }
        if let Some(next) = adjacency.get(current) {
            for candidate in next {
                if !visited.contains(candidate) {
                    stack.push(candidate);
                }
            }
        }
    }
    false
}

/// True when the dependency graph itself contains a cycle.
pub fn has_dependency_cycle(edges: &[(String, String)]) -> bool {
    edges
        .iter()
        .any(|(task, dep)| would_create_dependency_cycle(edges, task, dep))
}

/// Sort eligible tasks by priority descending, creation time ascending, id
/// ascending. `depends_on` must be populated on each task.
pub fn select_ready_tasks(tasks: &[RuntimeTask], limit: Option<usize>) -> Vec<RuntimeTask> {
    let completed: HashSet<&str> = tasks
        .iter()
        .filter(|task| task.status == "completed")
        .map(|task| task.id.as_str())
        .collect();
    let mut ready: Vec<RuntimeTask> = tasks
        .iter()
        .filter(|task| matches!(task.status.as_str(), "queued" | "blocked" | "ready"))
        .filter(|task| {
            task.depends_on
                .iter()
                .all(|dep| completed.contains(dep.as_str()))
        })
        .cloned()
        .collect();
    sort_ready_tasks(&mut ready);
    if let Some(limit) = limit {
        ready.truncate(limit);
    }
    ready
}

fn sort_ready_tasks(tasks: &mut [RuntimeTask]) {
    tasks.sort_by(|a, b| {
        b.priority
            .cmp(&a.priority)
            .then_with(|| a.created_at_ms.cmp(&b.created_at_ms))
            .then_with(|| a.id.cmp(&b.id))
    });
}

/// Queued/blocked task ids whose dependencies are all completed, in dispatch
/// order.
pub fn promotable_task_ids(tasks: &[RuntimeTask]) -> Vec<String> {
    let completed: HashSet<&str> = tasks
        .iter()
        .filter(|task| task.status == "completed")
        .map(|task| task.id.as_str())
        .collect();
    let mut promotable: Vec<RuntimeTask> = tasks
        .iter()
        .filter(|task| matches!(task.status.as_str(), "queued" | "blocked"))
        .filter(|task| {
            task.depends_on
                .iter()
                .all(|dep| completed.contains(dep.as_str()))
        })
        .cloned()
        .collect();
    sort_ready_tasks(&mut promotable);
    promotable.into_iter().map(|task| task.id).collect()
}

/// Available dispatch slots given the running count. A zero cap is treated as
/// one so a misconfigured autonomy still makes progress.
pub fn available_dispatch_slots(max_concurrent: u32, running_count: usize) -> usize {
    let cap = max_concurrent.max(1) as usize;
    cap.saturating_sub(running_count)
}

/// Take the highest-priority ready tasks that fit in the concurrency budget.
pub fn select_dispatch_batch(
    ready: &[RuntimeTask],
    running_count: usize,
    max_concurrent: u32,
) -> Vec<RuntimeTask> {
    let slots = available_dispatch_slots(max_concurrent, running_count);
    ready.iter().take(slots).cloned().collect()
}

// -- Schema ------------------------------------------------------------------

pub fn ensure_runtime_task_schema(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS runtime_tasks (
            id TEXT PRIMARY KEY,
            project_dir TEXT NOT NULL,
            thread_id TEXT,
            parent_id TEXT,
            title TEXT NOT NULL,
            prompt TEXT NOT NULL,
            status TEXT NOT NULL DEFAULT 'queued',
            priority INTEGER NOT NULL DEFAULT 0,
            assigned_bot_id TEXT,
            session_id TEXT,
            result TEXT,
            evidence TEXT,
            error TEXT,
            created_at_ms INTEGER NOT NULL,
            updated_at_ms INTEGER NOT NULL,
            started_at_ms INTEGER,
            ended_at_ms INTEGER
        );
        CREATE TABLE IF NOT EXISTS runtime_task_deps (
            task_id TEXT NOT NULL,
            depends_on_task_id TEXT NOT NULL,
            created_at_ms INTEGER NOT NULL,
            PRIMARY KEY(task_id, depends_on_task_id)
        );
        CREATE TABLE IF NOT EXISTS runtime_autonomy (
            id TEXT PRIMARY KEY,
            project_dir TEXT NOT NULL,
            objective TEXT NOT NULL,
            status TEXT NOT NULL DEFAULT 'active',
            max_concurrent INTEGER NOT NULL DEFAULT 2,
            last_tick_at_ms INTEGER,
            created_at_ms INTEGER NOT NULL,
            updated_at_ms INTEGER NOT NULL
        );
        CREATE TABLE IF NOT EXISTS runtime_autonomy_events (
            id TEXT PRIMARY KEY,
            autonomy_id TEXT NOT NULL,
            task_id TEXT,
            kind TEXT NOT NULL,
            detail_json TEXT,
            created_at_ms INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_runtime_tasks_project_status
            ON runtime_tasks(project_dir, status);
        CREATE INDEX IF NOT EXISTS idx_runtime_tasks_status_priority
            ON runtime_tasks(status, priority DESC, created_at_ms ASC);
        CREATE INDEX IF NOT EXISTS idx_runtime_task_deps_dep
            ON runtime_task_deps(depends_on_task_id);
        CREATE INDEX IF NOT EXISTS idx_runtime_autonomy_status
            ON runtime_autonomy(status);
        CREATE INDEX IF NOT EXISTS idx_runtime_autonomy_events_autonomy
            ON runtime_autonomy_events(autonomy_id, created_at_ms DESC);",
    )
    .map_err(|e| e.to_string())
}

fn db_conn(app: &tauri::AppHandle) -> Result<crate::db::DbPooledConn, String> {
    let conn = crate::db::get_global_db_connection(app)?;
    ensure_runtime_task_schema(&conn)?;
    Ok(conn)
}

// -- Row mapping / loading ---------------------------------------------------

fn row_to_task(row: &rusqlite::Row<'_>) -> rusqlite::Result<RuntimeTask> {
    Ok(RuntimeTask {
        id: row.get(0)?,
        project_dir: row.get(1)?,
        thread_id: row.get(2)?,
        parent_id: row.get(3)?,
        title: row.get(4)?,
        prompt: row.get(5)?,
        status: row.get(6)?,
        priority: row.get(7)?,
        assigned_bot_id: row.get(8)?,
        session_id: row.get(9)?,
        result: row.get(10)?,
        evidence: row.get(11)?,
        error: row.get(12)?,
        created_at_ms: row.get(13)?,
        updated_at_ms: row.get(14)?,
        started_at_ms: row.get(15)?,
        ended_at_ms: row.get(16)?,
        depends_on: Vec::new(),
    })
}

fn row_to_autonomy(row: &rusqlite::Row<'_>) -> rusqlite::Result<RuntimeAutonomy> {
    Ok(RuntimeAutonomy {
        id: row.get(0)?,
        project_dir: row.get(1)?,
        objective: row.get(2)?,
        status: row.get(3)?,
        max_concurrent: row.get::<_, i64>(4)?.max(1) as u32,
        last_tick_at_ms: row.get(5)?,
        created_at_ms: row.get(6)?,
        updated_at_ms: row.get(7)?,
    })
}

fn row_to_event(row: &rusqlite::Row<'_>) -> rusqlite::Result<RuntimeAutonomyEvent> {
    Ok(RuntimeAutonomyEvent {
        id: row.get(0)?,
        autonomy_id: row.get(1)?,
        task_id: row.get(2)?,
        kind: row.get(3)?,
        detail_json: row.get(4)?,
        created_at_ms: row.get(5)?,
    })
}

fn attach_dependencies(conn: &Connection, tasks: &mut [RuntimeTask]) -> Result<(), String> {
    for task in tasks {
        let task_id = task.id.clone();
        let mut stmt = conn
            .prepare(
                "SELECT depends_on_task_id FROM runtime_task_deps
                  WHERE task_id = ?1
                  ORDER BY created_at_ms ASC, depends_on_task_id ASC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![&task_id], |row| row.get::<_, String>(0))
            .map_err(|e| e.to_string())?;
        let mut deps = Vec::new();
        for row in rows {
            deps.push(row.map_err(|e| e.to_string())?);
        }
        task.depends_on = deps;
    }
    Ok(())
}

pub fn get_task_in(conn: &Connection, id: &str) -> Result<Option<RuntimeTask>, String> {
    let sql = format!("SELECT {} FROM runtime_tasks WHERE id = ?1", TASK_COLUMNS);
    let mut task = conn
        .query_row(&sql, params![id], row_to_task)
        .optional()
        .map_err(|e| e.to_string())?;
    if let Some(task) = task.as_mut() {
        let task_id = task.id.clone();
        let mut stmt = conn
            .prepare(
                "SELECT depends_on_task_id FROM runtime_task_deps
                  WHERE task_id = ?1
                  ORDER BY created_at_ms ASC, depends_on_task_id ASC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![&task_id], |row| row.get::<_, String>(0))
            .map_err(|e| e.to_string())?;
        let mut deps = Vec::new();
        for row in rows {
            deps.push(row.map_err(|e| e.to_string())?);
        }
        task.depends_on = deps;
    }
    Ok(task)
}

fn load_all_tasks_for_project(
    conn: &Connection,
    project_dir: &str,
) -> Result<Vec<RuntimeTask>, String> {
    let sql = format!(
        "SELECT {} FROM runtime_tasks
          WHERE project_dir = ?1
          ORDER BY priority DESC, created_at_ms ASC, id ASC",
        TASK_COLUMNS
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let mut tasks: Vec<RuntimeTask> = stmt
        .query_map(params![project_dir], row_to_task)
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    drop(stmt);
    attach_dependencies(conn, &mut tasks)?;
    Ok(tasks)
}

fn normalize_required(value: &str, label: &str) -> Result<String, String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(format!("{label} is required."));
    }
    Ok(trimmed.to_string())
}

fn normalize_optional_id(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

fn clean_error(error: Option<String>) -> Option<String> {
    error
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

// -- Task CRUD ---------------------------------------------------------------

pub fn create_task_in(conn: &Connection, input: RuntimeTaskInput) -> Result<RuntimeTask, String> {
    let project_dir = normalize_required(&input.project_dir, "project_dir")?;
    let title = normalize_required(&input.title, "title")?;
    let prompt = normalize_required(&input.prompt, "prompt")?;
    let parent_id = normalize_optional_id(input.parent_id.as_deref());
    let thread_id = normalize_optional_id(input.thread_id.as_deref());
    let assigned_bot_id = normalize_optional_id(input.assigned_bot_id.as_deref());

    if let Some(parent_id) = parent_id.as_deref() {
        let exists: Option<String> = conn
            .query_row(
                "SELECT id FROM runtime_tasks WHERE id = ?1",
                params![parent_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        if exists.is_none() {
            return Err(format!("Parent task '{parent_id}' does not exist."));
        }
    }

    let mut depends_on = Vec::new();
    let mut seen_deps = HashSet::new();
    for dep in input.depends_on {
        let dep = dep.trim().to_string();
        if dep.is_empty() || !seen_deps.insert(dep.clone()) {
            continue;
        }
        let dep_status: Option<String> = conn
            .query_row(
                "SELECT status FROM runtime_tasks WHERE id = ?1",
                params![&dep],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        if dep_status.is_none() {
            return Err(format!("Dependency task '{dep}' does not exist."));
        }
        depends_on.push(dep);
    }

    let all_deps_completed = if depends_on.is_empty() {
        true
    } else {
        let mut all_completed = true;
        for dep in &depends_on {
            let status: Option<String> = conn
                .query_row(
                    "SELECT status FROM runtime_tasks WHERE id = ?1",
                    params![dep],
                    |row| row.get(0),
                )
                .optional()
                .map_err(|e| e.to_string())?;
            if status.as_deref() != Some("completed") {
                all_completed = false;
                break;
            }
        }
        all_completed
    };

    let id = uuid::Uuid::new_v4().to_string();
    let status = if all_deps_completed {
        "ready"
    } else {
        "blocked"
    };
    let priority = input.priority.unwrap_or(0);
    let now = now_ms();

    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    tx.execute(
        "INSERT INTO runtime_tasks
            (id, project_dir, thread_id, parent_id, title, prompt, status, priority,
             assigned_bot_id, session_id, result, evidence, error, created_at_ms,
             updated_at_ms, started_at_ms, ended_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, NULL, NULL, NULL, NULL, ?10, ?10, NULL, NULL)",
        params![
            &id,
            &project_dir,
            thread_id.as_deref(),
            parent_id.as_deref(),
            &title,
            &prompt,
            status,
            priority,
            assigned_bot_id.as_deref(),
            now,
        ],
    )
    .map_err(|e| e.to_string())?;
    for dep in &depends_on {
        tx.execute(
            "INSERT OR IGNORE INTO runtime_task_deps
                (task_id, depends_on_task_id, created_at_ms)
             VALUES (?1, ?2, ?3)",
            params![&id, dep, now],
        )
        .map_err(|e| e.to_string())?;
    }
    tx.commit().map_err(|e| e.to_string())?;

    get_task_in(conn, &id)?.ok_or_else(|| "Created task could not be read back.".to_string())
}

pub fn update_task_in(
    conn: &Connection,
    id: &str,
    patch: RuntimeTaskPatch,
) -> Result<RuntimeTask, String> {
    let current = get_task_in(conn, id)?.ok_or_else(|| format!("Task '{id}' not found."))?;
    let now = now_ms();

    let mut next_status = current.status.clone();
    if let Some(status) = patch.status.as_deref() {
        let status = status.trim().to_ascii_lowercase();
        if !is_valid_task_status(&status) {
            return Err(format!("Invalid task status '{status}'."));
        }
        if !can_transition_task_status(&current.status, &status) {
            return Err(format!(
                "Invalid task status transition: {} -> {}.",
                current.status, status
            ));
        }
        next_status = status;
    }

    let title = match patch.title.as_deref() {
        Some(value) => normalize_required(value, "title")?,
        None => current.title.clone(),
    };
    let prompt = match patch.prompt.as_deref() {
        Some(value) => normalize_required(value, "prompt")?,
        None => current.prompt.clone(),
    };
    let priority = patch.priority.unwrap_or(current.priority);
    let assigned_bot_id = match patch.assigned_bot_id.as_deref() {
        Some(value) => normalize_optional_id(Some(value)),
        None => current.assigned_bot_id.clone(),
    };
    let result = patch.result.or(current.result.clone());
    let evidence = patch.evidence.or(current.evidence.clone());
    let error = patch.error.or(current.error.clone());

    let status_changed = next_status != current.status;
    let (started_at_ms, ended_at_ms) = if !status_changed {
        (current.started_at_ms, current.ended_at_ms)
    } else {
        match next_status.as_str() {
            "running" => (current.started_at_ms.or(Some(now)), None),
            "completed" | "failed" | "cancelled" => (current.started_at_ms, Some(now)),
            "queued" | "ready" => (None, None),
            "blocked" => (current.started_at_ms, None),
            _ => (current.started_at_ms, current.ended_at_ms),
        }
    };

    conn.execute(
        "UPDATE runtime_tasks
            SET status = ?1, title = ?2, prompt = ?3, priority = ?4,
                assigned_bot_id = ?5, result = ?6, evidence = ?7, error = ?8,
                updated_at_ms = ?9, started_at_ms = ?10, ended_at_ms = ?11
          WHERE id = ?12",
        params![
            &next_status,
            &title,
            &prompt,
            priority,
            assigned_bot_id.as_deref(),
            result.as_deref(),
            evidence.as_deref(),
            error.as_deref(),
            now,
            started_at_ms,
            ended_at_ms,
            id,
        ],
    )
    .map_err(|e| e.to_string())?;

    get_task_in(conn, id)?.ok_or_else(|| format!("Task '{id}' could not be read back."))
}

pub fn list_tasks_in(
    conn: &Connection,
    project_dir: Option<&str>,
    status: Option<&str>,
    limit: Option<usize>,
) -> Result<Vec<RuntimeTask>, String> {
    let project_dir = normalize_optional_id(project_dir);
    let status = match status.map(str::trim).filter(|value| !value.is_empty()) {
        Some(status) => {
            let status = status.to_ascii_lowercase();
            if !is_valid_task_status(&status) {
                return Err(format!("Invalid task status '{status}'."));
            }
            Some(status)
        }
        None => None,
    };
    let limit = limit.map(|value| value as i64).unwrap_or(-1);
    let sql = format!(
        "SELECT {} FROM runtime_tasks
          WHERE (?1 IS NULL OR project_dir = ?1)
            AND (?2 IS NULL OR status = ?2)
          ORDER BY priority DESC, created_at_ms ASC, id ASC
          LIMIT ?3",
        TASK_COLUMNS
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let mut tasks: Vec<RuntimeTask> = stmt
        .query_map(
            params![project_dir.as_deref(), status.as_deref(), limit],
            row_to_task,
        )
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    drop(stmt);
    attach_dependencies(conn, &mut tasks)?;
    Ok(tasks)
}

pub fn delete_task_in(conn: &Connection, id: &str) -> Result<bool, String> {
    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    tx.execute(
        "DELETE FROM runtime_task_deps WHERE task_id = ?1 OR depends_on_task_id = ?1",
        params![id],
    )
    .map_err(|e| e.to_string())?;
    let changed = tx
        .execute("DELETE FROM runtime_tasks WHERE id = ?1", params![id])
        .map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(changed > 0)
}

pub fn add_dependency_in(
    conn: &Connection,
    task_id: &str,
    depends_on_task_id: &str,
) -> Result<bool, String> {
    let task_id = task_id.trim();
    let depends_on_task_id = depends_on_task_id.trim();
    if task_id.is_empty() || depends_on_task_id.is_empty() {
        return Err("task_id and depends_on_task_id are required.".to_string());
    }
    if task_id == depends_on_task_id {
        return Err("A task cannot depend on itself.".to_string());
    }
    let task_status: Option<String> = conn
        .query_row(
            "SELECT status FROM runtime_tasks WHERE id = ?1",
            params![task_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    let Some(task_status) = task_status else {
        return Err(format!("Task '{task_id}' not found."));
    };
    let dep_status: Option<String> = conn
        .query_row(
            "SELECT status FROM runtime_tasks WHERE id = ?1",
            params![depends_on_task_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    let Some(dep_status) = dep_status else {
        return Err(format!("Dependency task '{depends_on_task_id}' not found."));
    };

    let already: Option<i64> = conn
        .query_row(
            "SELECT 1 FROM runtime_task_deps WHERE task_id = ?1 AND depends_on_task_id = ?2",
            params![task_id, depends_on_task_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    if already.is_some() {
        return Ok(false);
    }

    let mut stmt = conn
        .prepare("SELECT task_id, depends_on_task_id FROM runtime_task_deps")
        .map_err(|e| e.to_string())?;
    let edges: Vec<(String, String)> = stmt
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    drop(stmt);
    if would_create_dependency_cycle(&edges, task_id, depends_on_task_id) {
        return Err(format!(
            "Dependency would create a cycle: '{task_id}' cannot depend on '{depends_on_task_id}'."
        ));
    }

    let now = now_ms();
    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    tx.execute(
        "INSERT INTO runtime_task_deps (task_id, depends_on_task_id, created_at_ms)
         VALUES (?1, ?2, ?3)",
        params![task_id, depends_on_task_id, now],
    )
    .map_err(|e| e.to_string())?;
    if matches!(task_status.as_str(), "queued" | "ready" | "blocked") && dep_status != "completed" {
        tx.execute(
            "UPDATE runtime_tasks SET status = 'blocked', updated_at_ms = ?1
              WHERE id = ?2 AND status IN ('queued', 'ready', 'blocked')",
            params![now, task_id],
        )
        .map_err(|e| e.to_string())?;
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(true)
}

pub fn ready_tasks_in(
    conn: &Connection,
    project_dir: &str,
    limit: Option<usize>,
) -> Result<Vec<RuntimeTask>, String> {
    let tasks = load_all_tasks_for_project(conn, project_dir)?;
    Ok(select_ready_tasks(&tasks, limit))
}

// -- Autonomy CRUD -----------------------------------------------------------

fn append_event_in(
    conn: &Connection,
    autonomy_id: &str,
    task_id: Option<&str>,
    kind: &str,
    detail: serde_json::Value,
) -> Result<(), String> {
    let id = uuid::Uuid::new_v4().to_string();
    let now = now_ms();
    let detail_json = detail.to_string();
    conn.execute(
        "INSERT INTO runtime_autonomy_events
            (id, autonomy_id, task_id, kind, detail_json, created_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![&id, autonomy_id, task_id, kind, detail_json, now],
    )
    .map_err(|e| e.to_string())?;
    conn.execute(
        "DELETE FROM runtime_autonomy_events
          WHERE autonomy_id = ?1
            AND id NOT IN (
                SELECT id FROM runtime_autonomy_events
                 WHERE autonomy_id = ?1
                 ORDER BY created_at_ms DESC, id DESC
                 LIMIT ?2
            )",
        params![autonomy_id, EVENT_RETENTION_PER_AUTONOMY],
    )
    .map_err(|e| e.to_string())?;
    conn.execute(
        "DELETE FROM runtime_autonomy_events
          WHERE id NOT IN (
              SELECT id FROM runtime_autonomy_events
               ORDER BY created_at_ms DESC, id DESC
               LIMIT ?1
          )",
        params![EVENT_RETENTION_GLOBAL],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

pub fn list_events_in(
    conn: &Connection,
    autonomy_id: &str,
    limit: Option<usize>,
) -> Result<Vec<RuntimeAutonomyEvent>, String> {
    let limit = limit.map(|value| value as i64).unwrap_or(200);
    let mut stmt = conn
        .prepare(
            "SELECT id, autonomy_id, task_id, kind, detail_json, created_at_ms
               FROM runtime_autonomy_events
              WHERE autonomy_id = ?1
              ORDER BY created_at_ms DESC, id DESC
              LIMIT ?2",
        )
        .map_err(|e| e.to_string())?;
    let events = stmt
        .query_map(params![autonomy_id, limit], row_to_event)
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    Ok(events)
}

pub fn create_autonomy_in(
    conn: &Connection,
    project_dir: &str,
    objective: &str,
    max_concurrent: Option<u32>,
) -> Result<RuntimeAutonomy, String> {
    let project_dir = normalize_required(project_dir, "project_dir")?;
    let objective = normalize_required(objective, "objective")?;
    let max_concurrent = max_concurrent.unwrap_or(2).max(1);
    let id = uuid::Uuid::new_v4().to_string();
    let now = now_ms();
    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    tx.execute(
        "INSERT INTO runtime_autonomy
            (id, project_dir, objective, status, max_concurrent, last_tick_at_ms,
             created_at_ms, updated_at_ms)
         VALUES (?1, ?2, ?3, 'active', ?4, NULL, ?5, ?5)",
        params![&id, &project_dir, &objective, max_concurrent, now],
    )
    .map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())?;
    append_event_in(
        conn,
        &id,
        None,
        "created",
        serde_json::json!({
            "project_dir": project_dir,
            "objective": objective,
            "max_concurrent": max_concurrent,
        }),
    )?;
    get_autonomy_in(conn, &id)?
        .ok_or_else(|| "Created autonomy could not be read back.".to_string())
}

pub fn get_autonomy_in(conn: &Connection, id: &str) -> Result<Option<RuntimeAutonomy>, String> {
    let sql = format!(
        "SELECT {} FROM runtime_autonomy WHERE id = ?1",
        AUTONOMY_COLUMNS
    );
    conn.query_row(&sql, params![id], row_to_autonomy)
        .optional()
        .map_err(|e| e.to_string())
}

pub fn list_autonomies_in(
    conn: &Connection,
    project_dir: Option<&str>,
) -> Result<Vec<RuntimeAutonomy>, String> {
    let project_dir = normalize_optional_id(project_dir);
    let sql = format!(
        "SELECT {} FROM runtime_autonomy
          WHERE (?1 IS NULL OR project_dir = ?1)
          ORDER BY created_at_ms DESC, id DESC",
        AUTONOMY_COLUMNS
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![project_dir.as_deref()], row_to_autonomy)
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    Ok(rows)
}

pub fn list_active_autonomies_in(
    conn: &Connection,
    autonomy_id: Option<&str>,
) -> Result<Vec<RuntimeAutonomy>, String> {
    let autonomy_id = normalize_optional_id(autonomy_id);
    let sql = format!(
        "SELECT {} FROM runtime_autonomy
          WHERE status = 'active' AND (?1 IS NULL OR id = ?1)
          ORDER BY created_at_ms ASC, id ASC",
        AUTONOMY_COLUMNS
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![autonomy_id.as_deref()], row_to_autonomy)
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    Ok(rows)
}

pub fn set_autonomy_status_in(
    conn: &Connection,
    id: &str,
    status: &str,
) -> Result<RuntimeAutonomy, String> {
    let status = status.trim().to_ascii_lowercase();
    if !is_valid_autonomy_status(&status) {
        return Err(format!("Invalid autonomy status '{status}'."));
    }
    let current =
        get_autonomy_in(conn, id)?.ok_or_else(|| format!("Autonomy '{id}' not found."))?;
    let now = now_ms();
    conn.execute(
        "UPDATE runtime_autonomy
            SET status = ?1, updated_at_ms = ?2
          WHERE id = ?3",
        params![&status, now, id],
    )
    .map_err(|e| e.to_string())?;
    if current.status != status {
        append_event_in(
            conn,
            id,
            None,
            "status_changed",
            serde_json::json!({ "from": current.status, "to": status }),
        )?;
    }
    get_autonomy_in(conn, id)?.ok_or_else(|| format!("Autonomy '{id}' could not be read back."))
}

// -- Outcome reconciliation ---------------------------------------------------

fn crew_task_outcome(
    conn: &Connection,
    session_id: &str,
) -> Result<Option<(String, Option<String>)>, String> {
    let result = conn
        .query_row(
            "SELECT status, error FROM haru_crew_tasks
              WHERE session_id = ?1
              ORDER BY created_at_ms DESC
              LIMIT 1",
            params![session_id],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?)),
        )
        .optional();
    match result {
        Ok(value) => Ok(value),
        Err(error) => {
            if error.to_string().contains("no such table") {
                Ok(None)
            } else {
                Err(error.to_string())
            }
        }
    }
}

/// Reconcile `running` tasks that have a `session_id`.
///
/// `live_lookup` supplies the live harness registry snapshot for a session.
/// When it returns `None`, the durable `haru_crew_tasks` row is consulted. A
/// terminal outcome moves the task to `completed`/`failed`/`cancelled`; a
/// non-terminal or missing record leaves the task `running` on purpose (see
/// the module docs). Returns the ids that changed.
pub fn reconcile_running_tasks_in<F>(
    conn: &Connection,
    project_dir: Option<&str>,
    now: i64,
    live_lookup: F,
) -> Result<Vec<String>, String>
where
    F: Fn(&str) -> Option<(String, Option<String>)>,
{
    let project_dir = normalize_optional_id(project_dir);
    let sql = format!(
        "SELECT {} FROM runtime_tasks
          WHERE status = 'running' AND session_id IS NOT NULL
            AND (?1 IS NULL OR project_dir = ?1)",
        TASK_COLUMNS
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let tasks: Vec<RuntimeTask> = stmt
        .query_map(params![project_dir.as_deref()], row_to_task)
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    drop(stmt);

    let mut reconciled = Vec::new();
    for task in tasks {
        let Some(session_id) = task.session_id.as_deref() else {
            continue;
        };
        let outcome = match live_lookup(session_id) {
            Some(live) => Some(live),
            None => crew_task_outcome(conn, session_id)?,
        };
        let Some((raw_status, error)) = outcome else {
            continue;
        };
        let mapped = crate::agent::bots::normalize_crew_task_status(&raw_status);
        let (new_status, final_error) = match mapped.as_str() {
            "completed" => ("completed", None),
            "failed" => (
                "failed",
                clean_error(error).or_else(|| Some("Run failed.".to_string())),
            ),
            "cancelled" => (
                "cancelled",
                clean_error(error).or_else(|| Some("Run was cancelled.".to_string())),
            ),
            "interrupted" => (
                "failed",
                clean_error(error).or_else(|| Some("Run was interrupted.".to_string())),
            ),
            // Still queued/running (or unknown non-terminal): leave running.
            _ => continue,
        };
        let changed = conn
            .execute(
                "UPDATE runtime_tasks
                    SET status = ?1,
                        error = COALESCE(?2, error),
                        ended_at_ms = COALESCE(ended_at_ms, ?3),
                        updated_at_ms = ?3
                  WHERE id = ?4 AND status = 'running'",
                params![new_status, final_error.as_deref(), now, &task.id],
            )
            .map_err(|e| e.to_string())?;
        if changed > 0 {
            reconciled.push(task.id.clone());
        }
    }
    Ok(reconciled)
}

// -- Tauri commands ----------------------------------------------------------

#[tauri::command]
pub fn runtime_task_create(
    app_handle: tauri::AppHandle,
    input: RuntimeTaskInput,
) -> Result<RuntimeTask, String> {
    let conn = db_conn(&app_handle)?;
    create_task_in(&conn, input)
}

#[tauri::command]
pub fn runtime_task_update(
    app_handle: tauri::AppHandle,
    id: String,
    patch: RuntimeTaskPatch,
) -> Result<RuntimeTask, String> {
    let conn = db_conn(&app_handle)?;
    update_task_in(&conn, &id, patch)
}

#[tauri::command]
pub fn runtime_task_list(
    app_handle: tauri::AppHandle,
    project_dir: Option<String>,
    status: Option<String>,
    limit: Option<usize>,
) -> Result<Vec<RuntimeTask>, String> {
    let conn = db_conn(&app_handle)?;
    let now = now_ms();
    let _ = reconcile_running_tasks_in(
        &conn,
        project_dir.as_deref(),
        now,
        crate::agent::harness::live_session_status_snapshot,
    )?;
    list_tasks_in(&conn, project_dir.as_deref(), status.as_deref(), limit)
}

#[tauri::command]
pub fn runtime_task_delete(app_handle: tauri::AppHandle, id: String) -> Result<bool, String> {
    let conn = db_conn(&app_handle)?;
    delete_task_in(&conn, &id)
}

#[tauri::command]
pub fn runtime_task_add_dependency(
    app_handle: tauri::AppHandle,
    task_id: String,
    depends_on_task_id: String,
) -> Result<bool, String> {
    let conn = db_conn(&app_handle)?;
    add_dependency_in(&conn, &task_id, &depends_on_task_id)
}

#[tauri::command]
pub fn runtime_task_ready(
    app_handle: tauri::AppHandle,
    project_dir: String,
    limit: Option<usize>,
) -> Result<Vec<RuntimeTask>, String> {
    let conn = db_conn(&app_handle)?;
    let _ = reconcile_running_tasks_in(
        &conn,
        Some(&project_dir),
        now_ms(),
        crate::agent::harness::live_session_status_snapshot,
    )?;
    ready_tasks_in(&conn, &project_dir, limit)
}

#[tauri::command]
pub fn runtime_task_complete(
    app_handle: tauri::AppHandle,
    id: String,
    result: Option<String>,
    evidence: Option<String>,
) -> Result<RuntimeTask, String> {
    let conn = db_conn(&app_handle)?;
    update_task_in(
        &conn,
        &id,
        RuntimeTaskPatch {
            status: Some("completed".to_string()),
            result,
            evidence,
            ..Default::default()
        },
    )
}

#[tauri::command]
pub fn runtime_task_fail(
    app_handle: tauri::AppHandle,
    id: String,
    error: String,
    result: Option<String>,
) -> Result<RuntimeTask, String> {
    let conn = db_conn(&app_handle)?;
    update_task_in(
        &conn,
        &id,
        RuntimeTaskPatch {
            status: Some("failed".to_string()),
            error: Some(error),
            result,
            ..Default::default()
        },
    )
}

#[tauri::command]
pub fn runtime_task_sync(
    app_handle: tauri::AppHandle,
    project_dir: Option<String>,
) -> Result<Vec<String>, String> {
    let conn = db_conn(&app_handle)?;
    reconcile_running_tasks_in(
        &conn,
        project_dir.as_deref(),
        now_ms(),
        crate::agent::harness::live_session_status_snapshot,
    )
}

#[tauri::command]
pub fn runtime_autonomy_start(
    app_handle: tauri::AppHandle,
    project_dir: String,
    objective: String,
    max_concurrent: Option<u32>,
) -> Result<RuntimeAutonomy, String> {
    let conn = db_conn(&app_handle)?;
    create_autonomy_in(&conn, &project_dir, &objective, max_concurrent)
}

#[tauri::command]
pub fn runtime_autonomy_list(app_handle: tauri::AppHandle) -> Result<Vec<RuntimeAutonomy>, String> {
    let conn = db_conn(&app_handle)?;
    list_autonomies_in(&conn, None)
}

#[tauri::command]
pub fn runtime_autonomy_set_status(
    app_handle: tauri::AppHandle,
    id: String,
    status: String,
) -> Result<RuntimeAutonomy, String> {
    let conn = db_conn(&app_handle)?;
    set_autonomy_status_in(&conn, &id, &status)
}

#[tauri::command]
pub fn runtime_autonomy_status(
    app_handle: tauri::AppHandle,
    id: String,
) -> Result<RuntimeAutonomy, String> {
    let conn = db_conn(&app_handle)?;
    get_autonomy_in(&conn, &id)?.ok_or_else(|| format!("Autonomy '{id}' not found."))
}

#[tauri::command]
pub fn runtime_autonomy_events(
    app_handle: tauri::AppHandle,
    autonomy_id: String,
    limit: Option<usize>,
) -> Result<Vec<RuntimeAutonomyEvent>, String> {
    let conn = db_conn(&app_handle)?;
    list_events_in(&conn, &autonomy_id, limit)
}

// -- Autonomous supervisor ---------------------------------------------------

fn build_generic_harness_options(
    project_dir: &str,
    task: &RuntimeTask,
) -> crate::agent::harness::HarnessOptions {
    crate::agent::harness::HarnessOptions {
        dir: project_dir.to_string(),
        session_id: None,
        thread_id: task.thread_id.clone(),
        prompt: task.prompt.clone(),
        attachments: Vec::new(),
        system_prompt: None,
        history: None,
        model: None,
        endpoint_url: None,
        api_key: None,
        max_turns: None,
        mode: Some("work".to_string()),
        continuity_block: None,
        provider: None,
        thinking_mode: None,
        thinking_level: None,
        skills: None,
        worktree: None,
        remote_server_id: None,
        fallback_provider: None,
        fallback_model: None,
        fallback_endpoint_url: None,
        fallback_api_key: None,
        fresh: Some(true),
        auto_approve_plan: Some(true),
        scheduled_task_id: None,
    }
}

/// Run one supervisor pass over active autonomies (or just `autonomy_id`).
///
/// Each pass reconciles running tasks, promotes dependency-ready queued/blocked
/// tasks to `ready`, enforces `max_concurrent` against the project's running
/// tasks, and dispatches ready tasks in priority order. Dispatch failures mark
/// the task `failed` with the error and record an event.
pub async fn run_autonomy_tick(
    app_handle: &tauri::AppHandle,
    autonomy_id: Option<&str>,
) -> Result<RuntimeTickReport, String> {
    let now = now_ms();
    let mut report = RuntimeTickReport {
        ticked_at_ms: now,
        ..Default::default()
    };

    let autonomies = {
        let conn = db_conn(app_handle)?;
        list_active_autonomies_in(&conn, autonomy_id)?
    };
    report.autonomies = autonomies.len();

    for autonomy in autonomies {
        let (reconciled, promoted, ready_batch) = {
            let conn = db_conn(app_handle)?;
            let reconciled = reconcile_running_tasks_in(
                &conn,
                Some(&autonomy.project_dir),
                now,
                crate::agent::harness::live_session_status_snapshot,
            )?;
            for task_id in &reconciled {
                append_event_in(
                    &conn,
                    &autonomy.id,
                    Some(task_id),
                    "task_reconciled",
                    serde_json::json!({ "source": "tick" }),
                )?;
            }

            let tasks = load_all_tasks_for_project(&conn, &autonomy.project_dir)?;
            let mut promoted = Vec::new();
            for task_id in promotable_task_ids(&tasks) {
                let changed = conn
                    .execute(
                        "UPDATE runtime_tasks
                            SET status = 'ready', updated_at_ms = ?1
                          WHERE id = ?2 AND status IN ('queued', 'blocked')",
                        params![now, &task_id],
                    )
                    .map_err(|e| e.to_string())?;
                if changed > 0 {
                    append_event_in(
                        &conn,
                        &autonomy.id,
                        Some(&task_id),
                        "task_promoted",
                        serde_json::json!({ "status": "ready" }),
                    )?;
                    promoted.push(task_id);
                }
            }

            let tasks = load_all_tasks_for_project(&conn, &autonomy.project_dir)?;
            let running_count = tasks.iter().filter(|task| task.status == "running").count();
            let mut ready: Vec<RuntimeTask> = select_ready_tasks(&tasks, None)
                .into_iter()
                .filter(|task| task.status == "ready")
                .collect();
            sort_ready_tasks(&mut ready);
            let batch = select_dispatch_batch(&ready, running_count, autonomy.max_concurrent);
            (reconciled, promoted, batch)
        };

        report.reconciled.extend(reconciled.iter().cloned());
        report.promoted.extend(promoted.iter().cloned());

        let mut tick_dispatched = Vec::new();
        let mut tick_failed = Vec::new();

        for task in ready_batch {
            let claimed = {
                let conn = db_conn(app_handle)?;
                let changed = conn
                    .execute(
                        "UPDATE runtime_tasks
                            SET status = 'running',
                                started_at_ms = COALESCE(started_at_ms, ?1),
                                ended_at_ms = NULL,
                                updated_at_ms = ?1
                          WHERE id = ?2 AND status = 'ready'",
                        params![now, &task.id],
                    )
                    .map_err(|e| e.to_string())?;
                if changed > 0 {
                    append_event_in(
                        &conn,
                        &autonomy.id,
                        Some(&task.id),
                        "task_claimed",
                        serde_json::json!({
                            "assigned_bot_id": task.assigned_bot_id,
                            "priority": task.priority,
                        }),
                    )?;
                }
                changed > 0
            };
            if !claimed {
                continue;
            }

            let dispatch_result: Result<(String, Option<String>), String> = if let Some(bot_ref) =
                task.assigned_bot_id.as_deref()
            {
                match crate::agent::bots::run_bot_by_name_or_id(app_handle, bot_ref, &task.prompt)
                    .await
                {
                    Ok(result) => Ok((result.session_id, Some(result.thread_id))),
                    Err(error) => Err(error),
                }
            } else {
                let opts = build_generic_harness_options(&autonomy.project_dir, &task);
                match crate::agent::harness::harness_start_session(app_handle.clone(), opts).await {
                    Ok(session_id) => {
                        let thread_id = crate::agent::harness::SESSIONS
                            .lock()
                            .get(&session_id)
                            .and_then(|state| state.thread_id.clone());
                        Ok((session_id, thread_id))
                    }
                    Err(error) => Err(error),
                }
            };

            let conn = db_conn(app_handle)?;
            match dispatch_result {
                Ok((session_id, thread_id)) => {
                    let updated = now_ms();
                    conn.execute(
                        "UPDATE runtime_tasks
                            SET session_id = ?1,
                                thread_id = COALESCE(?2, thread_id),
                                updated_at_ms = ?3
                          WHERE id = ?4",
                        params![&session_id, thread_id.as_deref(), updated, &task.id],
                    )
                    .map_err(|e| e.to_string())?;
                    append_event_in(
                        &conn,
                        &autonomy.id,
                        Some(&task.id),
                        "task_dispatched",
                        serde_json::json!({
                            "session_id": session_id,
                            "thread_id": thread_id,
                            "assigned_bot_id": task.assigned_bot_id,
                        }),
                    )?;
                    tick_dispatched.push(task.id.clone());
                    report.dispatched.push(task.id.clone());
                }
                Err(error) => {
                    let ended = now_ms();
                    conn.execute(
                        "UPDATE runtime_tasks
                            SET status = 'failed',
                                error = ?1,
                                ended_at_ms = ?2,
                                updated_at_ms = ?2
                          WHERE id = ?3",
                        params![&error, ended, &task.id],
                    )
                    .map_err(|e| e.to_string())?;
                    append_event_in(
                        &conn,
                        &autonomy.id,
                        Some(&task.id),
                        "task_dispatch_failed",
                        serde_json::json!({ "error": error }),
                    )?;
                    tick_failed.push(task.id.clone());
                    report.failed.push(task.id.clone());
                }
            }
        }

        let conn = db_conn(app_handle)?;
        let tick_at = now_ms();
        conn.execute(
            "UPDATE runtime_autonomy
                SET last_tick_at_ms = ?1, updated_at_ms = ?1
              WHERE id = ?2",
            params![tick_at, &autonomy.id],
        )
        .map_err(|e| e.to_string())?;
        append_event_in(
            &conn,
            &autonomy.id,
            None,
            "tick",
            serde_json::json!({
                "reconciled": reconciled.len(),
                "promoted": promoted,
                "dispatched": tick_dispatched,
                "failed": tick_failed,
            }),
        )?;
    }

    Ok(report)
}

static SCHEDULER_SPAWNED: OnceLock<bool> = OnceLock::new();

/// Spawn the background autonomy supervisor once per process. Ticks every
/// ~15 seconds; a tick error is logged and the loop continues.
pub fn spawn_autonomy_scheduler(app_handle: tauri::AppHandle) {
    if SCHEDULER_SPAWNED.set(true).is_err() {
        return;
    }
    tauri::async_runtime::spawn(async move {
        loop {
            if crate::aleph_auth::is_authenticated() {
                if let Err(error) = run_autonomy_tick(&app_handle, None).await {
                    tracing::warn!("runtime autonomy tick failed: {}", error);
                }
            }
            tokio::time::sleep(std::time::Duration::from_secs(SCHEDULER_INTERVAL_SECS)).await;
        }
    });
}

// -- Tests -------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn memory_conn() -> Connection {
        let conn = Connection::open_in_memory().expect("in-memory db");
        ensure_runtime_task_schema(&conn).expect("schema");
        conn
    }

    fn input(project: &str, title: &str, prompt: &str) -> RuntimeTaskInput {
        RuntimeTaskInput {
            project_dir: project.to_string(),
            title: title.to_string(),
            prompt: prompt.to_string(),
            ..Default::default()
        }
    }

    fn create_task(conn: &Connection, project: &str, title: &str) -> RuntimeTask {
        create_task_in(conn, input(project, title, "do the work")).expect("create task")
    }

    #[test]
    fn schema_crud_list_and_delete() {
        let conn = memory_conn();
        let a = create_task(&conn, "C:/proj", "alpha");
        let b = create_task(&conn, "C:/proj", "beta");
        let c = create_task(&conn, "C:/other", "gamma");
        assert_eq!(a.status, "ready");
        assert_eq!(a.depends_on, Vec::<String>::new());

        let listed = list_tasks_in(&conn, Some("C:/proj"), None, None).unwrap();
        assert_eq!(listed.len(), 2);
        let limited = list_tasks_in(&conn, None, Some("ready"), Some(2)).unwrap();
        assert_eq!(limited.len(), 2);
        let all = list_tasks_in(&conn, None, None, None).unwrap();
        assert_eq!(all.len(), 3);

        let updated = update_task_in(
            &conn,
            &b.id,
            RuntimeTaskPatch {
                title: Some("beta renamed".to_string()),
                priority: Some(7),
                assigned_bot_id: Some("nova".to_string()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(updated.title, "beta renamed");
        assert_eq!(updated.priority, 7);
        assert_eq!(updated.assigned_bot_id.as_deref(), Some("nova"));

        // Delete removes the row and its dependency edges.
        assert!(delete_task_in(&conn, &c.id).unwrap());
        assert!(!delete_task_in(&conn, &c.id).unwrap());
        assert!(get_task_in(&conn, &c.id).unwrap().is_none());
    }

    #[test]
    fn create_validates_dependencies_and_parent() {
        let conn = memory_conn();
        let dep = create_task(&conn, "C:/proj", "dep");
        let mut missing = input("C:/proj", "child", "p");
        missing.depends_on = vec!["does-not-exist".to_string()];
        assert!(create_task_in(&conn, missing).is_err());

        let mut missing_parent = input("C:/proj", "child", "p");
        missing_parent.parent_id = Some("nope".to_string());
        assert!(create_task_in(&conn, missing_parent).is_err());

        let mut child_input = input("C:/proj", "child", "p");
        child_input.parent_id = Some(dep.id.clone());
        child_input.depends_on = vec![dep.id.clone(), dep.id.clone()];
        let child = create_task_in(&conn, child_input).unwrap();
        assert_eq!(child.status, "blocked");
        assert_eq!(child.depends_on, vec![dep.id.clone()]);
        assert_eq!(child.parent_id.as_deref(), Some(dep.id.as_str()));
    }

    #[test]
    fn dependency_cycle_detection_and_add_dependency() {
        let edges = vec![
            ("a".to_string(), "b".to_string()),
            ("b".to_string(), "c".to_string()),
        ];
        assert!(would_create_dependency_cycle(&edges, "c", "a"));
        assert!(would_create_dependency_cycle(&edges, "a", "a"));
        assert!(!would_create_dependency_cycle(&edges, "a", "d"));
        assert!(!has_dependency_cycle(&edges));
        assert!(has_dependency_cycle(&[
            ("a".to_string(), "b".to_string()),
            ("b".to_string(), "a".to_string()),
        ]));

        let conn = memory_conn();
        let a = create_task(&conn, "C:/proj", "a");
        let b = create_task(&conn, "C:/proj", "b");
        let c = create_task(&conn, "C:/proj", "c");
        assert!(add_dependency_in(&conn, &a.id, &a.id).is_err());
        assert!(add_dependency_in(&conn, &a.id, "missing").is_err());
        assert!(add_dependency_in(&conn, &a.id, &b.id).unwrap());
        assert!(!add_dependency_in(&conn, &a.id, &b.id).unwrap());
        assert!(add_dependency_in(&conn, &b.id, &c.id).unwrap());
        let err = add_dependency_in(&conn, &c.id, &a.id).unwrap_err();
        assert!(err.contains("cycle"), "unexpected error: {err}");
        // Adding an incomplete dependency blocks a previously-ready task.
        let blocked = get_task_in(&conn, &a.id).unwrap().unwrap();
        assert_eq!(blocked.status, "blocked");
        assert_eq!(blocked.depends_on, vec![b.id]);
    }

    #[test]
    fn ready_selection_orders_priority_and_respects_deps() {
        let conn = memory_conn();
        let dep = create_task(&conn, "C:/proj", "dep");
        let mut low = input("C:/proj", "low", "p");
        low.priority = Some(1);
        let low = create_task_in(&conn, low).unwrap();
        let mut high = input("C:/proj", "high", "p");
        high.priority = Some(10);
        let high = create_task_in(&conn, high).unwrap();
        let mut child_input = input("C:/proj", "child", "p");
        child_input.priority = Some(100);
        child_input.depends_on = vec![dep.id.clone()];
        let child = create_task_in(&conn, child_input).unwrap();

        let ready = ready_tasks_in(&conn, "C:/proj", None).unwrap();
        let ready_ids: Vec<&str> = ready.iter().map(|task| task.id.as_str()).collect();
        assert_eq!(
            ready_ids,
            vec![high.id.as_str(), low.id.as_str(), dep.id.as_str()]
        );
        assert!(!ready_ids.contains(&child.id.as_str()));

        let limited = ready_tasks_in(&conn, "C:/proj", Some(1)).unwrap();
        assert_eq!(limited.len(), 1);
        assert_eq!(limited[0].id, high.id);

        // Completing the dependency makes the blocked child eligible.
        update_task_in(
            &conn,
            &dep.id,
            RuntimeTaskPatch {
                status: Some("completed".to_string()),
                result: Some("done".to_string()),
                ..Default::default()
            },
        )
        .unwrap();
        let ready = ready_tasks_in(&conn, "C:/proj", None).unwrap();
        let ready_ids: Vec<&str> = ready.iter().map(|task| task.id.as_str()).collect();
        assert_eq!(
            ready_ids,
            vec![child.id.as_str(), high.id.as_str(), low.id.as_str()]
        );
        let promotable =
            promotable_task_ids(&load_all_tasks_for_project(&conn, "C:/proj").unwrap());
        assert_eq!(promotable, vec![child.id.clone()]);
    }

    #[test]
    fn max_concurrency_gating() {
        assert_eq!(available_dispatch_slots(2, 0), 2);
        assert_eq!(available_dispatch_slots(2, 1), 1);
        assert_eq!(available_dispatch_slots(2, 5), 0);
        assert_eq!(available_dispatch_slots(0, 0), 1);

        let mut tasks = Vec::new();
        for (idx, priority) in [(0, 1), (1, 5), (2, 3)] {
            tasks.push(RuntimeTask {
                id: format!("t{idx}"),
                project_dir: "C:/proj".to_string(),
                thread_id: None,
                parent_id: None,
                title: format!("task {idx}"),
                prompt: "p".to_string(),
                status: "ready".to_string(),
                priority,
                assigned_bot_id: None,
                session_id: None,
                result: None,
                evidence: None,
                error: None,
                created_at_ms: idx,
                updated_at_ms: idx,
                started_at_ms: None,
                ended_at_ms: None,
                depends_on: Vec::new(),
            });
        }
        sort_ready_tasks(&mut tasks);
        let batch = select_dispatch_batch(&tasks, 1, 2);
        assert_eq!(batch.len(), 1);
        assert_eq!(batch[0].id, "t1");
        let batch = select_dispatch_batch(&tasks, 0, 2);
        assert_eq!(
            batch
                .iter()
                .map(|task| task.id.as_str())
                .collect::<Vec<_>>(),
            vec!["t1", "t2"]
        );
        let batch = select_dispatch_batch(&tasks, 2, 2);
        assert!(batch.is_empty());
    }

    #[test]
    fn status_transitions_are_validated() {
        assert!(can_transition_task_status("ready", "running"));
        assert!(can_transition_task_status("running", "completed"));
        assert!(can_transition_task_status("failed", "queued"));
        assert!(can_transition_task_status("completed", "completed"));
        assert!(!can_transition_task_status("completed", "running"));
        assert!(!can_transition_task_status("blocked", "running"));
        assert!(!can_transition_task_status("nonsense", "ready"));

        let conn = memory_conn();
        let task = create_task(&conn, "C:/proj", "task");
        let running = update_task_in(
            &conn,
            &task.id,
            RuntimeTaskPatch {
                status: Some("running".to_string()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(running.status, "running");
        assert!(running.started_at_ms.is_some());
        assert!(running.ended_at_ms.is_none());

        let completed = update_task_in(
            &conn,
            &task.id,
            RuntimeTaskPatch {
                status: Some("completed".to_string()),
                result: Some("ok".to_string()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(completed.status, "completed");
        assert_eq!(completed.result.as_deref(), Some("ok"));
        assert!(completed.ended_at_ms.is_some());

        let err = update_task_in(
            &conn,
            &task.id,
            RuntimeTaskPatch {
                status: Some("running".to_string()),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(err.contains("Invalid task status transition"));

        let bad = update_task_in(
            &conn,
            &task.id,
            RuntimeTaskPatch {
                status: Some("bogus".to_string()),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(bad.contains("Invalid task status"));
    }

    #[test]
    fn autonomy_crud_and_bounded_events() {
        let conn = memory_conn();
        let auto = create_autonomy_in(&conn, "C:/proj", "ship it", Some(3)).unwrap();
        assert_eq!(auto.status, "active");
        assert_eq!(auto.max_concurrent, 3);
        assert_eq!(list_autonomies_in(&conn, None).unwrap().len(), 1);
        assert_eq!(
            list_active_autonomies_in(&conn, Some(&auto.id))
                .unwrap()
                .len(),
            1
        );

        let paused = set_autonomy_status_in(&conn, &auto.id, "paused").unwrap();
        assert_eq!(paused.status, "paused");
        assert!(list_active_autonomies_in(&conn, None).unwrap().is_empty());
        assert!(set_autonomy_status_in(&conn, &auto.id, "bogus").is_err());
        assert!(get_autonomy_in(&conn, "missing").unwrap().is_none());

        for idx in 0..(EVENT_RETENTION_PER_AUTONOMY + 25) {
            append_event_in(
                &conn,
                &auto.id,
                None,
                "test",
                serde_json::json!({ "idx": idx }),
            )
            .unwrap();
        }
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM runtime_autonomy_events WHERE autonomy_id = ?1",
                params![&auto.id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, EVENT_RETENTION_PER_AUTONOMY);
        let events = list_events_in(&conn, &auto.id, Some(5)).unwrap();
        assert_eq!(events.len(), 5);
    }

    #[test]
    fn reconciliation_uses_live_then_crew_table_and_leaves_unknown_running() {
        let conn = memory_conn();
        conn.execute_batch(
            "CREATE TABLE haru_crew_tasks (
                id TEXT PRIMARY KEY,
                bot_id TEXT NOT NULL,
                thread_id TEXT,
                session_id TEXT,
                prompt TEXT NOT NULL,
                status TEXT NOT NULL,
                error TEXT,
                created_at_ms INTEGER
            );",
        )
        .unwrap();

        let mk = |title: &str, session: &str| {
            let task = create_task(&conn, "C:/proj", title);
            update_task_in(
                &conn,
                &task.id,
                RuntimeTaskPatch {
                    status: Some("running".to_string()),
                    ..Default::default()
                },
            )
            .unwrap();
            conn.execute(
                "UPDATE runtime_tasks SET session_id = ?1 WHERE id = ?2",
                params![session, &task.id],
            )
            .unwrap();
            task.id
        };

        let live_completed = mk("live", "s-live");
        let crew_completed = mk("crew", "s-crew");
        let unknown = mk("unknown", "s-unknown");
        let still_running = mk("still", "s-still");

        conn.execute(
            "INSERT INTO haru_crew_tasks
                (id, bot_id, thread_id, session_id, prompt, status, error, created_at_ms)
             VALUES ('c1', 'bot', 't', 's-crew', 'p', 'completed', NULL, 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO haru_crew_tasks
                (id, bot_id, thread_id, session_id, prompt, status, error, created_at_ms)
             VALUES ('c2', 'bot', 't', 's-still', 'p', 'running', NULL, 1)",
            [],
        )
        .unwrap();

        let reconciled =
            reconcile_running_tasks_in(&conn, Some("C:/proj"), 999, |session| match session {
                "s-live" => Some(("completed".to_string(), None)),
                "s-still" => Some(("running".to_string(), None)),
                _ => None,
            })
            .unwrap();
        assert_eq!(reconciled.len(), 2);
        assert!(reconciled.contains(&live_completed));
        assert!(reconciled.contains(&crew_completed));

        let live = get_task_in(&conn, &live_completed).unwrap().unwrap();
        assert_eq!(live.status, "completed");
        assert_eq!(live.ended_at_ms, Some(999));
        let crew = get_task_in(&conn, &crew_completed).unwrap().unwrap();
        assert_eq!(crew.status, "completed");
        let unknown = get_task_in(&conn, &unknown).unwrap().unwrap();
        assert_eq!(unknown.status, "running");
        let still = get_task_in(&conn, &still_running).unwrap().unwrap();
        assert_eq!(still.status, "running");
    }
}
