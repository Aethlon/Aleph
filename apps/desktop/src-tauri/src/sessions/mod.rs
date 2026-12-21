/// Agent Task Session Store
///
/// Persists agent task state, step history, and inbox messages in the
/// project's SQLite database so tasks can be paused and resumed across
/// editor restarts.
///
/// This is intentionally separate from `sessions.rs` at the root, which
/// manages PTY terminal sessions for the terminal emulator.
///
/// # Tables created (lazily on first use)
///
/// ```sql
/// agent_tasks        -- one row per task
/// agent_task_steps   -- one row per executed step
/// agent_task_inbox   -- queued messages waiting to be processed
/// ```
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

// ── Data Models ───────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum AgentTaskStatus {
    Pending,
    Running,
    Paused,
    Succeeded,
    Failed,
    Cancelled,
}

impl AgentTaskStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            AgentTaskStatus::Pending => "pending",
            AgentTaskStatus::Running => "running",
            AgentTaskStatus::Paused => "paused",
            AgentTaskStatus::Succeeded => "succeeded",
            AgentTaskStatus::Failed => "failed",
            AgentTaskStatus::Cancelled => "cancelled",
        }
    }

    pub fn from_string(s: &str) -> Self {
        match s {
            "running" => AgentTaskStatus::Running,
            "paused" => AgentTaskStatus::Paused,
            "succeeded" => AgentTaskStatus::Succeeded,
            "failed" => AgentTaskStatus::Failed,
            "cancelled" => AgentTaskStatus::Cancelled,
            _ => AgentTaskStatus::Pending,
        }
    }
}

impl std::str::FromStr for AgentTaskStatus {
    type Err = ();
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Ok(AgentTaskStatus::from_string(s))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentTask {
    pub id: String,
    pub query: String,
    pub status: AgentTaskStatus,
    /// JSON-serialised `ExecutionPlan` (stored as text blob).
    pub plan_json: Option<String>,
    /// JSON-serialised audit trail.
    pub audit_json: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentTaskStep {
    pub id: String,
    pub task_id: String,
    pub step_index: i64,
    pub kind: String,
    pub description: String,
    pub success: bool,
    pub output: String,
    pub error: Option<String>,
    pub executed_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentInboxMessage {
    pub id: String,
    pub task_id: String,
    pub content: String,
    pub queued_at: i64,
}

// ── Schema Initialisation ─────────────────────────────────────────────────────

/// Creates the agent session tables if they do not already exist.
/// Safe to call on every startup (idempotent).
pub fn init_schema(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS agent_tasks (
            id          TEXT PRIMARY KEY,
            query       TEXT NOT NULL,
            status      TEXT NOT NULL DEFAULT 'pending',
            plan_json   TEXT,
            audit_json  TEXT,
            created_at  INTEGER NOT NULL,
            updated_at  INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS agent_task_steps (
            id          TEXT PRIMARY KEY,
            task_id     TEXT NOT NULL REFERENCES agent_tasks(id) ON DELETE CASCADE,
            step_index  INTEGER NOT NULL,
            kind        TEXT NOT NULL,
            description TEXT NOT NULL,
            success     INTEGER NOT NULL DEFAULT 0,
            output      TEXT NOT NULL DEFAULT '',
            error       TEXT,
            executed_at INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS agent_task_inbox (
            id          TEXT PRIMARY KEY,
            task_id     TEXT NOT NULL REFERENCES agent_tasks(id) ON DELETE CASCADE,
            content     TEXT NOT NULL,
            queued_at   INTEGER NOT NULL
        );
    ",
    )
    .map_err(|e| format!("Failed to initialise agent session schema: {}", e))
}

// ── Task CRUD ─────────────────────────────────────────────────────────────────

/// Creates a new task record and returns its ID.
pub fn create_task(conn: &Connection, query: &str) -> Result<String, String> {
    let id = Uuid::new_v4().to_string();
    let now = now_unix();
    conn.execute(
        "INSERT INTO agent_tasks (id, query, status, created_at, updated_at) VALUES (?1, ?2, 'pending', ?3, ?4)",
        params![id, query, now, now],
    )
    .map_err(|e| format!("create_task failed: {}", e))?;
    Ok(id)
}

/// Updates the status of an existing task.
pub fn set_task_status(
    conn: &Connection,
    task_id: &str,
    status: AgentTaskStatus,
) -> Result<(), String> {
    let now = now_unix();
    conn.execute(
        "UPDATE agent_tasks SET status = ?1, updated_at = ?2 WHERE id = ?3",
        params![status.as_str(), now, task_id],
    )
    .map_err(|e| format!("set_task_status failed: {}", e))?;
    Ok(())
}

/// Persists the serialised plan JSON for a task.
pub fn save_plan(conn: &Connection, task_id: &str, plan_json: &str) -> Result<(), String> {
    let now = now_unix();
    conn.execute(
        "UPDATE agent_tasks SET plan_json = ?1, updated_at = ?2 WHERE id = ?3",
        params![plan_json, now, task_id],
    )
    .map_err(|e| format!("save_plan failed: {}", e))?;
    Ok(())
}

/// Persists the serialised audit JSON for a task.
pub fn save_audit(conn: &Connection, task_id: &str, audit_json: &str) -> Result<(), String> {
    let now = now_unix();
    conn.execute(
        "UPDATE agent_tasks SET audit_json = ?1, updated_at = ?2 WHERE id = ?3",
        params![audit_json, now, task_id],
    )
    .map_err(|e| format!("save_audit failed: {}", e))?;
    Ok(())
}

/// Loads a task by ID. Returns `None` if not found.
pub fn get_task(conn: &Connection, task_id: &str) -> Result<Option<AgentTask>, String> {
    let result = conn.query_row(
        "SELECT id, query, status, plan_json, audit_json, created_at, updated_at FROM agent_tasks WHERE id = ?1",
        params![task_id],
        |row| {
            Ok(AgentTask {
                id: row.get(0)?,
                query: row.get(1)?,
                status: AgentTaskStatus::from_string(&row.get::<_, String>(2)?),
                plan_json: row.get(3)?,
                audit_json: row.get(4)?,
                created_at: row.get(5)?,
                updated_at: row.get(6)?,
            })
        },
    );

    match result {
        Ok(task) => Ok(Some(task)),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
        Err(e) => Err(format!("get_task failed: {}", e)),
    }
}

// ── Step Recording ────────────────────────────────────────────────────────────

pub struct RecordStepArgs<'a> {
    pub conn: &'a Connection,
    pub task_id: &'a str,
    pub step_index: i64,
    pub kind: &'a str,
    pub description: &'a str,
    pub success: bool,
    pub output: &'a str,
    pub error: Option<&'a str>,
}

/// Appends a step execution record for the given task.
pub fn record_step(args: RecordStepArgs) -> Result<(), String> {
    let id = Uuid::new_v4().to_string();
    let now = now_unix();
    args.conn.execute(
        "INSERT INTO agent_task_steps (id, task_id, step_index, kind, description, success, output, error, executed_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![id, args.task_id, args.step_index, args.kind, args.description, args.success as i64, args.output, args.error, now],
    )
    .map_err(|e| format!("record_step failed: {}", e))?;
    Ok(())
}

/// Returns all step records for a task, ordered by step_index.
pub fn get_steps(conn: &Connection, task_id: &str) -> Result<Vec<AgentTaskStep>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT id, task_id, step_index, kind, description, success, output, error, executed_at
             FROM agent_task_steps WHERE task_id = ?1 ORDER BY step_index ASC",
        )
        .map_err(|e| format!("get_steps prepare failed: {}", e))?;

    let rows = stmt
        .query_map(params![task_id], |row| {
            Ok(AgentTaskStep {
                id: row.get(0)?,
                task_id: row.get(1)?,
                step_index: row.get(2)?,
                kind: row.get(3)?,
                description: row.get(4)?,
                success: row.get::<_, i64>(5)? != 0,
                output: row.get(6)?,
                error: row.get(7)?,
                executed_at: row.get(8)?,
            })
        })
        .map_err(|e| format!("get_steps query failed: {}", e))?;

    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("get_steps collect failed: {}", e))
}

// ── Inbox ─────────────────────────────────────────────────────────────────────

/// Queues a message for a task (e.g. user feedback during execution).
pub fn enqueue_message(conn: &Connection, task_id: &str, content: &str) -> Result<(), String> {
    let id = Uuid::new_v4().to_string();
    let now = now_unix();
    conn.execute(
        "INSERT INTO agent_task_inbox (id, task_id, content, queued_at) VALUES (?1, ?2, ?3, ?4)",
        params![id, task_id, content, now],
    )
    .map_err(|e| format!("enqueue_message failed: {}", e))?;
    Ok(())
}

/// Drains all pending messages for a task (oldest first) and deletes them.
pub fn drain_inbox(conn: &Connection, task_id: &str) -> Result<Vec<AgentInboxMessage>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT id, task_id, content, queued_at FROM agent_task_inbox
             WHERE task_id = ?1 ORDER BY queued_at ASC",
        )
        .map_err(|e| format!("drain_inbox prepare failed: {}", e))?;

    let messages: Vec<AgentInboxMessage> = stmt
        .query_map(params![task_id], |row| {
            Ok(AgentInboxMessage {
                id: row.get(0)?,
                task_id: row.get(1)?,
                content: row.get(2)?,
                queued_at: row.get(3)?,
            })
        })
        .map_err(|e| format!("drain_inbox query failed: {}", e))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("drain_inbox collect failed: {}", e))?;

    // Delete drained messages.
    conn.execute(
        "DELETE FROM agent_task_inbox WHERE task_id = ?1",
        params![task_id],
    )
    .map_err(|e| format!("drain_inbox delete failed: {}", e))?;

    Ok(messages)
}

// ── Utilities ─────────────────────────────────────────────────────────────────

fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}
