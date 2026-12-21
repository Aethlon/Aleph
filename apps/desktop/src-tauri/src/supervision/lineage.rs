//! Parent lineage for supervised tasks.
//!
//! The supervision board stores the parent *thread* (`parent_thread_id`) so a
//! completion can wake whichever session currently owns that conversation, and
//! the parent *run* (`parent_run_id`) that actually delegated the work so a
//! completion can prefer that exact run while it is still alive.
//!
//! Older builds wrote the delegating session id into `parent_thread_id`. A
//! harness session id is also its durable run id (`harness_runs.id`), and
//! `harness_runs.thread_id` is the conversation it belongs to. Migration reads
//! that mapping once and keeps the old value as `parent_run_id`.

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

/// Durable run row needed to resolve a session id back to its thread.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunLineage {
    pub run_id: String,
    pub thread_id: String,
    pub project_dir: Option<String>,
    pub worktree: Option<String>,
}

/// Outcome of the legacy parent-thread migration.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LegacyMigrationReport {
    /// Legacy task rows examined (non-empty parent_thread_id, no parent_run_id).
    pub scanned: usize,
    /// Rows whose parent_thread_id was a harness run id and were rewritten.
    pub migrated: usize,
    /// Rows whose old value was retained as parent_run_id (equals migrated for
    /// rows that matched `harness_runs`).
    pub retained_run_ids: usize,
}

/// True when `table` exists in this SQLite connection.
pub(crate) fn table_exists(conn: &Connection, table: &str) -> bool {
    conn.query_row(
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1",
        params![table],
        |_| Ok(()),
    )
    .optional()
    .ok()
    .flatten()
    .is_some()
}

/// Add `column` to `table` when it is missing. Returns true when added.
pub(crate) fn ensure_column(
    conn: &Connection,
    table: &str,
    column: &str,
    decl: &str,
) -> Result<bool, String> {
    let mut stmt = conn
        .prepare(&format!("PRAGMA table_info({table})"))
        .map_err(|e| e.to_string())?;
    let exists = stmt
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(|e| e.to_string())?
        .filter_map(Result::ok)
        .any(|name| name == column);
    drop(stmt);
    if exists {
        return Ok(false);
    }
    conn.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {column} {decl}"))
        .map_err(|e| e.to_string())?;
    Ok(true)
}

/// Resolve a harness session/run id through the global `harness_runs`
/// projection. Returns `None` when the table does not exist yet or the id is
/// unknown (for example a task created directly against a thread id).
pub fn run_lineage_conn(conn: &Connection, run_id: &str) -> Option<RunLineage> {
    let run_id = run_id.trim();
    if run_id.is_empty() || !table_exists(conn, "harness_runs") {
        return None;
    }
    conn.query_row(
        "SELECT thread_id, project_dir, worktree FROM harness_runs WHERE id = ?1",
        params![run_id],
        |row| {
            let thread: String = row.get(0)?;
            let thread = if thread.trim().is_empty() {
                run_id.to_string()
            } else {
                thread
            };
            Ok(RunLineage {
                run_id: run_id.to_string(),
                thread_id: thread,
                project_dir: row.get::<_, Option<String>>(1)?,
                worktree: row.get::<_, Option<String>>(2)?,
            })
        },
    )
    .optional()
    .ok()
    .flatten()
}

/// Thread key for a run/session id. Falls back to the id itself, matching the
/// harness convention that an older session with no explicit thread uses its
/// own id as the thread key.
pub fn thread_for_run_conn(conn: &Connection, run_id: &str) -> Option<String> {
    let run_id = run_id.trim();
    if run_id.is_empty() {
        return None;
    }
    Some(
        run_lineage_conn(conn, run_id)
            .map(|lineage| lineage.thread_id)
            .unwrap_or_else(|| run_id.to_string()),
    )
}

/// Migrate legacy supervision tasks whose `parent_thread_id` holds a session
/// (run) id. Idempotent: rows that already carry `parent_run_id` are skipped,
/// and rows whose value is not a known run id are left untouched.
pub fn migrate_legacy_parent_threads_conn(
    conn: &Connection,
) -> Result<LegacyMigrationReport, String> {
    // The column may be missing on databases created by older builds.
    if table_exists(conn, "supervision_tasks") {
        ensure_column(conn, "supervision_tasks", "parent_run_id", "TEXT")?;
    } else {
        return Ok(LegacyMigrationReport::default());
    }

    let rows: Vec<(String, String)> = {
        let mut stmt = conn
            .prepare(
                "SELECT id, parent_thread_id FROM supervision_tasks
                 WHERE parent_thread_id IS NOT NULL
                   AND TRIM(parent_thread_id) <> ''
                   AND parent_run_id IS NULL",
            )
            .map_err(|e| e.to_string())?;
        let mapped = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|e| e.to_string())?;
        mapped.filter_map(Result::ok).collect()
    };

    let mut report = LegacyMigrationReport {
        scanned: rows.len(),
        ..Default::default()
    };
    for (task_id, legacy_parent) in rows {
        let Some(lineage) = run_lineage_conn(conn, &legacy_parent) else {
            continue;
        };
        let changed = conn
            .execute(
                "UPDATE supervision_tasks
                 SET parent_run_id = ?2, parent_thread_id = ?3
                 WHERE id = ?1 AND parent_run_id IS NULL",
                params![task_id, legacy_parent, lineage.thread_id],
            )
            .map_err(|e| e.to_string())?;
        if changed > 0 {
            report.migrated += 1;
            report.retained_run_ids += 1;
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn legacy_conn() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE supervision_tasks (
               id TEXT PRIMARY KEY,
               project_dir TEXT NOT NULL,
               parent_thread_id TEXT,
               title TEXT NOT NULL,
               description TEXT NOT NULL,
               kind TEXT NOT NULL,
               status TEXT NOT NULL,
               worktree TEXT,
               created_at_ms INTEGER NOT NULL,
               updated_at_ms INTEGER NOT NULL
             );
             CREATE TABLE harness_runs (
               id TEXT PRIMARY KEY,
               thread_id TEXT NOT NULL,
               project_dir TEXT NOT NULL,
               worktree TEXT
             );",
        )
        .unwrap();
        conn
    }

    #[test]
    fn legacy_session_parent_is_migrated_to_thread_and_run_is_retained() {
        let conn = legacy_conn();
        conn.execute(
            "INSERT INTO harness_runs (id, thread_id, project_dir, worktree)
             VALUES ('run-1', 'thread-1', '/proj', NULL),
                    ('run-2', 'thread-1', '/proj', '/proj-wt')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO supervision_tasks
               (id, project_dir, parent_thread_id, title, description, kind, status, worktree,
                created_at_ms, updated_at_ms)
             VALUES ('task-legacy', '/proj', 'run-2', 't', 'd', 'edit', 'running', NULL, 1, 1)",
            [],
        )
        .unwrap();

        let report = migrate_legacy_parent_threads_conn(&conn).unwrap();
        assert_eq!(report.scanned, 1);
        assert_eq!(report.migrated, 1);
        assert_eq!(report.retained_run_ids, 1);

        let (thread, run): (String, Option<String>) = conn
            .query_row(
                "SELECT parent_thread_id, parent_run_id FROM supervision_tasks WHERE id = 'task-legacy'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(thread, "thread-1");
        assert_eq!(run.as_deref(), Some("run-2"));

        // Idempotent: a second pass does not rewrite the row or lose the run id.
        let second = migrate_legacy_parent_threads_conn(&conn).unwrap();
        assert_eq!(second.scanned, 0);
        assert_eq!(second.migrated, 0);
        let run_after: Option<String> = conn
            .query_row(
                "SELECT parent_run_id FROM supervision_tasks WHERE id = 'task-legacy'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(run_after.as_deref(), Some("run-2"));
    }

    #[test]
    fn plain_thread_parent_without_run_row_is_left_alone() {
        let conn = legacy_conn();
        conn.execute(
            "INSERT INTO harness_runs (id, thread_id, project_dir, worktree)
             VALUES ('run-1', 'thread-1', '/proj', NULL)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO supervision_tasks
               (id, project_dir, parent_thread_id, title, description, kind, status, worktree,
                created_at_ms, updated_at_ms)
             VALUES ('task-plain', '/proj', 'thread-1', 't', 'd', 'edit', 'running', NULL, 1, 1)",
            [],
        )
        .unwrap();
        let report = migrate_legacy_parent_threads_conn(&conn).unwrap();
        assert_eq!(report.scanned, 1);
        assert_eq!(report.migrated, 0);
        let (thread, run): (String, Option<String>) = conn
            .query_row(
                "SELECT parent_thread_id, parent_run_id FROM supervision_tasks WHERE id = 'task-plain'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(thread, "thread-1");
        assert!(run.is_none());
    }

    #[test]
    fn missing_harness_runs_table_is_tolerated() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE supervision_tasks (
               id TEXT PRIMARY KEY,
               parent_thread_id TEXT
             );",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO supervision_tasks (id, parent_thread_id) VALUES ('t1', 'run-9')",
            [],
        )
        .unwrap();
        let report = migrate_legacy_parent_threads_conn(&conn).unwrap();
        assert_eq!(report.scanned, 1);
        assert_eq!(report.migrated, 0);
        let parent: String = conn
            .query_row(
                "SELECT parent_thread_id FROM supervision_tasks WHERE id = 't1'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(parent, "run-9");
    }

    #[test]
    fn run_lineage_returns_thread_and_checkout() {
        let conn = legacy_conn();
        conn.execute(
            "INSERT INTO harness_runs (id, thread_id, project_dir, worktree)
             VALUES ('run-2', 'thread-1', '/proj', '/proj-wt')",
            [],
        )
        .unwrap();
        let lineage = run_lineage_conn(&conn, "run-2").unwrap();
        assert_eq!(lineage.thread_id, "thread-1");
        assert_eq!(lineage.project_dir.as_deref(), Some("/proj"));
        assert_eq!(lineage.worktree.as_deref(), Some("/proj-wt"));
        assert_eq!(
            thread_for_run_conn(&conn, "unknown").as_deref(),
            Some("unknown")
        );
    }
}
