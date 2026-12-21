//! Aleph hierarchical crew goals with branch isolation, dependencies and
//! handoffs.
//!
//! A crew goal is a node in a bounded goal tree rooted at a top-level goal.
//! Every node may:
//!
//! * **isolate itself on a git branch** — creation reuses the existing
//!   per-thread worktree machinery (`agent::worktree::harness_worktree_create`)
//!   keyed by the goal id, so a goal's edits live on their own branch and
//!   checkout. When the directory is not a trusted git repo the goal is still
//!   created and records an `isolation_note` instead of failing.
//! * **declare dependencies** — `depends_on` edges are validated against
//!   missing targets and cycles. A goal with unfinished dependencies is
//!   `blocked`; it cannot start, complete, lease files or be written to until
//!   every dependency is `completed`. Completing a goal unblocks its
//!   dependents automatically.
//! * **own files through leases** — file ownership lives in [`super::leases`]
//!   and is enforced on every write tool executed through this module's
//!   write-isolation hook (`check_write_isolation`).
//! * **record revision-aware tests** — test runs live in [`super::revisions`]
//!   and are keyed to the checkout's git revision + dirty fingerprint.
//! * **hand off work** — handoff packages live in [`super::handoffs`].
//!
//! All durable state is stored in the user-global HARU database
//! (`crate::db::get_global_db_connection`) in additive `haru_aleph_*` tables.
//! The `*_conn` functions take a `rusqlite::Connection` directly so the whole
//! model is testable against an in-memory database without a Tauri handle.

use lazy_static::lazy_static;
use parking_lot::Mutex;
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

use crate::router::{normalize_resource, resources_overlap};

pub const GOAL_STATUSES: &[&str] = &[
    "pending",
    "ready",
    "blocked",
    "in_progress",
    "completed",
    "failed",
    "cancelled",
];

/// Maximum goal-tree depth (root = 0).
pub const MAX_GOAL_DEPTH: i64 = 6;
pub const MAX_GOAL_DEPS: usize = 32;
pub const MAX_GOAL_LIST: usize = 200;
pub const DEFAULT_GOAL_LIST: usize = 50;
pub const MAX_GOAL_TEXT_BYTES: usize = 8 * 1024;
pub const MAX_GOAL_RESULT_BYTES: usize = 32 * 1024;
pub const MAX_DOD_ITEMS: usize = 32;
pub const MAX_REQUIRED_COMMANDS: usize = 32;

/// `isolation_note` recorded when the caller explicitly disabled branch
/// isolation. [`resolve_bound_checkout`] treats this as "no checkout by
/// choice" (`None`); any other missing worktree fails closed.
pub const ISOLATION_DISABLED_NOTE: &str = "Branch isolation disabled by caller (isolate=false)";

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

// -- Schema ------------------------------------------------------------------

/// Create every `haru_aleph_*` table. Purely additive and safe to call on
/// every connection checkout.
pub fn ensure_schema(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS haru_aleph_goals (
           id TEXT PRIMARY KEY,
           parent_id TEXT,
           root_id TEXT NOT NULL,
           depth INTEGER NOT NULL DEFAULT 0,
           dir TEXT NOT NULL,
           title TEXT NOT NULL,
           goal TEXT NOT NULL,
           definition_of_done TEXT NOT NULL DEFAULT '[]',
           owner_bot_id TEXT,
           branch TEXT,
           worktree_dir TEXT,
           base_sha TEXT,
           isolation_note TEXT,
           status TEXT NOT NULL,
           result TEXT,
           evidence TEXT,
           error TEXT,
           revision TEXT,
           session_id TEXT,
           created_at_ms INTEGER NOT NULL,
           updated_at_ms INTEGER NOT NULL,
           started_at_ms INTEGER,
           ended_at_ms INTEGER
         );
         CREATE TABLE IF NOT EXISTS haru_aleph_goal_deps (
           goal_id TEXT NOT NULL,
           depends_on_id TEXT NOT NULL,
           created_at_ms INTEGER NOT NULL,
           PRIMARY KEY (goal_id, depends_on_id)
         );
         CREATE TABLE IF NOT EXISTS haru_aleph_file_leases (
           resource TEXT NOT NULL,
           goal_id TEXT NOT NULL,
           dir TEXT NOT NULL,
           path TEXT NOT NULL,
           acquired_at_ms INTEGER NOT NULL,
           expires_at_ms INTEGER NOT NULL,
           PRIMARY KEY (resource, goal_id)
         );
         CREATE TABLE IF NOT EXISTS haru_aleph_test_runs (
           id TEXT PRIMARY KEY,
           goal_id TEXT NOT NULL,
           dir TEXT NOT NULL,
           command TEXT NOT NULL,
           passed INTEGER NOT NULL,
           summary TEXT,
           output TEXT,
           revision TEXT NOT NULL DEFAULT '',
           dirty_hash TEXT NOT NULL DEFAULT '',
           files_json TEXT NOT NULL DEFAULT '[]',
           duration_ms INTEGER,
           created_at_ms INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS haru_aleph_handoffs (
           id TEXT PRIMARY KEY,
           goal_id TEXT NOT NULL,
           dir TEXT NOT NULL,
           from_bot_id TEXT,
           to_bot_id TEXT NOT NULL,
           summary TEXT NOT NULL,
           files_json TEXT NOT NULL DEFAULT '[]',
           next_steps_json TEXT NOT NULL DEFAULT '[]',
           open_questions_json TEXT NOT NULL DEFAULT '[]',
           context TEXT,
           branch TEXT,
           revision TEXT,
           status TEXT NOT NULL,
           note TEXT,
           created_at_ms INTEGER NOT NULL,
           updated_at_ms INTEGER NOT NULL,
           accepted_at_ms INTEGER
         );
         CREATE TABLE IF NOT EXISTS haru_aleph_goal_required_commands (
           goal_id TEXT NOT NULL,
           command TEXT NOT NULL,
           created_at_ms INTEGER NOT NULL,
           PRIMARY KEY (goal_id, command)
         );
         CREATE INDEX IF NOT EXISTS idx_haru_aleph_goals_parent
           ON haru_aleph_goals(parent_id, created_at_ms ASC);
         CREATE INDEX IF NOT EXISTS idx_haru_aleph_goals_root
           ON haru_aleph_goals(root_id, created_at_ms ASC);
         CREATE INDEX IF NOT EXISTS idx_haru_aleph_goals_dir
           ON haru_aleph_goals(dir, updated_at_ms DESC);
         CREATE INDEX IF NOT EXISTS idx_haru_aleph_goals_session
           ON haru_aleph_goals(session_id);
         CREATE INDEX IF NOT EXISTS idx_haru_aleph_goal_deps_target
           ON haru_aleph_goal_deps(depends_on_id);
         CREATE INDEX IF NOT EXISTS idx_haru_aleph_leases_dir
           ON haru_aleph_file_leases(dir, expires_at_ms);
         CREATE INDEX IF NOT EXISTS idx_haru_aleph_leases_goal
           ON haru_aleph_file_leases(goal_id);
         CREATE INDEX IF NOT EXISTS idx_haru_aleph_test_runs_goal
           ON haru_aleph_test_runs(goal_id, created_at_ms DESC);
         CREATE INDEX IF NOT EXISTS idx_haru_aleph_handoffs_goal
           ON haru_aleph_handoffs(goal_id, created_at_ms DESC);
         CREATE INDEX IF NOT EXISTS idx_haru_aleph_handoffs_to
           ON haru_aleph_handoffs(to_bot_id, created_at_ms DESC);
         CREATE INDEX IF NOT EXISTS idx_haru_aleph_goal_required_commands_goal
           ON haru_aleph_goal_required_commands(goal_id);",
    )
    .map_err(|e| e.to_string())
}

/// Pooled connection to the user-global DB with the Aleph crew schema ensured.
pub fn db_conn(app: &tauri::AppHandle) -> Result<crate::db::DbPooledConn, String> {
    let conn = crate::db::get_global_db_connection(app)?;
    ensure_schema(&conn)?;
    Ok(conn)
}

// -- Data model --------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AlephGoal {
    pub id: String,
    pub parent_id: Option<String>,
    pub root_id: String,
    pub depth: i64,
    pub dir: String,
    pub title: String,
    pub goal: String,
    pub definition_of_done: Vec<String>,
    /// Commands the goal must have a fresh passing run for before it can
    /// complete. Create-only; stored in `haru_aleph_goal_required_commands`.
    #[serde(default)]
    pub required_commands: Vec<String>,
    pub owner_bot_id: Option<String>,
    pub branch: Option<String>,
    pub worktree_dir: Option<String>,
    pub base_sha: Option<String>,
    pub isolation_note: Option<String>,
    pub status: String,
    pub depends_on: Vec<String>,
    pub unmet_dependencies: Vec<String>,
    pub deps_ready: bool,
    pub result: Option<String>,
    pub evidence: Option<String>,
    pub error: Option<String>,
    pub revision: Option<String>,
    pub session_id: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub started_at_ms: Option<i64>,
    pub ended_at_ms: Option<i64>,
}

#[derive(Debug, Clone, Default)]
pub struct GoalCreate {
    pub goal: String,
    pub title: Option<String>,
    pub dir: String,
    pub parent_id: Option<String>,
    pub owner_bot_id: Option<String>,
    pub definition_of_done: Vec<String>,
    pub depends_on: Vec<String>,
    pub required_commands: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct GoalPatch {
    pub status: Option<String>,
    pub result: Option<String>,
    pub evidence: Option<String>,
    pub error: Option<String>,
    pub revision: Option<String>,
    pub session_id: Option<String>,
    pub add_depends_on: Vec<String>,
    pub remove_depends_on: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct GoalListFilter {
    pub dir: Option<String>,
    pub root_id: Option<String>,
    pub parent_id: Option<String>,
    pub status: Option<String>,
    pub owner_bot_id: Option<String>,
    pub include_terminal: bool,
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, Serialize)]
pub struct GoalUpdateOutcome {
    pub goal: AlephGoal,
    pub unblocked: Vec<String>,
    pub released_leases: usize,
}

const GOAL_COLUMNS: &str = "id, parent_id, root_id, depth, dir, title, goal, \
    definition_of_done, owner_bot_id, branch, worktree_dir, base_sha, isolation_note, \
    status, result, evidence, error, revision, session_id, created_at_ms, updated_at_ms, \
    started_at_ms, ended_at_ms";

struct RawGoal {
    id: String,
    parent_id: Option<String>,
    root_id: String,
    depth: i64,
    dir: String,
    title: String,
    goal: String,
    definition_of_done: Vec<String>,
    owner_bot_id: Option<String>,
    branch: Option<String>,
    worktree_dir: Option<String>,
    base_sha: Option<String>,
    isolation_note: Option<String>,
    status: String,
    result: Option<String>,
    evidence: Option<String>,
    error: Option<String>,
    revision: Option<String>,
    session_id: Option<String>,
    created_at_ms: i64,
    updated_at_ms: i64,
    started_at_ms: Option<i64>,
    ended_at_ms: Option<i64>,
}

fn parse_string_list(raw: &str) -> Vec<String> {
    serde_json::from_str::<Vec<String>>(raw).unwrap_or_default()
}

fn row_to_raw(row: &Row<'_>) -> rusqlite::Result<RawGoal> {
    let dod: String = row.get(7)?;
    Ok(RawGoal {
        id: row.get(0)?,
        parent_id: row.get(1)?,
        root_id: row.get(2)?,
        depth: row.get(3)?,
        dir: row.get(4)?,
        title: row.get(5)?,
        goal: row.get(6)?,
        definition_of_done: parse_string_list(&dod),
        owner_bot_id: row.get(8)?,
        branch: row.get(9)?,
        worktree_dir: row.get(10)?,
        base_sha: row.get(11)?,
        isolation_note: row.get(12)?,
        status: row.get(13)?,
        result: row.get(14)?,
        evidence: row.get(15)?,
        error: row.get(16)?,
        revision: row.get(17)?,
        session_id: row.get(18)?,
        created_at_ms: row.get(19)?,
        updated_at_ms: row.get(20)?,
        started_at_ms: row.get(21)?,
        ended_at_ms: row.get(22)?,
    })
}

/// Validate and dedupe create-time required test commands. Removal is not
/// supported: a goal keeps the baseline it was created with.
fn normalize_required_commands(commands: &[String]) -> Result<Vec<String>, String> {
    let mut out: Vec<String> = Vec::new();
    for command in commands {
        let command = command.trim();
        if command.is_empty() || out.iter().any(|known| known == command) {
            continue;
        }
        if command.len() > super::revisions::MAX_TEST_COMMAND_LEN {
            return Err(format!(
                "Required test command is too long ({} bytes; max {})",
                command.len(),
                super::revisions::MAX_TEST_COMMAND_LEN
            ));
        }
        out.push(command.to_string());
        if out.len() > MAX_REQUIRED_COMMANDS {
            return Err(format!(
                "At most {} required test commands per goal",
                MAX_REQUIRED_COMMANDS
            ));
        }
    }
    Ok(out)
}

fn normalize_status(raw: &str) -> Result<String, String> {
    let status = raw.trim().to_ascii_lowercase();
    if GOAL_STATUSES.contains(&status.as_str()) {
        Ok(status)
    } else {
        Err(format!(
            "Unknown goal status '{}'. Expected one of: {}",
            raw,
            GOAL_STATUSES.join(", ")
        ))
    }
}

fn allowed_transition(from: &str, to: &str) -> bool {
    if from == to {
        return true;
    }
    match (from, to) {
        ("pending" | "ready" | "blocked", "in_progress") => true,
        ("pending" | "ready" | "blocked", "cancelled") => true,
        ("in_progress", "completed" | "failed" | "cancelled") => true,
        ("failed", "in_progress" | "cancelled") => true,
        _ => false,
    }
}

fn depends_on_conn(conn: &Connection, goal_id: &str) -> Result<Vec<String>, String> {
    let mut stmt = conn
        .prepare("SELECT depends_on_id FROM haru_aleph_goal_deps WHERE goal_id = ?1 ORDER BY depends_on_id")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![goal_id], |row| row.get::<_, String>(0))
        .map_err(|e| e.to_string())?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())
}

/// Commands a goal must have a fresh passing run for before it can complete.
pub fn required_commands_conn(conn: &Connection, goal_id: &str) -> Result<Vec<String>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT command FROM haru_aleph_goal_required_commands
              WHERE goal_id = ?1 ORDER BY command",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![goal_id], |row| row.get::<_, String>(0))
        .map_err(|e| e.to_string())?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())
}

fn dependency_status(conn: &Connection, dep_id: &str) -> Result<Option<String>, String> {
    conn.query_row(
        "SELECT status FROM haru_aleph_goals WHERE id = ?1",
        params![dep_id],
        |row| row.get::<_, String>(0),
    )
    .optional()
    .map_err(|e| e.to_string())
}

fn unmet_dependencies_conn(conn: &Connection, goal_id: &str) -> Result<Vec<String>, String> {
    let mut unmet = Vec::new();
    for dep in depends_on_conn(conn, goal_id)? {
        match dependency_status(conn, &dep)? {
            Some(status) if status == "completed" => {}
            _ => unmet.push(dep),
        }
    }
    Ok(unmet)
}

fn hydrate(conn: &Connection, raw: RawGoal) -> Result<AlephGoal, String> {
    let depends_on = depends_on_conn(conn, &raw.id)?;
    let required_commands = required_commands_conn(conn, &raw.id)?;
    let mut unmet = Vec::new();
    for dep in &depends_on {
        match dependency_status(conn, dep)? {
            Some(status) if status == "completed" => {}
            _ => unmet.push(dep.clone()),
        }
    }
    Ok(AlephGoal {
        id: raw.id,
        parent_id: raw.parent_id,
        root_id: raw.root_id,
        depth: raw.depth,
        dir: raw.dir,
        title: raw.title,
        goal: raw.goal,
        definition_of_done: raw.definition_of_done,
        required_commands,
        owner_bot_id: raw.owner_bot_id,
        branch: raw.branch,
        worktree_dir: raw.worktree_dir,
        base_sha: raw.base_sha,
        isolation_note: raw.isolation_note,
        status: raw.status,
        deps_ready: unmet.is_empty(),
        unmet_dependencies: unmet,
        depends_on,
        result: raw.result,
        evidence: raw.evidence,
        error: raw.error,
        revision: raw.revision,
        session_id: raw.session_id,
        created_at_ms: raw.created_at_ms,
        updated_at_ms: raw.updated_at_ms,
        started_at_ms: raw.started_at_ms,
        ended_at_ms: raw.ended_at_ms,
    })
}

fn load_raw_goal(conn: &Connection, goal_id: &str) -> Result<Option<RawGoal>, String> {
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {GOAL_COLUMNS} FROM haru_aleph_goals WHERE id = ?1"
        ))
        .map_err(|e| e.to_string())?;
    stmt.query_row(params![goal_id], row_to_raw)
        .optional()
        .map_err(|e| e.to_string())
}

pub fn get_goal_conn(conn: &Connection, goal_id: &str) -> Result<Option<AlephGoal>, String> {
    ensure_schema(conn)?;
    match load_raw_goal(conn, goal_id.trim())? {
        Some(raw) => Ok(Some(hydrate(conn, raw)?)),
        None => Ok(None),
    }
}

/// True when adding `dep_id` as a dependency of `goal_id` would create a cycle.
fn would_cycle(conn: &Connection, goal_id: &str, dep_id: &str) -> Result<bool, String> {
    if goal_id == dep_id {
        return Ok(true);
    }
    // Walk the dependency graph starting at `dep_id`; if we reach `goal_id`,
    // then `dep_id` already (transitively) depends on `goal_id`.
    let mut seen: HashSet<String> = HashSet::new();
    let mut stack: Vec<String> = vec![dep_id.to_string()];
    while let Some(current) = stack.pop() {
        if !seen.insert(current.clone()) {
            continue;
        }
        for next in depends_on_conn(conn, &current)? {
            if next == goal_id {
                return Ok(true);
            }
            stack.push(next);
        }
    }
    Ok(false)
}

/// Create a goal row. Branch isolation is attached afterwards by the tool
/// layer (`attach_isolation_conn`) because worktree creation is async.
pub fn create_goal_conn(
    conn: &Connection,
    input: &GoalCreate,
    now: i64,
) -> Result<AlephGoal, String> {
    ensure_schema(conn)?;
    let tx = rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    let conn: &Connection = &tx;
    let goal_text = input.goal.trim().to_string();
    if goal_text.is_empty() {
        return Err("goal must not be empty".to_string());
    }
    if goal_text.len() > MAX_GOAL_TEXT_BYTES {
        return Err(format!(
            "goal is too large ({} bytes; max {})",
            goal_text.len(),
            MAX_GOAL_TEXT_BYTES
        ));
    }
    let dir = input.dir.trim().trim_end_matches(['/', '\\']).to_string();
    if dir.is_empty() {
        return Err("dir is required (or pass parent_id to inherit the parent's dir)".to_string());
    }

    let requested_parent = input
        .parent_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let (parent_id, root_id, depth) = match requested_parent {
        Some(parent_id) => {
            let parent = load_raw_goal(conn, parent_id)?
                .ok_or_else(|| format!("Parent goal '{}' was not found", parent_id))?;
            if !parent.dir.is_empty() && normalize_resource(&parent.dir) != normalize_resource(&dir)
            {
                return Err(format!(
                    "Child goal dir '{}' does not match parent goal dir '{}'",
                    dir, parent.dir
                ));
            }
            let depth = parent.depth + 1;
            if depth > MAX_GOAL_DEPTH {
                return Err(format!(
                    "Goal tree depth {} exceeds the maximum of {}",
                    depth, MAX_GOAL_DEPTH
                ));
            }
            (Some(parent.id.clone()), parent.root_id.clone(), depth)
        }
        None => (None, String::new(), 0),
    };

    let mut deps: Vec<String> = Vec::new();
    for dep in &input.depends_on {
        let dep = dep.trim();
        if dep.is_empty() || deps.iter().any(|d| d == dep) {
            continue;
        }
        if dep == requested_parent.unwrap_or("") {
            return Err("A goal cannot depend on its own parent".to_string());
        }
        if load_raw_goal(conn, dep)?.is_none() {
            return Err(format!("Dependency goal '{}' was not found", dep));
        }
        deps.push(dep.to_string());
        if deps.len() > MAX_GOAL_DEPS {
            return Err(format!("At most {} dependencies per goal", MAX_GOAL_DEPS));
        }
    }

    let id = format!("goal-{}", uuid::Uuid::new_v4());
    let root_id = if root_id.is_empty() {
        id.clone()
    } else {
        root_id
    };
    let title = input
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(120).collect::<String>())
        .unwrap_or_else(|| goal_text.chars().take(80).collect());
    let dod: Vec<String> = input
        .definition_of_done
        .iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .take(MAX_DOD_ITEMS)
        .collect();
    let required_commands = normalize_required_commands(&input.required_commands)?;

    let unmet = {
        let mut unmet = Vec::new();
        for dep in &deps {
            match dependency_status(conn, dep)? {
                Some(status) if status == "completed" => {}
                _ => unmet.push(dep.clone()),
            }
        }
        unmet
    };
    let status = if unmet.is_empty() { "ready" } else { "blocked" };

    conn.execute(
        "INSERT INTO haru_aleph_goals
           (id, parent_id, root_id, depth, dir, title, goal, definition_of_done,
            owner_bot_id, branch, worktree_dir, base_sha, isolation_note, status,
            result, evidence, error, revision, session_id,
            created_at_ms, updated_at_ms, started_at_ms, ended_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, NULL, NULL, NULL, NULL, ?10,
                 NULL, NULL, NULL, NULL, NULL, ?11, ?11, NULL, NULL)",
        params![
            &id,
            &parent_id,
            &root_id,
            depth,
            &dir,
            &title,
            &goal_text,
            serde_json::to_string(&dod).unwrap_or_else(|_| "[]".to_string()),
            &input.owner_bot_id,
            &status,
            now,
        ],
    )
    .map_err(|e| e.to_string())?;

    for dep in &deps {
        conn.execute(
            "INSERT OR IGNORE INTO haru_aleph_goal_deps (goal_id, depends_on_id, created_at_ms)
             VALUES (?1, ?2, ?3)",
            params![&id, dep, now],
        )
        .map_err(|e| e.to_string())?;
    }

    for command in &required_commands {
        conn.execute(
            "INSERT OR IGNORE INTO haru_aleph_goal_required_commands (goal_id, command, created_at_ms)
             VALUES (?1, ?2, ?3)",
            params![&id, command, now],
        )
        .map_err(|e| e.to_string())?;
    }

    let goal = get_goal_conn(conn, &id)?.ok_or_else(|| "goal was not persisted".to_string())?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(goal)
}

/// Record the isolated checkout a goal was given (or why isolation degraded).
pub fn attach_isolation_conn(
    conn: &Connection,
    goal_id: &str,
    branch: Option<&str>,
    worktree_dir: Option<&str>,
    base_sha: Option<&str>,
    isolation_note: Option<&str>,
    now: i64,
) -> Result<AlephGoal, String> {
    ensure_schema(conn)?;
    conn.execute(
        "UPDATE haru_aleph_goals
            SET branch = ?2, worktree_dir = ?3, base_sha = ?4, isolation_note = ?5, updated_at_ms = ?6
          WHERE id = ?1",
        params![goal_id, branch, worktree_dir, base_sha, isolation_note, now],
    )
    .map_err(|e| e.to_string())?;
    get_goal_conn(conn, goal_id)?.ok_or_else(|| format!("Goal '{}' was not found", goal_id))
}

pub fn list_goals_conn(
    conn: &Connection,
    filter: &GoalListFilter,
) -> Result<Vec<AlephGoal>, String> {
    ensure_schema(conn)?;
    let limit = filter
        .limit
        .unwrap_or(DEFAULT_GOAL_LIST)
        .clamp(1, MAX_GOAL_LIST);
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {GOAL_COLUMNS} FROM haru_aleph_goals ORDER BY created_at_ms ASC, id ASC"
        ))
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], row_to_raw)
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    let dir_norm = filter.dir.as_deref().map(normalize_resource);
    let mut out = Vec::new();
    for raw in rows {
        if let Some(dir) = &dir_norm {
            if normalize_resource(&raw.dir) != *dir {
                continue;
            }
        }
        if let Some(root_id) = &filter.root_id {
            if &raw.root_id != root_id {
                continue;
            }
        }
        if let Some(parent_id) = &filter.parent_id {
            if raw.parent_id.as_deref() != Some(parent_id.as_str()) {
                continue;
            }
        }
        if let Some(status) = &filter.status {
            if &raw.status != status {
                continue;
            }
        }
        if let Some(owner) = &filter.owner_bot_id {
            if raw.owner_bot_id.as_deref() != Some(owner.as_str()) {
                continue;
            }
        }
        if !filter.include_terminal
            && matches!(raw.status.as_str(), "completed" | "failed" | "cancelled")
        {
            continue;
        }
        out.push(hydrate(conn, raw)?);
        if out.len() >= limit {
            break;
        }
    }
    Ok(out)
}

/// All descendant ids of `root_id`, including `root_id` itself.
pub fn subtree_ids_conn(conn: &Connection, root_id: &str) -> Result<Vec<String>, String> {
    ensure_schema(conn)?;
    let mut stmt = conn
        .prepare("SELECT id, parent_id FROM haru_aleph_goals")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
        })
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    let mut children: HashMap<String, Vec<String>> = HashMap::new();
    for (id, parent) in rows {
        if let Some(parent) = parent {
            children.entry(parent).or_default().push(id);
        }
    }
    let mut out = Vec::new();
    let mut stack = vec![root_id.to_string()];
    while let Some(current) = stack.pop() {
        if out.contains(&current) {
            continue;
        }
        out.push(current.clone());
        if let Some(kids) = children.get(&current) {
            stack.extend(kids.iter().cloned());
        }
    }
    Ok(out)
}

fn unblock_dependents_conn(
    conn: &Connection,
    completed_id: &str,
    now: i64,
) -> Result<Vec<String>, String> {
    let mut stmt = conn
        .prepare("SELECT goal_id FROM haru_aleph_goal_deps WHERE depends_on_id = ?1")
        .map_err(|e| e.to_string())?;
    let dependents = stmt
        .query_map(params![completed_id], |row| row.get::<_, String>(0))
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    let mut unblocked = Vec::new();
    for dependent in dependents {
        let Some(raw) = load_raw_goal(conn, &dependent)? else {
            continue;
        };
        if raw.status != "blocked" {
            continue;
        }
        if unmet_dependencies_conn(conn, &dependent)?.is_empty() {
            conn.execute(
                "UPDATE haru_aleph_goals SET status = 'ready', updated_at_ms = ?2 WHERE id = ?1",
                params![&dependent, now],
            )
            .map_err(|e| e.to_string())?;
            unblocked.push(dependent);
        }
    }
    Ok(unblocked)
}

/// Apply a patch to a goal: status transitions (with dependency gating),
/// result/evidence, dependency edits and session binding.
pub fn update_goal_conn(
    conn: &Connection,
    goal_id: &str,
    patch: &GoalPatch,
    now: i64,
) -> Result<GoalUpdateOutcome, String> {
    ensure_schema(conn)?;
    let goal_id = goal_id.trim();
    // One immediate transaction: dependency edits, the status change and the
    // dependent unblock are all-or-nothing, and the check-then-write below
    // cannot interleave with another session. An early `return Err` drops the
    // transaction and rolls everything back.
    let tx = rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    let raw =
        load_raw_goal(&tx, goal_id)?.ok_or_else(|| format!("Goal '{}' was not found", goal_id))?;

    // 1. Dependency edits first, so a status change in the same call sees the
    //    final dependency set.
    for dep in &patch.remove_depends_on {
        tx.execute(
            "DELETE FROM haru_aleph_goal_deps WHERE goal_id = ?1 AND depends_on_id = ?2",
            params![goal_id, dep.trim()],
        )
        .map_err(|e| e.to_string())?;
    }
    let mut current_deps = depends_on_conn(&tx, goal_id)?;
    for dep in &patch.add_depends_on {
        let dep = dep.trim();
        if dep.is_empty() || current_deps.iter().any(|d| d == dep) {
            continue;
        }
        if dep == goal_id {
            return Err("A goal cannot depend on itself".to_string());
        }
        if load_raw_goal(&tx, dep)?.is_none() {
            return Err(format!("Dependency goal '{}' was not found", dep));
        }
        if would_cycle(&tx, goal_id, dep)? {
            return Err(format!(
                "Adding dependency '{}' to '{}' would create a cycle",
                dep, goal_id
            ));
        }
        if current_deps.len() >= MAX_GOAL_DEPS {
            return Err(format!("At most {} dependencies per goal", MAX_GOAL_DEPS));
        }
        tx.execute(
            "INSERT OR IGNORE INTO haru_aleph_goal_deps (goal_id, depends_on_id, created_at_ms)
             VALUES (?1, ?2, ?3)",
            params![goal_id, dep, now],
        )
        .map_err(|e| e.to_string())?;
        current_deps.push(dep.to_string());
    }

    let unmet = unmet_dependencies_conn(&tx, goal_id)?;
    let mut status = raw.status.clone();
    let mut started_at = raw.started_at_ms;
    let mut ended_at = raw.ended_at_ms;
    let mut error = patch.error.clone().or(raw.error.clone());
    let mut released_leases = 0usize;
    let mut unblocked: Vec<String> = Vec::new();
    let mut completed_now = false;

    if let Some(requested) = &patch.status {
        let target = normalize_status(requested)?;
        if !allowed_transition(&raw.status, &target) {
            return Err(format!(
                "Goal '{}' cannot move from '{}' to '{}'",
                goal_id, raw.status, target
            ));
        }
        if matches!(target.as_str(), "in_progress" | "completed") && !unmet.is_empty() {
            return Err(format!(
                "Goal '{}' is blocked by unfinished dependencies: {}. Complete them first.",
                goal_id,
                unmet.join(", ")
            ));
        }
        status = target.clone();
        match target.as_str() {
            "in_progress" => {
                if started_at.is_none() {
                    started_at = Some(now);
                }
                error = patch.error.clone();
            }
            "completed" => {
                if started_at.is_none() {
                    started_at = Some(now);
                }
                ended_at = Some(now);
                error = None;
                released_leases = super::leases::release_all_for_goal_conn(&tx, goal_id)?;
                // Dependents are unblocked after this goal's status is written
                // below; the dependency scan reads the committed status.
                completed_now = true;
            }
            "failed" | "cancelled" => {
                ended_at = Some(now);
                released_leases = super::leases::release_all_for_goal_conn(&tx, goal_id)?;
            }
            _ => {}
        }
    } else if matches!(raw.status.as_str(), "pending" | "ready" | "blocked") {
        // Dependency edits can move a goal between ready and blocked.
        status = if unmet.is_empty() {
            "ready".to_string()
        } else {
            "blocked".to_string()
        };
    }

    let result = patch.result.clone().or(raw.result.clone());
    let evidence = patch.evidence.clone().or(raw.evidence.clone());
    let revision = patch.revision.clone().or(raw.revision.clone());
    let session_id = patch.session_id.clone().or(raw.session_id.clone());

    tx.execute(
        "UPDATE haru_aleph_goals
            SET status = ?2, result = ?3, evidence = ?4, error = ?5, revision = ?6,
                session_id = ?7, started_at_ms = ?8, ended_at_ms = ?9, updated_at_ms = ?10
          WHERE id = ?1",
        params![
            goal_id,
            &status,
            &result,
            &evidence,
            &error,
            &revision,
            &session_id,
            started_at,
            ended_at,
            now,
        ],
    )
    .map_err(|e| e.to_string())?;

    if completed_now {
        unblocked = unblock_dependents_conn(&tx, goal_id, now)?;
    }

    let goal =
        get_goal_conn(&tx, goal_id)?.ok_or_else(|| format!("Goal '{}' was not found", goal_id))?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(GoalUpdateOutcome {
        goal,
        unblocked,
        released_leases,
    })
}

// -- Session binding ---------------------------------------------------------

lazy_static! {
    /// Which crew goal the active harness session is working on. A session
    /// that names a goal in any crew tool is bound to it, so later write tools
    /// executed in that session are checked against the goal's leases and
    /// dependency status. In-memory only: sessions do not survive a restart.
    static ref SESSION_GOALS: Mutex<HashMap<String, String>> = Mutex::new(HashMap::new());
}

pub fn bind_session_to_goal(session_id: &str, goal_id: &str) {
    let session_id = session_id.trim();
    let goal_id = goal_id.trim();
    if session_id.is_empty() || goal_id.is_empty() {
        return;
    }
    SESSION_GOALS
        .lock()
        .insert(session_id.to_string(), goal_id.to_string());
}

pub fn goal_for_session(session_id: &str) -> Option<String> {
    SESSION_GOALS.lock().get(session_id.trim()).cloned()
}

pub fn unbind_session(session_id: &str) {
    SESSION_GOALS.lock().remove(session_id.trim());
}

/// Test helper: drop every in-memory session binding.
#[cfg(test)]
pub(crate) fn clear_session_bindings_for_test() {
    SESSION_GOALS.lock().clear();
}

// -- Revision helpers --------------------------------------------------------

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct GitState {
    /// `git rev-parse HEAD`, when the checkout is a git repository with a commit.
    pub revision: Option<String>,
    /// Fingerprint of the uncommitted working tree (empty when clean). Any
    /// content change to a tracked or untracked file changes this hash.
    pub dirty_hash: String,
}

fn git_capture(dir: &str, args: &[&str]) -> Result<String, String> {
    let output = crate::git::git_command(dir)
        .args(args)
        .output()
        .map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
    }
    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}

fn hash_text(text: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(text.as_bytes());
    format!("{:x}", hasher.finalize())
}

/// Content fingerprint of the untracked files in a checkout.
///
/// `git status --porcelain` lists untracked files by name only, so without this
/// editing a brand-new file would leave the dirty hash unchanged and a recorded
/// test run would look fresh. Reads are capped (8 MiB per file, 32 MiB total)
/// and every entry always carries its path and length, so the fingerprint is
/// deterministic and cheap on large trees.
fn untracked_fingerprint(checkout: &str) -> String {
    use std::io::Read as _;

    const MAX_FILE_BYTES: u64 = 8 * 1024 * 1024;
    const MAX_TOTAL_BYTES: u64 = 32 * 1024 * 1024;
    let Ok(listing) = git_capture(
        checkout,
        &["ls-files", "--others", "--exclude-standard", "-z"],
    ) else {
        return String::new();
    };
    let mut out = String::new();
    let mut hashed: u64 = 0;
    for rel in listing.split('\0').filter(|entry| !entry.is_empty()) {
        let path = std::path::Path::new(checkout).join(rel);
        let Ok(meta) = std::fs::metadata(&path) else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let len = meta.len();
        out.push_str(&format!("{rel}:{len}:"));
        if hashed.saturating_add(len.min(MAX_FILE_BYTES)) <= MAX_TOTAL_BYTES {
            if let Ok(file) = std::fs::File::open(&path) {
                let mut bytes = Vec::new();
                if file.take(MAX_FILE_BYTES).read_to_end(&mut bytes).is_ok() {
                    hashed = hashed.saturating_add(bytes.len() as u64);
                    out.push_str(&hash_text(&String::from_utf8_lossy(&bytes)));
                }
            }
        }
        out.push('\n');
    }
    out
}

/// Revision + dirty fingerprint of a checkout. Degrades to `revision: None`
/// and an empty dirty hash outside git so callers never fail on a plain folder.
pub fn git_state(checkout: &str) -> GitState {
    let revision = git_capture(checkout, &["rev-parse", "HEAD"])
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let status = git_capture(checkout, &["status", "--porcelain"]).unwrap_or_default();
    let dirty_hash = if status.trim().is_empty() {
        String::new()
    } else {
        let unstaged = git_capture(checkout, &["diff"]).unwrap_or_default();
        let staged = git_capture(checkout, &["diff", "--cached"]).unwrap_or_default();
        let untracked = untracked_fingerprint(checkout);
        hash_text(&format!("{status}\n{unstaged}\n{staged}\n{untracked}"))
    };
    GitState {
        revision,
        dirty_hash,
    }
}

/// The checkout a goal's work happens in: its isolated worktree when one was
/// created, otherwise the project directory.
pub fn goal_checkout(goal: &AlephGoal) -> String {
    goal.worktree_dir
        .clone()
        .filter(|dir| !dir.trim().is_empty())
        .unwrap_or_else(|| goal.dir.clone())
}

// -- Bound checkout ----------------------------------------------------------

/// Strip the Windows verbatim prefix `\\?\` that `canonicalize` adds, so the
/// path stays usable by ordinary filesystem APIs.
fn strip_verbatim_prefix(path: std::path::PathBuf) -> std::path::PathBuf {
    #[cfg(windows)]
    {
        let text = path.to_string_lossy();
        if let Some(rest) = text.strip_prefix(r"\\?\") {
            let stripped = match rest.strip_prefix("UNC\\") {
                Some(unc) => format!(r"\\{unc}"),
                None => rest.to_string(),
            };
            return std::path::PathBuf::from(stripped);
        }
    }
    path
}

fn canonical_dir(path: &str) -> Result<std::path::PathBuf, String> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err("Empty path".to_string());
    }
    std::fs::canonicalize(trimmed)
        .map(strip_verbatim_prefix)
        .map_err(|e| format!("Cannot resolve '{}': {e}", trimmed))
}

/// The git common dir of `dir`, when it is a git checkout. Every worktree of a
/// repository resolves to the same value, which makes it a reliable
/// "same project" test.
fn git_common_dir(dir: &std::path::Path) -> Option<std::path::PathBuf> {
    let dir_str = dir.to_string_lossy();
    let output = crate::git::git_command(dir_str.as_ref())
        .args(["rev-parse", "--git-common-dir"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let raw = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if raw.is_empty() {
        return None;
    }
    let path = std::path::Path::new(&raw);
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        dir.join(path)
    };
    canonical_dir(&absolute.to_string_lossy()).ok()
}

fn same_git_project(a: &std::path::Path, b: &std::path::Path) -> bool {
    match (git_common_dir(a), git_common_dir(b)) {
        (Some(left), Some(right)) => left == right,
        _ => false,
    }
}

/// The canonical checkout a session bound to a crew goal should run in.
///
/// `None` when the session has no active goal binding, the goal is already
/// terminal, or the goal was explicitly created without isolation
/// (`isolate=false`). Otherwise the goal's isolated worktree is returned only
/// after validating that `sandbox_root` belongs to the same project: it must be
/// the project dir, the goal worktree, or a descendant of either - or another
/// checkout of the same git repository (a thread worktree). A missing goal, a
/// failed isolation or a goal without a usable checkout is an error, never a
/// silent fallback to the shared project dir.
pub fn bound_checkout(
    app: &tauri::AppHandle,
    session_id: &str,
    sandbox_root: &str,
) -> Result<Option<String>, String> {
    let Some(goal_id) = goal_for_session(session_id) else {
        return Ok(None);
    };
    let conn = db_conn(app)?;
    let Some(goal) = get_goal_conn(&conn, &goal_id)? else {
        return Err(format!(
            "Session '{}' is bound to crew goal '{}' which no longer exists.",
            session_id.trim(),
            goal_id
        ));
    };
    resolve_bound_checkout(&goal, sandbox_root)
}

/// Validation half of [`bound_checkout`], separated so it is testable without a
/// Tauri handle or database.
pub fn resolve_bound_checkout(
    goal: &AlephGoal,
    sandbox_root: &str,
) -> Result<Option<String>, String> {
    if matches!(goal.status.as_str(), "completed" | "failed" | "cancelled") {
        return Ok(None);
    }
    let worktree = match goal
        .worktree_dir
        .as_deref()
        .map(str::trim)
        .filter(|dir| !dir.is_empty())
    {
        Some(worktree) => worktree,
        None => {
            // Explicitly created without isolation is a valid mode: there is
            // no checkout to redirect to. A failed or missing isolation is not
            // and stays an error.
            if goal
                .isolation_note
                .as_deref()
                .is_some_and(|note| note.starts_with(ISOLATION_DISABLED_NOTE))
            {
                return Ok(None);
            }
            let note = goal
                .isolation_note
                .as_deref()
                .map(|note| format!(" ({note})"))
                .unwrap_or_default();
            return Err(format!(
                "Goal '{}' has no isolated checkout{}; refusing to redirect the session. Recreate the goal with isolation enabled.",
                goal.id, note
            ));
        }
    };
    if goal
        .branch
        .as_deref()
        .map(str::trim)
        .filter(|branch| !branch.is_empty())
        .is_none()
    {
        return Err(format!(
            "Goal '{}' has an isolated checkout but no branch; branch isolation is misconfigured.",
            goal.id
        ));
    }
    let project = canonical_dir(&goal.dir)?;
    let worktree = canonical_dir(worktree)?;
    if !worktree.is_dir() {
        return Err(format!(
            "Goal '{}' checkout '{}' is not a directory.",
            goal.id,
            worktree.display()
        ));
    }
    let sandbox = canonical_dir(sandbox_root)?;
    let in_project = sandbox == project || sandbox.starts_with(&project);
    let in_worktree = sandbox == worktree || sandbox.starts_with(&worktree);
    if !in_project && !in_worktree && !same_git_project(&project, &sandbox) {
        return Err(format!(
            "Sandbox root '{}' does not belong to crew goal '{}' (project '{}', worktree '{}'); refusing a cross-project checkout.",
            sandbox.display(),
            goal.id,
            project.display(),
            worktree.display()
        ));
    }
    Ok(Some(worktree.to_string_lossy().to_string()))
}

// -- Write isolation ---------------------------------------------------------

/// Resolve a tool-supplied path to the project-root-relative lease resource.
///
/// Paths inside the goal's worktree are re-rooted onto the goal's project dir,
/// so two goals working on separate branches of the same project still contend
/// for the same lease key (`<dir>/src/a.rs`).
pub fn lease_resource_for_path(goal: &AlephGoal, sandbox_root: &str, raw_path: &str) -> String {
    let trimmed = raw_path.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let project = normalize_resource(&goal.dir);
    if project.is_empty() {
        return String::new();
    }
    let sandbox = normalize_resource(sandbox_root);
    let worktree = goal
        .worktree_dir
        .as_deref()
        .map(normalize_resource)
        .filter(|w| !w.is_empty());

    // Resolve the caller's path against the sandbox root first: a relative
    // path is relative to the checkout the tool runs in, not to the project.
    let is_absolute = trimmed.starts_with('/')
        || trimmed.starts_with('\\')
        || trimmed.as_bytes().get(1) == Some(&b':');
    let absolute = if is_absolute {
        normalize_resource(trimmed)
    } else {
        normalize_resource(&format!("{sandbox}/{trimmed}"))
    };

    // Re-root the goal's checkout(s) onto the project dir so the lease key is
    // branch-independent: a write in any worktree of the project contends for
    // the same file as a write in the project itself.
    if let Some(worktree) = &worktree {
        if absolute == *worktree {
            return project;
        }
        if let Some(rest) = absolute.strip_prefix(&format!("{worktree}/")) {
            return normalize_resource(&format!("{project}/{rest}"));
        }
    }
    if absolute == project {
        return project;
    }
    if let Some(rest) = absolute.strip_prefix(&format!("{project}/")) {
        return normalize_resource(&format!("{project}/{rest}"));
    }
    // The sandbox root may itself be the checkout root when the goal has no
    // recorded worktree yet.
    if !sandbox.is_empty() && sandbox != project {
        if absolute == sandbox {
            return project;
        }
        if let Some(rest) = absolute.strip_prefix(&format!("{sandbox}/")) {
            return normalize_resource(&format!("{project}/{rest}"));
        }
    }
    absolute
}

/// Decide whether the active goal may write `paths` in `sandbox_root`.
///
/// Rules:
/// 1. A goal that is `blocked`, `completed`, `failed` or `cancelled` may not
///    write — dependency isolation and terminal states are hard gates.
/// 2. A path leased (or overlapped by a directory lease) to a *different*
///    active goal is refused.
/// 3. Once a goal holds any active lease in the project it may only write
///    paths covered by its own leases.
pub fn check_write_isolation_conn(
    conn: &Connection,
    goal: &AlephGoal,
    sandbox_root: &str,
    paths: &[String],
    now: i64,
) -> Result<(), String> {
    if paths.is_empty() {
        return Ok(());
    }
    if !matches!(goal.status.as_str(), "ready" | "in_progress") {
        let unmet = if !goal.unmet_dependencies.is_empty() {
            format!(
                " (unfinished dependencies: {})",
                goal.unmet_dependencies.join(", ")
            )
        } else {
            String::new()
        };
        return Err(format!(
            "Crew goal isolation: goal '{}' is '{}'{}; only ready or in_progress goals may write.",
            goal.id, goal.status, unmet
        ));
    }
    if !goal.unmet_dependencies.is_empty() {
        return Err(format!(
            "Crew goal isolation: goal '{}' has unfinished dependencies: {}; complete them before writing.",
            goal.id,
            goal.unmet_dependencies.join(", ")
        ));
    }
    let leases = super::leases::active_leases_conn(conn, now)?;
    let own: Vec<_> = leases.iter().filter(|l| l.goal_id == goal.id).collect();
    for path in paths {
        let resource = lease_resource_for_path(goal, sandbox_root, path);
        if resource.is_empty() {
            return Err("Crew goal isolation: empty write path".to_string());
        }
        if let Some(holder) = leases
            .iter()
            .find(|l| l.goal_id != goal.id && resources_overlap(&l.resource, &resource))
        {
            return Err(format!(
                "Crew goal isolation: '{}' is leased to goal '{}' (lease expires at {}). \
                 Coordinate through a handoff instead of writing it.",
                path, holder.goal_id, holder.expires_at_ms
            ));
        }
        if !own.is_empty()
            && !own
                .iter()
                .any(|l| resources_overlap(&l.resource, &resource))
        {
            return Err(format!(
                "Crew goal isolation: goal '{}' holds file leases in this project, so '{}' \
                 is outside its ownership. Acquire a lease with crew_lease_acquire first.",
                goal.id, path
            ));
        }
    }
    Ok(())
}

/// Hook called by `swarm::tools` before every file-mutating tool call.
///
/// Returns `Ok(())` when the session is not bound to a crew goal (ordinary
/// agents are untouched) or when the write respects the goal's isolation.
pub fn check_write_isolation(
    app: &tauri::AppHandle,
    sandbox_root: &str,
    session_id: Option<&str>,
    paths: &[String],
) -> Result<(), String> {
    if paths.is_empty() {
        return Ok(());
    }
    let Some(session_id) = session_id.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(());
    };
    let Some(goal_id) = goal_for_session(session_id) else {
        return Ok(());
    };
    let conn = db_conn(app)?;
    let Some(goal) = get_goal_conn(&conn, &goal_id)? else {
        // Fail closed: the session is bound to a goal the store no longer
        // knows, so no lease can vouch for the write.
        return Err(format!(
            "Crew goal isolation: session is bound to crew goal '{}' which no longer exists; refusing file writes.",
            goal_id
        ));
    };
    check_write_isolation_conn(
        &conn,
        &goal,
        sandbox_root,
        paths,
        chrono::Utc::now().timestamp_millis(),
    )
}

// -- Tool argument helpers ---------------------------------------------------

fn arg_str(args: &serde_json::Value, key: &str) -> Option<String> {
    args.get(key)
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn req_str(args: &serde_json::Value, key: &str) -> Result<String, String> {
    arg_str(args, key).ok_or_else(|| format!("Missing required argument '{key}'"))
}

fn arg_bool(args: &serde_json::Value, key: &str, default: bool) -> bool {
    args.get(key).and_then(|v| v.as_bool()).unwrap_or(default)
}

fn arg_u64(args: &serde_json::Value, key: &str) -> Option<u64> {
    args.get(key).and_then(|v| v.as_u64())
}

fn arg_str_list(args: &serde_json::Value, key: &str) -> Option<Vec<String>> {
    args.get(key).and_then(|v| v.as_array()).map(|items| {
        items
            .iter()
            .filter_map(|item| item.as_str())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect()
    })
}

/// Truncate to at most `max` bytes without splitting a UTF-8 character.
pub(crate) fn truncate_bytes(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut end = max;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_string()
}

fn pretty<T: Serialize>(value: &T) -> Result<String, String> {
    serde_json::to_string_pretty(value).map_err(|e| e.to_string())
}

// -- Tool execution ----------------------------------------------------------

pub fn is_aleph_crew_tool(name: &str) -> bool {
    matches!(
        name,
        "crew_goal_create"
            | "crew_goal_list"
            | "crew_goal_update"
            | "crew_lease_acquire"
            | "crew_lease_release"
            | "crew_lease_list"
            | "crew_test_report"
            | "crew_test_status"
            | "crew_world"
            | "crew_handoff_create"
            | "crew_handoff_list"
            | "crew_handoff_update"
    )
}

/// Execute one Aleph crew goal/lease/test/world/handoff tool.
pub async fn execute_tool(
    app: &tauri::AppHandle,
    name: &str,
    args: &serde_json::Value,
    session_id: Option<&str>,
    agent_id: Option<&str>,
) -> Result<String, String> {
    match name {
        "crew_goal_create" => goal_create_tool(app, args, session_id, agent_id).await,
        "crew_goal_list" => goal_list_tool(app, args),
        "crew_goal_update" => goal_update_tool(app, args, session_id),
        "crew_lease_acquire" => lease_acquire_tool(app, args, session_id),
        "crew_lease_release" => lease_release_tool(app, args, session_id),
        "crew_lease_list" => lease_list_tool(app, args),
        "crew_test_report" => test_report_tool(app, args, session_id),
        "crew_test_status" => test_status_tool(app, args),
        "crew_world" => world_tool(app, args),
        "crew_handoff_create" => handoff_create_tool(app, args, session_id, agent_id),
        "crew_handoff_list" => handoff_list_tool(app, args),
        "crew_handoff_update" => handoff_update_tool(app, args, session_id, agent_id),
        other => Err(format!("Unknown Aleph crew tool '{}'", other)),
    }
}

fn infer_bot_id(session_id: Option<&str>, agent_id: Option<&str>) -> Option<String> {
    if let Some(session) = session_id {
        if let Some(ctx) = crate::agent::bots::crew_session_context(session) {
            if !ctx.bot_id.trim().is_empty() {
                return Some(ctx.bot_id);
            }
        }
    }
    agent_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

async fn goal_create_tool(
    app: &tauri::AppHandle,
    args: &serde_json::Value,
    session_id: Option<&str>,
    agent_id: Option<&str>,
) -> Result<String, String> {
    let goal = req_str(args, "goal")?;
    let parent_id = arg_str(args, "parent_id");
    let mut dir = arg_str(args, "dir").unwrap_or_default();
    let owner = arg_str(args, "owner_bot_id").or_else(|| infer_bot_id(session_id, agent_id));
    let definition_of_done = arg_str_list(args, "definition_of_done").unwrap_or_default();
    let depends_on = arg_str_list(args, "depends_on").unwrap_or_default();
    let isolate = arg_bool(args, "isolate", true);

    let conn = db_conn(app)?;
    // A child without an explicit dir inherits its parent's dir, and an
    // isolated child branches from its parent's isolated branch when it has one.
    let mut parent_branch: Option<String> = None;
    if let Some(parent_id) = &parent_id {
        let parent = get_goal_conn(&conn, parent_id)?
            .ok_or_else(|| format!("Parent goal '{}' was not found", parent_id))?;
        if dir.is_empty() {
            dir = parent.dir.clone();
        }
        parent_branch = parent.branch.clone();
    }
    if dir.is_empty() {
        return Err("Missing required argument 'dir' (or pass parent_id)".to_string());
    }

    let input = GoalCreate {
        goal,
        title: arg_str(args, "title"),
        dir: dir.clone(),
        parent_id: parent_id.clone(),
        owner_bot_id: owner,
        definition_of_done,
        depends_on,
        required_commands: arg_str_list(args, "required_commands").unwrap_or_default(),
    };
    let created = create_goal_conn(&conn, &input, now_ms())?;

    // Branch isolation: reuse the per-thread worktree machinery keyed by goal
    // id. Failure (not trusted / not a git repo) degrades to a recorded note.
    let mut goal = created;
    if isolate {
        let base_ref = parent_branch;
        match crate::agent::worktree::harness_worktree_create(
            goal.id.clone(),
            dir.clone(),
            base_ref,
        )
        .await
        {
            Ok(worktree) => {
                goal = attach_isolation_conn(
                    &conn,
                    &goal.id,
                    Some(&worktree.branch),
                    Some(&worktree.worktree_dir),
                    Some(&worktree.base_sha),
                    None,
                    now_ms(),
                )?;
            }
            Err(error) => {
                goal = attach_isolation_conn(
                    &conn,
                    &goal.id,
                    None,
                    None,
                    None,
                    Some(&format!(
                        "Branch isolation unavailable; goal shares '{dir}': {error}"
                    )),
                    now_ms(),
                )?;
            }
        }
    } else {
        goal = attach_isolation_conn(
            &conn,
            &goal.id,
            None,
            None,
            None,
            Some(ISOLATION_DISABLED_NOTE),
            now_ms(),
        )?;
    }

    if let Some(session) = session_id {
        bind_session_to_goal(session, &goal.id);
    }
    let worktree = goal.worktree_dir.clone();
    let branch = goal.branch.clone();
    Ok(pretty(&serde_json::json!({
        "goal": goal,
        "worktree": worktree,
        "branch": branch,
        "note": "Goal created. Use crew_lease_acquire before editing files and crew_goal_update status=in_progress to start."
    }))?)
}

fn goal_list_tool(app: &tauri::AppHandle, args: &serde_json::Value) -> Result<String, String> {
    let conn = db_conn(app)?;
    let filter = GoalListFilter {
        dir: arg_str(args, "dir"),
        root_id: arg_str(args, "root_id"),
        parent_id: arg_str(args, "parent_id"),
        status: arg_str(args, "status")
            .map(|s| normalize_status(&s))
            .transpose()?,
        owner_bot_id: arg_str(args, "owner_bot_id"),
        include_terminal: arg_bool(args, "include_completed", true),
        limit: arg_u64(args, "limit").map(|v| v as usize),
    };
    let goals = list_goals_conn(&conn, &filter)?;
    Ok(pretty(&serde_json::json!({
        "count": goals.len(),
        "goals": goals,
    }))?)
}

fn goal_update_tool(
    app: &tauri::AppHandle,
    args: &serde_json::Value,
    session_id: Option<&str>,
) -> Result<String, String> {
    let goal_id = req_str(args, "goal_id")?;
    let conn = db_conn(app)?;
    let existing = get_goal_conn(&conn, &goal_id)?
        .ok_or_else(|| format!("Goal '{}' was not found", goal_id))?;

    let requested_status = arg_str(args, "status");
    let completing = requested_status
        .as_deref()
        .map(|s| s.eq_ignore_ascii_case("completed"))
        .unwrap_or(false);
    // A completion is checked against the checkout *before* it is applied: a
    // stale or failing recorded test run blocks it, because the run is keyed
    // to a git revision + dirty fingerprint. Goals with no recorded runs still
    // complete, but the response carries the not-fresh warning.
    let completion_state = if completing {
        Some(git_state(&goal_checkout(&existing)))
    } else {
        None
    };
    if let Some(state) = &completion_state {
        let status = super::revisions::test_status_conn(
            &conn,
            &goal_id,
            state.revision.as_deref().unwrap_or(""),
            &state.dirty_hash,
        )?;
        if status.latest.iter().any(|entry| {
            entry.stale_reason.as_deref() == Some(super::revisions::REQUIRED_COMMAND_NOT_RUN)
        }) {
            return Err(format!(
                "Goal '{goal_id}' has missing required checks. Run and report them with crew_test_report before completing."
            ));
        }
        // Without git there is no revision to compare against, so a run that
        // was recorded without one is not treated as stale here.
        if state.revision.is_some() && !status.stale_commands.is_empty() {
            return Err(format!(
                "Goal '{}' cannot complete: recorded test runs are stale for: {} (the code or working tree changed since they ran). Re-run them and report with crew_test_report first.",
                goal_id,
                status.stale_commands.join(", ")
            ));
        }
        if !status.failing_commands.is_empty() {
            return Err(format!(
                "Goal '{}' cannot complete: the latest recorded run is failing for: {}. Fix them or report a passing run first.",
                goal_id,
                status.failing_commands.join(", ")
            ));
        }
    }
    // Completing a goal records the checkout revision when the caller did not
    // supply one, so revision-aware tests can compare against it.
    let revision = arg_str(args, "revision").or_else(|| {
        completion_state
            .as_ref()
            .and_then(|state| state.revision.clone())
    });
    let bound_session = arg_str(args, "session_id").or_else(|| session_id.map(str::to_string));

    let patch = GoalPatch {
        status: requested_status,
        result: arg_str(args, "result").map(|s| truncate_bytes(&s, MAX_GOAL_RESULT_BYTES)),
        evidence: arg_str(args, "evidence").map(|s| truncate_bytes(&s, MAX_GOAL_RESULT_BYTES)),
        error: arg_str(args, "error"),
        revision,
        session_id: bound_session.clone(),
        add_depends_on: arg_str_list(args, "add_depends_on").unwrap_or_default(),
        remove_depends_on: arg_str_list(args, "remove_depends_on").unwrap_or_default(),
    };
    let outcome = update_goal_conn(&conn, &goal_id, &patch, now_ms())?;

    if let Some(session) = session_id {
        bind_session_to_goal(session, &goal_id);
    }
    if let Some(session) = bound_session.as_deref() {
        bind_session_to_goal(session, &goal_id);
    }

    // Revision-aware test warning on completion: stale or missing tests are
    // reported, never silently ignored.
    let test_status = if outcome.goal.status == "completed" {
        let state = completion_state.unwrap_or_else(|| git_state(&goal_checkout(&outcome.goal)));
        Some(super::revisions::test_status_conn(
            &conn,
            &goal_id,
            state.revision.as_deref().unwrap_or(""),
            &state.dirty_hash,
        )?)
    } else {
        None
    };

    Ok(pretty(&serde_json::json!({
        "goal": outcome.goal,
        "unblocked": outcome.unblocked,
        "released_leases": outcome.released_leases,
        "test_status": test_status,
    }))?)
}

fn bind_from_goal_tool(session_id: Option<&str>, goal_id: &str) {
    if let Some(session) = session_id {
        bind_session_to_goal(session, goal_id);
    }
}

fn lease_acquire_tool(
    app: &tauri::AppHandle,
    args: &serde_json::Value,
    session_id: Option<&str>,
) -> Result<String, String> {
    let goal_id = req_str(args, "goal_id")?;
    let paths = arg_str_list(args, "paths")
        .or_else(|| arg_str(args, "path").map(|p| vec![p]))
        .ok_or("crew_lease_acquire requires 'paths' (array of project-relative files)")?;
    let ttl_ms = arg_u64(args, "ttl_ms");
    let conn = db_conn(app)?;
    let goal = get_goal_conn(&conn, &goal_id)?
        .ok_or_else(|| format!("Goal '{}' was not found", goal_id))?;
    if !matches!(goal.status.as_str(), "ready" | "in_progress") {
        return Err(format!(
            "Goal '{}' is '{}' and cannot lease files. Move it to in_progress first (dependencies must be completed).",
            goal.id, goal.status
        ));
    }
    let leases = super::leases::acquire_leases_conn(&conn, &goal, &paths, ttl_ms, now_ms())?;
    bind_from_goal_tool(session_id, &goal_id);
    Ok(pretty(&serde_json::json!({
        "goal_id": goal_id,
        "leases": leases,
        "note": "While this goal holds leases it may only write leased paths; other goals cannot write them."
    }))?)
}

fn lease_release_tool(
    app: &tauri::AppHandle,
    args: &serde_json::Value,
    session_id: Option<&str>,
) -> Result<String, String> {
    let goal_id = req_str(args, "goal_id")?;
    let paths = arg_str_list(args, "paths");
    let conn = db_conn(app)?;
    let goal = get_goal_conn(&conn, &goal_id)?
        .ok_or_else(|| format!("Goal '{}' was not found", goal_id))?;
    let released = super::leases::release_leases_conn(&conn, &goal, paths.as_deref(), now_ms())?;
    bind_from_goal_tool(session_id, &goal_id);
    Ok(pretty(&serde_json::json!({
        "goal_id": goal_id,
        "released": released,
    }))?)
}

fn lease_list_tool(app: &tauri::AppHandle, args: &serde_json::Value) -> Result<String, String> {
    let conn = db_conn(app)?;
    let leases = super::leases::list_leases_conn(
        &conn,
        arg_str(args, "dir").as_deref(),
        arg_str(args, "goal_id").as_deref(),
        arg_bool(args, "include_expired", false),
        now_ms(),
    )?;
    Ok(pretty(&serde_json::json!({
        "count": leases.len(),
        "leases": leases,
    }))?)
}

fn test_report_tool(
    app: &tauri::AppHandle,
    args: &serde_json::Value,
    session_id: Option<&str>,
) -> Result<String, String> {
    let goal_id = req_str(args, "goal_id")?;
    let command = req_str(args, "command")?;
    let passed = args
        .get("passed")
        .and_then(|v| v.as_bool())
        .ok_or("crew_test_report requires boolean 'passed'")?;
    let conn = db_conn(app)?;
    let goal = get_goal_conn(&conn, &goal_id)?
        .ok_or_else(|| format!("Goal '{}' was not found", goal_id))?;
    let checkout = goal_checkout(&goal);
    let state = git_state(&checkout);
    let explicit_revision = arg_str(args, "revision");
    let revision = explicit_revision
        .clone()
        .or_else(|| state.revision.clone())
        .unwrap_or_default();

    let run = super::revisions::record_test_run_conn(
        &conn,
        &super::revisions::TestRunInput {
            goal_id: goal_id.clone(),
            dir: goal.dir.clone(),
            command,
            passed,
            summary: arg_str(args, "summary").map(|s| s.chars().take(4000).collect()),
            output: arg_str(args, "output").map(|s| s.chars().take(16_000).collect()),
            revision,
            dirty_hash: if explicit_revision.is_some() {
                String::new()
            } else {
                state.dirty_hash.clone()
            },
            files: arg_str_list(args, "files").unwrap_or_default(),
            duration_ms: arg_u64(args, "duration_ms").map(|v| v as i64),
        },
        now_ms(),
    )?;
    bind_from_goal_tool(session_id, &goal_id);

    let matches_current =
        explicit_revision.is_none() || explicit_revision.as_deref() == state.revision.as_deref();
    Ok(pretty(&serde_json::json!({
        "run": run,
        "current_revision": state.revision,
        "current_dirty_hash": state.dirty_hash,
        "matches_current_revision": matches_current,
    }))?)
}

fn test_status_tool(app: &tauri::AppHandle, args: &serde_json::Value) -> Result<String, String> {
    let goal_id = req_str(args, "goal_id")?;
    let conn = db_conn(app)?;
    let goal = get_goal_conn(&conn, &goal_id)?
        .ok_or_else(|| format!("Goal '{}' was not found", goal_id))?;
    let state = git_state(&goal_checkout(&goal));
    let status = super::revisions::test_status_conn(
        &conn,
        &goal_id,
        state.revision.as_deref().unwrap_or(""),
        &state.dirty_hash,
    )?;
    Ok(pretty(&serde_json::json!({
        "goal_id": goal_id,
        "revision": state.revision,
        "dirty_hash": state.dirty_hash,
        "status": status,
    }))?)
}

fn world_tool(app: &tauri::AppHandle, args: &serde_json::Value) -> Result<String, String> {
    let query = crate::world::WorldQuery {
        dir: arg_str(args, "dir"),
        goal_id: arg_str(args, "goal_id"),
        branch: arg_str(args, "branch"),
        bot_id: arg_str(args, "bot_id"),
        status: arg_str(args, "status"),
        kinds: arg_str_list(args, "kinds"),
        viewer: arg_str(args, "viewer"),
    };
    let value = crate::world::world_query(app, &query);
    Ok(pretty(&value)?)
}

fn handoff_create_tool(
    app: &tauri::AppHandle,
    args: &serde_json::Value,
    session_id: Option<&str>,
    agent_id: Option<&str>,
) -> Result<String, String> {
    let goal_id = req_str(args, "goal_id")?;
    let to_bot_id = req_str(args, "to_bot_id")?;
    let summary = req_str(args, "summary")?;
    let conn = db_conn(app)?;
    let goal = get_goal_conn(&conn, &goal_id)?
        .ok_or_else(|| format!("Goal '{}' was not found", goal_id))?;
    if !matches!(goal.status.as_str(), "ready" | "in_progress") {
        return Err(format!(
            "Goal '{}' is '{}' and cannot hand off work; only ready or in_progress goals may create handoffs.",
            goal.id, goal.status
        ));
    }
    let files = arg_str_list(args, "files").unwrap_or_default();
    if !files.is_empty() {
        // A handoff must not advertise files owned by another goal, and when
        // the sender holds leases it must stay inside its own ownership.
        check_write_isolation_conn(&conn, &goal, &goal_checkout(&goal), &files, now_ms())?;
        // A handoff transfers concrete files, so each one must actually be
        // leased by the sender.
        let leases = super::leases::active_leases_conn(&conn, now_ms())?;
        let own: Vec<_> = leases
            .iter()
            .filter(|lease| lease.goal_id == goal.id)
            .collect();
        for file in &files {
            let resource = lease_resource_for_path(&goal, &goal_checkout(&goal), file);
            if !own
                .iter()
                .any(|lease| resources_overlap(&lease.resource, &resource))
            {
                return Err(format!(
                    "Handoff file '{}' is not leased by goal '{}'. Acquire it with crew_lease_acquire before handing it off.",
                    file, goal.id
                ));
            }
        }
    }
    let from_bot_id = arg_str(args, "from_bot_id")
        .or_else(|| infer_bot_id(session_id, agent_id))
        .or_else(|| goal.owner_bot_id.clone())
        .or_else(|| Some("agent".to_string()));
    let state = git_state(&goal_checkout(&goal));
    let handoff = super::handoffs::create_handoff_conn(
        &conn,
        &super::handoffs::HandoffInput {
            goal_id: goal_id.clone(),
            dir: goal.dir.clone(),
            from_bot_id,
            to_bot_id,
            summary,
            files,
            next_steps: arg_str_list(args, "next_steps").unwrap_or_default(),
            open_questions: arg_str_list(args, "open_questions").unwrap_or_default(),
            context: arg_str(args, "context"),
            branch: goal.branch.clone(),
            revision: arg_str(args, "revision").or(state.revision),
        },
        now_ms(),
    )?;
    bind_from_goal_tool(session_id, &goal_id);
    Ok(pretty(&serde_json::json!({
        "handoff": handoff,
        "note": "Handoff created. The recipient accepts it with crew_handoff_update status=accepted."
    }))?)
}

fn handoff_list_tool(app: &tauri::AppHandle, args: &serde_json::Value) -> Result<String, String> {
    let conn = db_conn(app)?;
    let filter = super::handoffs::HandoffFilter {
        goal_id: arg_str(args, "goal_id"),
        dir: arg_str(args, "dir"),
        to_bot_id: arg_str(args, "to_bot_id"),
        from_bot_id: arg_str(args, "from_bot_id"),
        status: arg_str(args, "status").map(|s| s.to_ascii_lowercase()),
        limit: arg_u64(args, "limit").map(|v| v as usize),
    };
    let handoffs = super::handoffs::list_handoffs_conn(&conn, &filter)?;
    Ok(pretty(&serde_json::json!({
        "count": handoffs.len(),
        "handoffs": handoffs,
    }))?)
}

fn handoff_update_tool(
    app: &tauri::AppHandle,
    args: &serde_json::Value,
    session_id: Option<&str>,
    agent_id: Option<&str>,
) -> Result<String, String> {
    let handoff_id = req_str(args, "handoff_id")?;
    let status = req_str(args, "status")?;
    let note = arg_str(args, "note");
    let conn = db_conn(app)?;
    let existing = super::handoffs::get_handoff_conn(&conn, &handoff_id)?
        .ok_or_else(|| format!("Handoff '{}' was not found", handoff_id))?;
    // Only the addressed crew member may move a handoff. An unknown caller is
    // refused rather than trusted (fail closed).
    match infer_bot_id(session_id, agent_id) {
        Some(caller) if caller == existing.to_bot_id => {}
        Some(caller) => {
            return Err(format!(
                "Handoff '{}' is addressed to '{}', not '{}'; only the recipient may update it.",
                handoff_id, existing.to_bot_id, caller
            ));
        }
        None => {
            return Err(format!(
                "Cannot determine the calling crew member; handoff '{}' may only be updated by its recipient '{}'.",
                handoff_id, existing.to_bot_id
            ));
        }
    }
    let handoff = super::handoffs::update_handoff_conn(
        &conn,
        &handoff_id,
        &status,
        note.as_deref(),
        now_ms(),
    )?;
    Ok(pretty(&serde_json::json!({ "handoff": handoff }))?)
}

// -- World board integration -------------------------------------------------

/// Compact markdown for the crew goals/leases in `dir`, appended to the world
/// board so an agent sees goal ownership next to router file claims.
pub fn render_crew_board(app: &tauri::AppHandle, dir: &str, viewer: Option<&str>) -> String {
    let Ok(conn) = db_conn(app) else {
        return String::new();
    };
    let dir_norm = dir.trim().trim_end_matches(['/', '\\']).to_string();
    let Ok(goals) = list_goals_conn(
        &conn,
        &GoalListFilter {
            dir: Some(dir_norm.clone()),
            include_terminal: false,
            limit: Some(MAX_GOAL_LIST),
            ..Default::default()
        },
    ) else {
        return String::new();
    };
    let now = chrono::Utc::now().timestamp_millis();
    let leases = super::leases::list_leases_conn(&conn, Some(&dir_norm), None, false, now)
        .unwrap_or_default();
    if goals.is_empty() && leases.is_empty() {
        return String::new();
    }
    let mut out = String::from("\n## Crew goals (isolated branches)\n");
    if goals.is_empty() {
        out.push_str("- (none)\n");
    }
    for goal in &goals {
        let branch = goal
            .branch
            .as_deref()
            .map(|b| format!(" branch `{b}`"))
            .unwrap_or_default();
        let deps = if goal.unmet_dependencies.is_empty() {
            String::new()
        } else {
            format!(" waiting on {}", goal.unmet_dependencies.join(", "))
        };
        let own = goal.owner_bot_id.as_deref().unwrap_or("-");
        let viewer_tag =
            if viewer.map(|v| v == goal.owner_bot_id.as_deref().unwrap_or("")) == Some(true) {
                " (yours)"
            } else {
                ""
            };
        out.push_str(&format!(
            "- {} [{}]{} — owner {}{}: {}\n",
            goal.id, goal.status, viewer_tag, own, branch, goal.title
        ));
        if !deps.is_empty() {
            out.push_str(&format!("  deps:{deps}\n"));
        }
    }
    if !leases.is_empty() {
        out.push_str("\n### File ownership leases\n");
        for lease in &leases {
            out.push_str(&format!(
                "- {} — leased to goal {} (expires {})\n",
                lease.path, lease.goal_id, lease.expires_at_ms
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::handoffs::{
        create_handoff_conn, list_handoffs_conn, update_handoff_conn, HandoffFilter, HandoffInput,
    };
    use crate::world::leases::{acquire_leases_conn, list_leases_conn, release_leases_conn};
    use crate::world::revisions::{record_test_run_conn, test_status_conn, TestRunInput};

    fn test_conn() -> Connection {
        let conn = Connection::open_in_memory().expect("in-memory db");
        ensure_schema(&conn).expect("schema");
        conn
    }

    fn goal_input(dir: &str, goal: &str) -> GoalCreate {
        GoalCreate {
            goal: goal.to_string(),
            title: None,
            dir: dir.to_string(),
            parent_id: None,
            owner_bot_id: None,
            definition_of_done: vec![],
            depends_on: vec![],
            required_commands: vec![],
        }
    }

    #[test]
    fn failed_check_insert_rolls_back_the_goal() {
        let conn = test_conn();
        ensure_schema(&conn).unwrap();
        conn.execute_batch(
            "CREATE TRIGGER reject_check BEFORE INSERT ON haru_aleph_goal_required_commands
             BEGIN SELECT RAISE(ABORT, 'check unavailable'); END;",
        )
        .unwrap();
        let mut input = goal_input("c:/proj", "atomic goal");
        input.required_commands = vec!["cargo test".into()];
        assert!(create_goal_conn(&conn, &input, 100)
            .unwrap_err()
            .contains("check unavailable"));
        let count: i64 = conn
            .query_row("SELECT count(*) FROM haru_aleph_goals", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 0);
    }

    #[test]
    fn required_commands_are_validated_stored_and_hydrated() {
        let conn = test_conn();
        let mut input = goal_input("c:/proj", "tests");
        input.required_commands = vec![
            " cargo test ".to_string(),
            "cargo test".to_string(),
            String::new(),
            "npm test".to_string(),
        ];
        let goal = create_goal_conn(&conn, &input, 100).unwrap();
        assert_eq!(
            goal.required_commands,
            vec!["cargo test".to_string(), "npm test".to_string()]
        );
        let reloaded = get_goal_conn(&conn, &goal.id).unwrap().unwrap();
        assert_eq!(reloaded.required_commands, goal.required_commands);

        let mut too_many = goal_input("c:/proj", "too many");
        too_many.required_commands = (0..=MAX_REQUIRED_COMMANDS)
            .map(|index| format!("cmd {index}"))
            .collect();
        assert!(create_goal_conn(&conn, &too_many, 101)
            .unwrap_err()
            .contains("At most"));

        let mut too_long = goal_input("c:/proj", "too long");
        too_long.required_commands =
            vec!["x".repeat(crate::world::revisions::MAX_TEST_COMMAND_LEN + 1)];
        assert!(create_goal_conn(&conn, &too_long, 102)
            .unwrap_err()
            .contains("too long"));
    }

    #[test]
    fn a_goal_tree_tracks_parent_root_and_depth() {
        let conn = test_conn();
        let root = create_goal_conn(&conn, &goal_input("c:/proj", "root work"), 100).unwrap();
        assert_eq!(root.root_id, root.id);
        assert_eq!(root.depth, 0);
        assert_eq!(root.status, "ready");

        let mut child_input = goal_input("c:/proj", "child work");
        child_input.parent_id = Some(root.id.clone());
        let child = create_goal_conn(&conn, &child_input, 101).unwrap();
        assert_eq!(child.parent_id.as_deref(), Some(root.id.as_str()));
        assert_eq!(child.root_id, root.id);
        assert_eq!(child.depth, 1);

        let ids = subtree_ids_conn(&conn, &root.id).unwrap();
        assert!(ids.contains(&root.id));
        assert!(ids.contains(&child.id));
    }

    #[test]
    fn a_child_with_a_different_dir_is_refused() {
        let conn = test_conn();
        let root = create_goal_conn(&conn, &goal_input("c:/proj", "root"), 100).unwrap();
        let mut child = goal_input("c:/other", "child");
        child.parent_id = Some(root.id);
        let err = create_goal_conn(&conn, &child, 101).unwrap_err();
        assert!(err.contains("does not match parent"), "{err}");
    }

    #[test]
    fn goal_depth_is_bounded() {
        let conn = test_conn();
        let mut parent = create_goal_conn(&conn, &goal_input("c:/proj", "root"), 100).unwrap();
        for depth in 1..=MAX_GOAL_DEPTH {
            let mut input = goal_input("c:/proj", &format!("level {depth}"));
            input.parent_id = Some(parent.id.clone());
            parent = create_goal_conn(&conn, &input, 100 + depth).unwrap();
            assert_eq!(parent.depth, depth);
        }
        let mut too_deep = goal_input("c:/proj", "too deep");
        too_deep.parent_id = Some(parent.id);
        let err = create_goal_conn(&conn, &too_deep, 200).unwrap_err();
        assert!(err.contains("exceeds the maximum"), "{err}");
    }

    #[test]
    fn a_dependency_blocks_start_until_completed_then_unblocks() {
        let conn = test_conn();
        let first = create_goal_conn(&conn, &goal_input("c:/proj", "first"), 100).unwrap();
        let mut second_input = goal_input("c:/proj", "second");
        second_input.depends_on = vec![first.id.clone()];
        let second = create_goal_conn(&conn, &second_input, 101).unwrap();
        assert_eq!(second.status, "blocked");
        assert_eq!(second.unmet_dependencies, vec![first.id.clone()]);

        let start = update_goal_conn(
            &conn,
            &second.id,
            &GoalPatch {
                status: Some("in_progress".to_string()),
                ..Default::default()
            },
            102,
        )
        .unwrap_err();
        assert!(
            start.contains("blocked by unfinished dependencies"),
            "{start}"
        );

        // Completing the dependency unblocks the dependent.
        update_goal_conn(
            &conn,
            &first.id,
            &GoalPatch {
                status: Some("in_progress".to_string()),
                ..Default::default()
            },
            103,
        )
        .unwrap();
        let outcome = update_goal_conn(
            &conn,
            &first.id,
            &GoalPatch {
                status: Some("completed".to_string()),
                ..Default::default()
            },
            104,
        )
        .unwrap();
        assert_eq!(outcome.unblocked, vec![second.id.clone()]);
        let refreshed = get_goal_conn(&conn, &second.id).unwrap().unwrap();
        assert_eq!(refreshed.status, "ready");
        assert!(refreshed.deps_ready);
    }

    #[test]
    fn a_missing_dependency_and_a_cycle_are_refused() {
        let conn = test_conn();
        let mut missing = goal_input("c:/proj", "needs ghost");
        missing.depends_on = vec!["goal-does-not-exist".to_string()];
        assert!(create_goal_conn(&conn, &missing, 100)
            .unwrap_err()
            .contains("was not found"));

        let a = create_goal_conn(&conn, &goal_input("c:/proj", "a"), 100).unwrap();
        let mut b_input = goal_input("c:/proj", "b");
        b_input.depends_on = vec![a.id.clone()];
        let b = create_goal_conn(&conn, &b_input, 101).unwrap();
        let cycle = update_goal_conn(
            &conn,
            &a.id,
            &GoalPatch {
                add_depends_on: vec![b.id.clone()],
                ..Default::default()
            },
            102,
        )
        .unwrap_err();
        assert!(cycle.contains("cycle"), "{cycle}");
        let self_dep = update_goal_conn(
            &conn,
            &a.id,
            &GoalPatch {
                add_depends_on: vec![a.id.clone()],
                ..Default::default()
            },
            103,
        )
        .unwrap_err();
        assert!(self_dep.contains("itself"), "{self_dep}");
    }

    #[test]
    fn terminal_goals_cannot_be_restarted() {
        let conn = test_conn();
        let goal = create_goal_conn(&conn, &goal_input("c:/proj", "work"), 100).unwrap();
        update_goal_conn(
            &conn,
            &goal.id,
            &GoalPatch {
                status: Some("in_progress".to_string()),
                ..Default::default()
            },
            101,
        )
        .unwrap();
        update_goal_conn(
            &conn,
            &goal.id,
            &GoalPatch {
                status: Some("cancelled".to_string()),
                ..Default::default()
            },
            102,
        )
        .unwrap();
        let err = update_goal_conn(
            &conn,
            &goal.id,
            &GoalPatch {
                status: Some("in_progress".to_string()),
                ..Default::default()
            },
            103,
        )
        .unwrap_err();
        assert!(err.contains("cannot move"), "{err}");
    }

    #[test]
    fn leases_are_exclusive_and_completion_releases_them() {
        let conn = test_conn();
        let a = create_goal_conn(&conn, &goal_input("c:/proj", "a"), 100).unwrap();
        let b = create_goal_conn(&conn, &goal_input("c:/proj", "b"), 101).unwrap();
        let leases = acquire_leases_conn(&conn, &a, &["src/a.rs".to_string()], None, 200).unwrap();
        assert_eq!(leases.len(), 1);
        assert_eq!(leases[0].path, "src/a.rs");

        let conflict =
            acquire_leases_conn(&conn, &b, &["src/a.rs".to_string()], None, 201).unwrap_err();
        assert!(conflict.contains(&a.id), "{conflict}");
        assert!(conflict.contains("src/a.rs"), "{conflict}");

        // Same goal re-acquires (renews) without conflict.
        acquire_leases_conn(&conn, &a, &["src/a.rs".to_string()], None, 202).unwrap();

        update_goal_conn(
            &conn,
            &a.id,
            &GoalPatch {
                status: Some("in_progress".to_string()),
                ..Default::default()
            },
            203,
        )
        .unwrap();
        let done = update_goal_conn(
            &conn,
            &a.id,
            &GoalPatch {
                status: Some("completed".to_string()),
                ..Default::default()
            },
            204,
        )
        .unwrap();
        assert_eq!(done.released_leases, 1);
        // Now b can lease it.
        acquire_leases_conn(&conn, &b, &["src/a.rs".to_string()], None, 205).unwrap();
    }

    #[test]
    fn an_expired_lease_no_longer_blocks() {
        let conn = test_conn();
        let a = create_goal_conn(&conn, &goal_input("c:/proj", "a"), 100).unwrap();
        let b = create_goal_conn(&conn, &goal_input("c:/proj", "b"), 101).unwrap();
        acquire_leases_conn(&conn, &a, &["src/a.rs".to_string()], Some(100), 200).unwrap();
        // Before expiry b is refused.
        assert!(acquire_leases_conn(&conn, &b, &["src/a.rs".to_string()], None, 250).is_err());
        // Requested TTLs below one second are clamped to one second.
        assert!(acquire_leases_conn(&conn, &b, &["src/a.rs".to_string()], None, 1199).is_err());
        acquire_leases_conn(&conn, &b, &["src/a.rs".to_string()], None, 1201).unwrap();
        assert!(list_leases_conn(&conn, Some("c:/proj"), None, false, 1201)
            .unwrap()
            .iter()
            .all(|l| l.goal_id == b.id));
    }

    #[test]
    fn write_isolation_blocks_other_goals_leases_and_unleased_paths() {
        let conn = test_conn();
        let a = create_goal_conn(&conn, &goal_input("c:/proj", "a"), 100).unwrap();
        let b = create_goal_conn(&conn, &goal_input("c:/proj", "b"), 101).unwrap();
        acquire_leases_conn(&conn, &a, &["src/a.rs".to_string()], None, 200).unwrap();

        // b has no leases, but a holds src/a.rs -> refused for b.
        let err = check_write_isolation_conn(&conn, &b, "c:/proj", &["src/a.rs".to_string()], 300)
            .unwrap_err();
        assert!(err.contains(&a.id), "{err}");

        // b may write an unleased file because b holds no leases.
        check_write_isolation_conn(&conn, &b, "c:/proj", &["src/b.rs".to_string()], 300).unwrap();

        // a holds a lease, so it may write src/a.rs but not src/b.rs.
        check_write_isolation_conn(&conn, &a, "c:/proj", &["src/a.rs".to_string()], 300).unwrap();
        let err = check_write_isolation_conn(&conn, &a, "c:/proj", &["src/b.rs".to_string()], 300)
            .unwrap_err();
        assert!(err.contains("outside its ownership"), "{err}");

        // A write inside a goal's isolated worktree maps back to the project
        // lease key.
        let mut isolated = a.clone();
        isolated.worktree_dir = Some("c:/worktrees/proj-a".to_string());
        check_write_isolation_conn(
            &conn,
            &isolated,
            "c:/worktrees/proj-a",
            &["src/a.rs".to_string()],
            300,
        )
        .unwrap();
        let err = check_write_isolation_conn(
            &conn,
            &isolated,
            "c:/worktrees/proj-a",
            &["src/b.rs".to_string()],
            300,
        )
        .unwrap_err();
        assert!(err.contains("outside its ownership"), "{err}");
    }

    #[test]
    fn a_blocked_goal_may_not_lease_or_write() {
        let conn = test_conn();
        let first = create_goal_conn(&conn, &goal_input("c:/proj", "first"), 100).unwrap();
        let mut second_input = goal_input("c:/proj", "second");
        second_input.depends_on = vec![first.id.clone()];
        let second = create_goal_conn(&conn, &second_input, 101).unwrap();
        assert_eq!(second.status, "blocked");
        assert!(acquire_leases_conn(&conn, &second, &["src/b.rs".to_string()], None, 200).is_err());
        let err =
            check_write_isolation_conn(&conn, &second, "c:/proj", &["src/b.rs".to_string()], 200)
                .unwrap_err();
        assert!(err.contains("blocked"), "{err}");
    }

    #[test]
    fn release_leases_frees_only_named_paths_or_all() {
        let conn = test_conn();
        let a = create_goal_conn(&conn, &goal_input("c:/proj", "a"), 100).unwrap();
        acquire_leases_conn(
            &conn,
            &a,
            &["src/a.rs".to_string(), "src/c.rs".to_string()],
            None,
            200,
        )
        .unwrap();
        let released =
            release_leases_conn(&conn, &a, Some(&["src/a.rs".to_string()]), 201).unwrap();
        assert_eq!(released, 1);
        let remaining = list_leases_conn(&conn, Some("c:/proj"), Some(&a.id), false, 201).unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].path, "src/c.rs");
    }

    #[test]
    fn test_runs_are_revision_aware_and_go_stale_on_change() {
        let conn = test_conn();
        let goal = create_goal_conn(&conn, &goal_input("c:/proj", "tests"), 100).unwrap();
        record_test_run_conn(
            &conn,
            &TestRunInput {
                goal_id: goal.id.clone(),
                dir: goal.dir.clone(),
                command: "cargo test".to_string(),
                passed: true,
                summary: Some("ok".to_string()),
                output: None,
                revision: "rev-1".to_string(),
                dirty_hash: String::new(),
                files: vec!["src/a.rs".to_string()],
                duration_ms: Some(1200),
            },
            200,
        )
        .unwrap();

        let fresh = test_status_conn(&conn, &goal.id, "rev-1", "").unwrap();
        assert!(fresh.all_fresh);
        assert!(fresh.stale_commands.is_empty());

        let moved = test_status_conn(&conn, &goal.id, "rev-2", "").unwrap();
        assert!(!moved.all_fresh);
        assert_eq!(moved.stale_commands, vec!["cargo test".to_string()]);
        assert!(!moved.latest.is_empty());
        assert_eq!(
            moved.latest[0].stale_reason.as_deref(),
            Some("revision changed")
        );

        // Same revision but dirty working tree is also stale.
        let dirty = test_status_conn(&conn, &goal.id, "rev-1", "dirty-hash").unwrap();
        assert!(!dirty.all_fresh);
        assert_eq!(dirty.stale_commands, vec!["cargo test".to_string()]);

        // A newer passing run on the new revision restores freshness.
        record_test_run_conn(
            &conn,
            &TestRunInput {
                goal_id: goal.id.clone(),
                dir: goal.dir.clone(),
                command: "cargo test".to_string(),
                passed: true,
                summary: None,
                output: None,
                revision: "rev-2".to_string(),
                dirty_hash: String::new(),
                files: vec![],
                duration_ms: None,
            },
            300,
        )
        .unwrap();
        let refreshed = test_status_conn(&conn, &goal.id, "rev-2", "").unwrap();
        assert!(refreshed.all_fresh);
        assert_eq!(refreshed.latest.len(), 1, "latest run per command wins");
    }

    #[test]
    fn handoffs_track_status_transitions() {
        let conn = test_conn();
        let goal = create_goal_conn(&conn, &goal_input("c:/proj", "handoff"), 100).unwrap();
        let handoff = create_handoff_conn(
            &conn,
            &HandoffInput {
                goal_id: goal.id.clone(),
                dir: goal.dir.clone(),
                from_bot_id: Some("nova".to_string()),
                to_bot_id: "ember".to_string(),
                summary: "auth refactor done, wire UI".to_string(),
                files: vec!["src/auth.rs".to_string()],
                next_steps: vec!["update login form".to_string()],
                open_questions: vec!["keep legacy token?".to_string()],
                context: Some("branch ready".to_string()),
                branch: Some("haru/goal-a".to_string()),
                revision: Some("rev-1".to_string()),
            },
            200,
        )
        .unwrap();
        assert_eq!(handoff.status, "pending");

        let listed = list_handoffs_conn(
            &conn,
            &HandoffFilter {
                goal_id: Some(goal.id.clone()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(listed.len(), 1);

        let accepted =
            update_handoff_conn(&conn, &handoff.id, "accepted", Some("on it"), 210).unwrap();
        assert_eq!(accepted.status, "accepted");
        assert!(accepted.accepted_at_ms.is_some());

        let done = update_handoff_conn(&conn, &handoff.id, "completed", None, 220).unwrap();
        assert_eq!(done.status, "completed");

        // A completed handoff cannot be re-opened.
        let err = update_handoff_conn(&conn, &handoff.id, "accepted", None, 230).unwrap_err();
        assert!(err.contains("cannot move"), "{err}");
    }

    #[test]
    fn lease_resource_maps_worktree_paths_to_the_project() {
        let mut goal = AlephGoal {
            id: "goal-1".to_string(),
            parent_id: None,
            root_id: "goal-1".to_string(),
            depth: 0,
            dir: "C:/Work/Proj".to_string(),
            title: "t".to_string(),
            goal: "g".to_string(),
            definition_of_done: vec![],
            required_commands: vec![],
            owner_bot_id: None,
            branch: Some("haru/goal-1".to_string()),
            worktree_dir: Some("C:/Worktrees/proj-1".to_string()),
            base_sha: None,
            isolation_note: None,
            status: "ready".to_string(),
            depends_on: vec![],
            unmet_dependencies: vec![],
            deps_ready: true,
            result: None,
            evidence: None,
            error: None,
            revision: None,
            session_id: None,
            created_at_ms: 0,
            updated_at_ms: 0,
            started_at_ms: None,
            ended_at_ms: None,
        };
        assert_eq!(
            lease_resource_for_path(&goal, "C:/Worktrees/proj-1", "src/a.rs"),
            "c:/work/proj/src/a.rs"
        );
        assert_eq!(
            lease_resource_for_path(&goal, "C:/Worktrees/proj-1", "C:/Worktrees/proj-1/src/a.rs"),
            "c:/work/proj/src/a.rs"
        );
        goal.worktree_dir = None;
        assert_eq!(
            lease_resource_for_path(&goal, "C:/Work/Proj", "src/a.rs"),
            "c:/work/proj/src/a.rs"
        );
    }

    #[test]
    fn session_bindings_map_sessions_to_goals() {
        clear_session_bindings_for_test();
        bind_session_to_goal("s1", "goal-1");
        assert_eq!(goal_for_session("s1").as_deref(), Some("goal-1"));
        assert_eq!(goal_for_session("other"), None);
        unbind_session("s1");
        assert_eq!(goal_for_session("s1"), None);
    }

    // -- bound checkout ------------------------------------------------------

    fn bound_goal(dir: &str, worktree: Option<&str>, status: &str) -> AlephGoal {
        AlephGoal {
            id: "goal-bound".to_string(),
            parent_id: None,
            root_id: "goal-bound".to_string(),
            depth: 0,
            dir: dir.to_string(),
            title: "bound".to_string(),
            goal: "bound goal".to_string(),
            definition_of_done: vec![],
            required_commands: vec![],
            owner_bot_id: Some("nova".to_string()),
            branch: worktree.map(|_| "haru/goal-bound".to_string()),
            worktree_dir: worktree.map(str::to_string),
            base_sha: None,
            isolation_note: None,
            status: status.to_string(),
            depends_on: vec![],
            unmet_dependencies: vec![],
            deps_ready: true,
            result: None,
            evidence: None,
            error: None,
            revision: None,
            session_id: None,
            created_at_ms: 0,
            updated_at_ms: 0,
            started_at_ms: None,
            ended_at_ms: None,
        }
    }

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("haru-world-{tag}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    #[test]
    fn a_bound_checkout_resolves_the_canonical_worktree() {
        let root = temp_dir("bound-checkout");
        let project = root.join("project");
        let worktree = root.join("worktree");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::create_dir_all(&worktree).unwrap();
        let goal = bound_goal(
            project.to_str().unwrap(),
            Some(worktree.to_str().unwrap()),
            "in_progress",
        );

        let expected = canonical_dir(worktree.to_str().unwrap()).unwrap();
        let checkout = resolve_bound_checkout(&goal, project.to_str().unwrap())
            .unwrap()
            .expect("bound checkout");
        assert_eq!(std::path::Path::new(&checkout), expected.as_path());

        // A subdirectory of the project is also a valid base sandbox.
        let nested = project.join("src");
        std::fs::create_dir_all(&nested).unwrap();
        assert!(resolve_bound_checkout(&goal, nested.to_str().unwrap())
            .unwrap()
            .is_some());

        // So is the worktree itself.
        assert!(resolve_bound_checkout(&goal, worktree.to_str().unwrap())
            .unwrap()
            .is_some());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_bound_checkout_refuses_a_foreign_sandbox() {
        let root = temp_dir("bound-foreign");
        let project = root.join("project");
        let worktree = root.join("worktree");
        let other = root.join("other");
        for dir in [&project, &worktree, &other] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let goal = bound_goal(
            project.to_str().unwrap(),
            Some(worktree.to_str().unwrap()),
            "ready",
        );
        let err = resolve_bound_checkout(&goal, other.to_str().unwrap()).unwrap_err();
        assert!(err.contains("does not belong"), "{err}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_bound_checkout_errors_on_missing_or_misconfigured_isolation() {
        let root = temp_dir("bound-isolation");
        let project = root.join("project");
        let worktree = root.join("worktree");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::create_dir_all(&worktree).unwrap();

        // Explicit isolate=false is a valid mode: no checkout, no error.
        let mut goal = bound_goal(project.to_str().unwrap(), None, "ready");
        goal.isolation_note = Some(ISOLATION_DISABLED_NOTE.to_string());
        assert!(resolve_bound_checkout(&goal, project.to_str().unwrap())
            .unwrap()
            .is_none());

        // A failed isolation still fails closed.
        let mut goal = bound_goal(project.to_str().unwrap(), None, "ready");
        goal.isolation_note = Some("not a git repo".to_string());
        let err = resolve_bound_checkout(&goal, project.to_str().unwrap()).unwrap_err();
        assert!(err.contains("no isolated checkout"), "{err}");
        assert!(err.contains("not a git repo"), "{err}");

        let mut goal = bound_goal(
            project.to_str().unwrap(),
            Some(worktree.to_str().unwrap()),
            "ready",
        );
        goal.branch = None;
        let err = resolve_bound_checkout(&goal, project.to_str().unwrap()).unwrap_err();
        assert!(err.contains("misconfigured"), "{err}");

        // A worktree that does not exist on disk is refused, not silently used.
        let mut goal = bound_goal(
            project.to_str().unwrap(),
            Some(worktree.to_str().unwrap()),
            "ready",
        );
        goal.worktree_dir = Some(root.join("gone").to_str().unwrap().to_string());
        assert!(resolve_bound_checkout(&goal, project.to_str().unwrap()).is_err());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_terminal_goal_has_no_bound_checkout() {
        let root = temp_dir("bound-terminal");
        let project = root.join("project");
        let worktree = root.join("worktree");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::create_dir_all(&worktree).unwrap();
        for status in ["completed", "failed", "cancelled"] {
            let goal = bound_goal(
                project.to_str().unwrap(),
                Some(worktree.to_str().unwrap()),
                status,
            );
            assert!(resolve_bound_checkout(&goal, project.to_str().unwrap())
                .unwrap()
                .is_none());
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_bound_checkout_accepts_sibling_worktrees_of_the_same_repository() {
        let root = temp_dir("bound-git");
        let project = root.join("project");
        std::fs::create_dir_all(&project).unwrap();
        let git = |args: &[&str], cwd: &std::path::Path| -> bool {
            crate::proc::hidden_cmd("git")
                .args(args)
                .current_dir(cwd)
                .output()
                .map(|out| out.status.success())
                .unwrap_or(false)
        };
        if !git(&["init"], &project) {
            // No git in this environment: nothing to verify.
            let _ = std::fs::remove_dir_all(&root);
            return;
        }
        std::fs::write(project.join("a.txt"), "a").unwrap();
        git(&["add", "."], &project);
        if !git(
            &[
                "-c",
                "user.name=test",
                "-c",
                "user.email=test@example.com",
                "commit",
                "-m",
                "init",
            ],
            &project,
        ) {
            let _ = std::fs::remove_dir_all(&root);
            return;
        }
        let worktree = root.join("worktree");
        let sibling = root.join("sibling");
        if !git(
            &[
                "worktree",
                "add",
                worktree.to_str().unwrap(),
                "-b",
                "goal-branch",
            ],
            &project,
        ) || !git(
            &[
                "worktree",
                "add",
                sibling.to_str().unwrap(),
                "-b",
                "sibling-branch",
            ],
            &project,
        ) {
            let _ = std::fs::remove_dir_all(&root);
            return;
        }
        let goal = bound_goal(
            project.to_str().unwrap(),
            Some(worktree.to_str().unwrap()),
            "in_progress",
        );
        // A different checkout of the same repository is the same project.
        assert!(resolve_bound_checkout(&goal, sibling.to_str().unwrap())
            .unwrap()
            .is_some());
        let _ = std::fs::remove_dir_all(&root);
    }
}
