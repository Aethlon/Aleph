//! Safe, idempotent deletion for one conversation thread.
//!
//! A thread is not one row: every fresh run is a separate session id, durable
//! events live in the project database, and the runs/turn projection lives in
//! the global database. Deleting only the rail row leaves the rest behind, and a
//! later backfill can put the conversation straight back. This module owns the
//! full scope and the tombstone that makes an interrupted deletion finish on the
//! next launch instead of half-resurrecting.
//!
//! Deliberately out of scope:
//! * the isolated worktree directory and its `harness_thread_worktrees` mapping
//!   are preserved (the user may still have uncommitted work there);
//! * memory, Vanta knowledge, provider credentials and project indexes;
//! * other threads that happen to share a project.
//!
//! Mailbox payload blobs (`agent_mailbox_payloads`) are shared by content hash
//! between mailboxes, not owned by one thread, so they are left for a separate
//! garbage collection instead of being deleted with a thread.
//!
//! All helpers take a plain `&Connection` so their tests run against in-memory
//! databases and never touch the user's real data.

use rusqlite::{params, params_from_iter, Connection, OptionalExtension};
use serde::Serialize;
use std::collections::{BTreeSet, HashSet};

/// Durable "this thread is being deleted" marker. It exists only while a delete
/// is in flight, or after a crash until the next launch retries it. Projection
/// and backfill paths consult it so they cannot recreate a deleted thread.
pub const TOMBSTONE_DDL: &str = "\
CREATE TABLE IF NOT EXISTS harness_deleted_threads (\n\
    thread_id     TEXT PRIMARY KEY,\n\
    project_dirs  TEXT NOT NULL DEFAULT '[]',\n\
    deleted_at_ms INTEGER NOT NULL\n\
);\n";

pub fn ensure_tombstone_table(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(TOMBSTONE_DDL)
        .map_err(|e| format!("create thread tombstones: {e}"))
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct ThreadCounts {
    pub deleted_runs: usize,
    pub deleted_turn_items: usize,
    pub deleted_events: usize,
    pub deleted_checkpoints: usize,
    /// Hibernation ownership rows removed with the thread.
    pub deleted_ownership: usize,
    /// Operation-journal rows removed with the thread.
    pub deleted_operations: usize,
    /// Durable mailbox rows removed with the thread.
    pub deleted_mailbox: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct PendingDeletion {
    pub thread_id: String,
    pub project_dirs: Vec<String>,
}

/// The on-disk shape of one table. `exists == false` is a known legacy state
/// (the table predates a feature); a table that exists but cannot be inspected
/// is an error, never silently treated as absent.
#[derive(Debug, Clone, Default)]
struct TableShape {
    exists: bool,
    columns: HashSet<String>,
}

fn table_shape(conn: &Connection, table: &str) -> Result<TableShape, String> {
    let found: Option<i64> = conn
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1",
            params![table],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| format!("inspect schema for {table}: {e}"))?;
    if found.is_none() {
        return Ok(TableShape::default());
    }
    let mut stmt = conn
        .prepare(&format!("PRAGMA table_info({table})"))
        .map_err(|e| format!("inspect columns for {table}: {e}"))?;
    let columns = stmt
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(|e| format!("read columns for {table}: {e}"))?
        .collect::<Result<HashSet<_>, _>>()
        .map_err(|e| format!("read columns for {table}: {e}"))?;
    Ok(TableShape {
        exists: true,
        columns,
    })
}

/// True only when the table and every required column exist. A missing table or
/// column is a legacy schema, not an SQL failure; a failed introspection query
/// is propagated.
fn has_columns(conn: &Connection, table: &str, required: &[&str]) -> Result<bool, String> {
    let shape = table_shape(conn, table)?;
    Ok(shape.exists
        && required
            .iter()
            .all(|column| shape.columns.contains(*column)))
}

fn require_columns(conn: &Connection, table: &str, required: &[&str]) -> Result<(), String> {
    let shape = table_shape(conn, table)?;
    if !shape.exists {
        return Err(format!("{table} is missing"));
    }
    let missing: Vec<&str> = required
        .iter()
        .copied()
        .filter(|column| !shape.columns.contains(*column))
        .collect();
    if !missing.is_empty() {
        return Err(format!(
            "{table} is missing column(s): {}",
            missing.join(", ")
        ));
    }
    Ok(())
}

fn delete_by_thread(
    conn: &Connection,
    table: &str,
    column: &str,
    thread_id: &str,
) -> Result<usize, String> {
    if !has_columns(conn, table, &[column])? {
        return Ok(0);
    }
    conn.execute(
        &format!("DELETE FROM {table} WHERE {column} = ?1"),
        params![thread_id],
    )
    .map_err(|e| format!("delete {table}.{column}: {e}"))
}

fn delete_in(
    conn: &Connection,
    table: &str,
    column: &str,
    ids: &[String],
) -> Result<usize, String> {
    if ids.is_empty() || !has_columns(conn, table, &[column])? {
        return Ok(0);
    }
    let placeholders = std::iter::repeat("?")
        .take(ids.len())
        .collect::<Vec<_>>()
        .join(",");
    conn.execute(
        &format!("DELETE FROM {table} WHERE {column} IN ({placeholders})"),
        params_from_iter(ids.iter()),
    )
    .map_err(|e| format!("delete {table}.{column}: {e}"))
}

/// Delete a thread's rows from a table that scopes them by a thread column
/// and/or a session column.
///
/// Missing tables and columns are legacy schemas and are skipped; any other
/// failure is propagated so the surrounding transaction rolls back whole.
fn delete_thread_scope(
    conn: &Connection,
    table: &str,
    thread_column: &str,
    session_column: &str,
    thread_id: &str,
    session_ids: &[String],
) -> Result<usize, String> {
    let removed = delete_by_thread(conn, table, thread_column, thread_id)?;
    Ok(removed + delete_in(conn, table, session_column, session_ids)?)
}

/// Append the first column of `sql` to `ids`, after checking that `table` and
/// every required column exist. Missing schema is legacy and skipped; query and
/// row errors are returned to the caller.
fn push_ids(
    conn: &Connection,
    table: &str,
    required: &[&str],
    sql: &str,
    thread_id: &str,
    ids: &mut BTreeSet<String>,
) -> Result<(), String> {
    if !has_columns(conn, table, required)? {
        return Ok(());
    }
    let mut stmt = conn
        .prepare(sql)
        .map_err(|e| format!("discover thread sessions in {table}: {e}"))?;
    let rows = stmt
        .query_map(params![thread_id], |row| row.get::<_, String>(0))
        .map_err(|e| format!("discover thread sessions in {table}: {e}"))?;
    for row in rows {
        let id = row.map_err(|e| format!("read thread session from {table}: {e}"))?;
        if !id.trim().is_empty() {
            ids.insert(id);
        }
    }
    Ok(())
}

/// All session ids that belong to `thread_id`, across both databases.
///
/// The project's `session.meta` payload is the authority for legacy rows whose
/// `thread_id` column did not exist; `harness_turn_claims`, hibernation
/// ownership and the global run projection cover interrupted runs and rows
/// that predate the meta event.
pub fn gather_session_ids(
    project: &Connection,
    global: &Connection,
    thread_id: &str,
) -> Result<Vec<String>, String> {
    let mut ids = BTreeSet::new();
    ids.insert(thread_id.to_string());

    // Global projection. A missing table/column is a known legacy shape and is
    // skipped; a prepare/query/row failure is propagated so the caller keeps the
    // tombstone and can retry instead of performing a partial delete.
    push_ids(
        global,
        "harness_runs",
        &["id", "thread_id"],
        "SELECT id FROM harness_runs WHERE thread_id = ?1",
        thread_id,
        &mut ids,
    )?;
    push_ids(
        global,
        "harness_turn_items",
        &["run_id", "thread_id"],
        "SELECT DISTINCT run_id FROM harness_turn_items WHERE thread_id = ?1",
        thread_id,
        &mut ids,
    )?;
    push_ids(
        global,
        "harness_thread_checkpoints",
        &["session_id", "thread_id"],
        "SELECT session_id FROM harness_thread_checkpoints
         WHERE thread_id = ?1 AND session_id IS NOT NULL AND session_id <> ''",
        thread_id,
        &mut ids,
    )?;

    // Project rows: direct id match plus the `session.meta` thread key.
    push_ids(
        project,
        "agent_events",
        &["session_id", "kind", "payload"],
        "SELECT DISTINCT session_id FROM agent_events WHERE session_id = ?1
         UNION
         SELECT session_id FROM agent_events
         WHERE kind = 'session.meta' AND json_valid(payload)
           AND COALESCE(NULLIF(json_extract(payload, '$.thread_id'), ''), session_id) = ?1",
        thread_id,
        &mut ids,
    )?;
    push_ids(
        project,
        "harness_turn_claims",
        &["session_id", "thread_id"],
        "SELECT session_id FROM harness_turn_claims
         WHERE thread_id = ?1 OR session_id = ?1",
        thread_id,
        &mut ids,
    )?;
    // A hibernated continuation owns its session even after the turn claim is
    // gone; its events must still be deleted with the thread.
    push_ids(
        project,
        "harness_thread_ownership",
        &["thread_id", "session_id"],
        "SELECT session_id FROM harness_thread_ownership
         WHERE thread_id = ?1 AND session_id IS NOT NULL AND session_id <> ''",
        thread_id,
        &mut ids,
    )?;

    // Workers spawned from the thread's sessions persist their own chat
    // transcripts (`chat.turn` keyed by `sub_agent_id`) and run projection
    // rows. Walk parent -> child so nested delegates are deleted with the
    // thread instead of being left orphaned.
    if has_columns(
        project,
        "sub_agent_tasks",
        &["sub_agent_id", "parent_session_id"],
    )? {
        let mut frontier: Vec<String> = ids.iter().cloned().collect();
        while !frontier.is_empty() {
            let placeholders = std::iter::repeat("?")
                .take(frontier.len())
                .collect::<Vec<_>>()
                .join(",");
            let sql = format!(
                "SELECT sub_agent_id FROM sub_agent_tasks
                 WHERE parent_session_id IN ({placeholders})"
            );
            let mut stmt = project
                .prepare(&sql)
                .map_err(|e| format!("discover thread sub-agents: {e}"))?;
            let rows = stmt
                .query_map(params_from_iter(frontier.iter()), |row| {
                    row.get::<_, String>(0)
                })
                .map_err(|e| format!("discover thread sub-agents: {e}"))?;
            let mut next = Vec::new();
            for row in rows {
                let child = row.map_err(|e| format!("read thread sub-agent: {e}"))?;
                if !child.trim().is_empty() && ids.insert(child.clone()) {
                    next.push(child);
                }
            }
            drop(stmt);
            frontier = next;
        }
    }

    Ok(ids.into_iter().collect())
}

/// Project directories that may hold rows for this thread, from both the run
/// projection and checkpoint history. The caller supplies the active project
/// dir from the UI so a thread whose projection is gone can still be deleted.
pub fn gather_project_dirs(global: &Connection, thread_id: &str) -> Result<Vec<String>, String> {
    let mut dirs = BTreeSet::new();
    for table in [
        "harness_runs",
        "harness_turn_items",
        "harness_thread_checkpoints",
    ] {
        if !has_columns(global, table, &["thread_id", "project_dir"])? {
            continue;
        }
        let mut stmt = global
            .prepare(&format!(
                "SELECT DISTINCT project_dir FROM {table} WHERE thread_id = ?1"
            ))
            .map_err(|e| format!("discover project dirs in {table}: {e}"))?;
        let rows = stmt
            .query_map(params![thread_id], |row| row.get::<_, String>(0))
            .map_err(|e| format!("discover project dirs in {table}: {e}"))?;
        for row in rows {
            let dir = row.map_err(|e| format!("read project dir from {table}: {e}"))?;
            if !dir.trim().is_empty() {
                dirs.insert(dir);
            }
        }
    }
    Ok(dirs.into_iter().collect())
}

/// Delete every project-scoped row for the thread in one transaction.
pub fn delete_project_thread(
    conn: &mut Connection,
    thread_id: &str,
    session_ids: &[String],
) -> Result<ThreadCounts, String> {
    let tx = conn
        .transaction()
        .map_err(|e| format!("begin project thread delete: {e}"))?;
    let mut counts = ThreadCounts::default();

    // Events first: the rail list and backfill both read `session.meta`, and a
    // half-finished delete must not leave that row behind.
    for (table, column) in [
        ("agent_events", "session_id"),
        ("durable_session_events", "session_id"),
        ("chat_history", "session_id"),
        ("execution_records", "session_id"),
        ("context_usage_log", "session_id"),
        ("conversation_summaries", "session_id"),
        ("sub_agent_tasks", "parent_session_id"),
        ("harness_turn_claims", "session_id"),
    ] {
        let removed = delete_in(&tx, table, column, session_ids)?;
        if table == "agent_events" {
            counts.deleted_events += removed;
        }
    }
    // A turn claim written after the last meta row can carry the thread key but
    // a session id that was not in the meta projection yet.
    if has_columns(&tx, "harness_turn_claims", &["thread_id"])? {
        counts.deleted_events += tx
            .execute(
                "DELETE FROM harness_turn_claims WHERE thread_id = ?1",
                params![thread_id],
            )
            .map_err(|e| format!("delete thread claims: {e}"))?;
    }
    // Covers a legacy DB where the meta payload is the only thread key.
    if has_columns(&tx, "agent_events", &["kind", "payload", "session_id"])? {
        counts.deleted_events += tx
            .execute(
                "DELETE FROM agent_events
                 WHERE kind = 'session.meta' AND json_valid(payload)
                   AND COALESCE(NULLIF(json_extract(payload, '$.thread_id'), ''), session_id) = ?1",
                params![thread_id],
            )
            .map_err(|e| format!("delete thread meta events: {e}"))?;
    }
    // Older builds/experiments wrote the run projection into the project DB.
    // Clean it up when present so a mixed-file install does not keep a ghost.
    counts.deleted_runs += delete_by_thread(&tx, "harness_runs", "thread_id", thread_id)?;
    counts.deleted_turn_items +=
        delete_by_thread(&tx, "harness_turn_items", "thread_id", thread_id)?;

    // Durable execution metadata for this thread. A leftover ownership row
    // keeps the thread "hibernated" (holding start/queue promotion), and with
    // an unsettled operation it makes the thread's checkpoints permanently
    // undeletable. Every delete is scoped to this thread or its sessions.
    counts.deleted_ownership += delete_thread_scope(
        &tx,
        "harness_thread_ownership",
        "thread_id",
        "session_id",
        thread_id,
        session_ids,
    )?;
    counts.deleted_operations += delete_thread_scope(
        &tx,
        "harness_operations",
        "thread_id",
        "session_id",
        thread_id,
        session_ids,
    )?;
    // Mailbox rows carry an admitted follow-up; a stale one could be claimed
    // after the thread is gone. Shared payload blobs are left for GC.
    counts.deleted_mailbox += delete_thread_scope(
        &tx,
        "agent_mailboxes",
        "thread_id",
        "run_id",
        thread_id,
        session_ids,
    )?;

    tx.commit()
        .map_err(|e| format!("commit project thread delete: {e}"))?;
    Ok(counts)
}

/// Delete the global projection rows for the thread in one transaction.
/// `harness_thread_worktrees` is intentionally not touched.
pub fn delete_global_thread(
    conn: &mut Connection,
    thread_id: &str,
    session_ids: &[String],
) -> Result<ThreadCounts, String> {
    let tx = conn
        .transaction()
        .map_err(|e| format!("begin global thread delete: {e}"))?;
    let mut counts = ThreadCounts::default();

    if has_columns(&tx, "harness_thread_checkpoints", &["thread_id"])? {
        counts.deleted_checkpoints += tx
            .execute(
                "DELETE FROM harness_thread_checkpoints WHERE thread_id = ?1",
                params![thread_id],
            )
            .map_err(|e| format!("delete thread checkpoints: {e}"))?;
    }
    // A checkpoint written before the thread key existed is reachable only
    // through its session; gather_session_ids collects those ids.
    counts.deleted_checkpoints +=
        delete_in(&tx, "harness_thread_checkpoints", "session_id", session_ids)?;
    for table in [
        "harness_thread_markers",
        "harness_thread_goals",
        "harness_thread_instruction_state",
    ] {
        if has_columns(&tx, table, &["thread_id"])? {
            tx.execute(
                &format!("DELETE FROM {table} WHERE thread_id = ?1"),
                params![thread_id],
            )
            .map_err(|e| format!("delete {table}: {e}"))?;
        }
    }

    counts.deleted_turn_items += delete_in(
        &tx,
        "harness_turn_items",
        "thread_id",
        &[thread_id.to_string()],
    )?;
    counts.deleted_turn_items += delete_in(&tx, "harness_turn_items", "run_id", session_ids)?;
    if has_columns(&tx, "harness_runs", &["thread_id"])? {
        counts.deleted_runs += tx
            .execute(
                "DELETE FROM harness_runs WHERE thread_id = ?1",
                params![thread_id],
            )
            .map_err(|e| format!("delete thread runs: {e}"))?;
        // A run row projected before the thread key existed is keyed by session
        // id; remove it too so the Runs tab cannot show a ghost run.
        counts.deleted_runs += delete_in(&tx, "harness_runs", "id", session_ids)?;
    }

    // Queued follow-ups: the command refuses a live queue, but a stale row from
    // an earlier process must still be removed.
    if has_columns(&tx, "harness_pending_tasks", &["thread_id", "payload"])? {
        tx.execute(
            "DELETE FROM harness_pending_tasks
             WHERE thread_id = ?1
                OR (json_valid(payload) AND json_extract(payload, '$.thread_id') = ?1)",
            params![thread_id],
        )
        .map_err(|e| format!("delete pending tasks: {e}"))?;
    }

    // Supervision maps Task → Dispatch → Message/Gate onto the thread. Remove
    // the whole graph, never just the parent task.
    if has_columns(&tx, "supervision_tasks", &["id", "parent_thread_id"])? {
        let mut stmt = tx
            .prepare("SELECT id FROM supervision_tasks WHERE parent_thread_id = ?1")
            .map_err(|e| format!("discover supervision tasks: {e}"))?;
        let rows = stmt
            .query_map(params![thread_id], |row| row.get::<_, String>(0))
            .map_err(|e| format!("discover supervision tasks: {e}"))?;
        let mut task_ids = Vec::new();
        for row in rows {
            task_ids.push(row.map_err(|e| format!("read supervision task: {e}"))?);
        }
        if !task_ids.is_empty() {
            delete_in(&tx, "supervision_dispatches", "task_id", &task_ids)?;
            delete_in(&tx, "supervision_messages", "task_id", &task_ids)?;
            delete_in(&tx, "supervision_gates", "task_id", &task_ids)?;
            delete_in(&tx, "supervision_tasks", "id", &task_ids)?;
        }
    }

    tx.commit()
        .map_err(|e| format!("commit global thread delete: {e}"))?;
    Ok(counts)
}

/// Does `thread_id` have a live or queued row anywhere? Used by the command
/// before it moves a thread into the tombstone state.
pub fn thread_has_pending_work(global: &Connection, thread_id: &str) -> Result<bool, String> {
    if has_columns(global, "harness_pending_tasks", &["thread_id", "payload"])? {
        let pending: Option<i64> = global
            .query_row(
                "SELECT 1 FROM harness_pending_tasks
                 WHERE thread_id = ?1
                    OR (json_valid(payload) AND json_extract(payload, '$.thread_id') = ?1)
                 LIMIT 1",
                params![thread_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| format!("check pending thread work: {e}"))?;
        if pending.is_some() {
            return Ok(true);
        }
    }
    // A persisted run row can stay "running" after the process that owned it
    // died; that is a stale projection, not active work. Live work is checked
    // against the in-memory registry by the command, so the disk guard only
    // covers a queue that survived a restart.
    Ok(false)
}

pub fn tombstone_thread(
    conn: &Connection,
    thread_id: &str,
    project_dirs: &[String],
) -> Result<(), String> {
    ensure_tombstone_table(conn)?;
    let dirs = serde_json::to_string(project_dirs)
        .map_err(|e| format!("encode tombstone project dirs: {e}"))?;
    conn.execute(
        "INSERT INTO harness_deleted_threads (thread_id, project_dirs, deleted_at_ms)
         VALUES (?1, ?2, ?3)
         ON CONFLICT(thread_id) DO UPDATE SET
           project_dirs = excluded.project_dirs,
           deleted_at_ms = excluded.deleted_at_ms",
        params![thread_id, dirs, chrono::Utc::now().timestamp_millis()],
    )
    .map(|_| ())
    .map_err(|e| format!("record thread tombstone: {e}"))
}

pub fn clear_tombstone(conn: &Connection, thread_id: &str) -> Result<(), String> {
    // Before the first deletion the marker table does not exist yet; that is a
    // known legacy state, not an error. If it exists, it must have its columns.
    if !table_shape(conn, "harness_deleted_threads")?.exists {
        return Ok(());
    }
    require_columns(
        conn,
        "harness_deleted_threads",
        &["thread_id", "project_dirs"],
    )?;
    conn.execute(
        "DELETE FROM harness_deleted_threads WHERE thread_id = ?1",
        params![thread_id],
    )
    .map(|_| ())
    .map_err(|e| format!("clear thread tombstone: {e}"))
}

/// All thread ids currently marked deleted. Backfill loads this once rather
/// than issuing one query per projected session.
pub fn tombstoned_set(conn: &Connection) -> Result<HashSet<String>, String> {
    if !table_shape(conn, "harness_deleted_threads")?.exists {
        return Ok(HashSet::new());
    }
    require_columns(conn, "harness_deleted_threads", &["thread_id"])?;
    let mut stmt = conn
        .prepare("SELECT thread_id FROM harness_deleted_threads")
        .map_err(|e| format!("read thread tombstones: {e}"))?;
    let rows = stmt
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(|e| format!("read thread tombstones: {e}"))?;
    let mut out = HashSet::new();
    for row in rows {
        out.insert(row.map_err(|e| format!("read thread tombstone: {e}"))?);
    }
    Ok(out)
}

pub fn is_tombstoned(conn: &Connection, thread_id: &str) -> Result<bool, String> {
    if thread_id.trim().is_empty() {
        return Ok(false);
    }
    if !table_shape(conn, "harness_deleted_threads")?.exists {
        return Ok(false);
    }
    require_columns(conn, "harness_deleted_threads", &["thread_id"])?;
    let found: Option<i64> = conn
        .query_row(
            "SELECT 1 FROM harness_deleted_threads WHERE thread_id = ?1",
            params![thread_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| format!("read thread tombstone: {e}"))?;
    Ok(found.is_some())
}

pub fn pending_deletions(conn: &Connection) -> Result<Vec<PendingDeletion>, String> {
    if !table_shape(conn, "harness_deleted_threads")?.exists {
        return Ok(Vec::new());
    }
    require_columns(
        conn,
        "harness_deleted_threads",
        &["thread_id", "project_dirs"],
    )?;
    let mut stmt = conn
        .prepare(
            "SELECT thread_id, project_dirs FROM harness_deleted_threads ORDER BY deleted_at_ms ASC",
        )
        .map_err(|e| format!("read pending thread deletions: {e}"))?;
    let rows = stmt
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(|e| format!("read pending thread deletions: {e}"))?;
    let mut out = Vec::new();
    for row in rows {
        let (thread_id, dirs) = row.map_err(|e| format!("read pending thread deletion: {e}"))?;
        let project_dirs = serde_json::from_str::<Vec<String>>(&dirs)
            .map_err(|e| format!("parse project dirs for {thread_id}: {e}"))?;
        out.push(PendingDeletion {
            thread_id,
            project_dirs,
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project_db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE agent_events (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                session_id TEXT NOT NULL,
                seq INTEGER NOT NULL,
                kind TEXT NOT NULL,
                payload TEXT NOT NULL,
                created_at TEXT NOT NULL
            );
            CREATE TABLE durable_session_events (
                seq_id INTEGER PRIMARY KEY AUTOINCREMENT,
                session_id TEXT NOT NULL,
                event_type TEXT NOT NULL,
                payload_json TEXT NOT NULL,
                timestamp_ms INTEGER NOT NULL
            );
            CREATE TABLE chat_history (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                session_id TEXT,
                content TEXT
            );
            CREATE TABLE execution_records (
                id TEXT PRIMARY KEY,
                session_id TEXT NOT NULL
            );
            CREATE TABLE context_usage_log (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                session_id TEXT
            );
            CREATE TABLE conversation_summaries (
                id TEXT PRIMARY KEY,
                session_id TEXT NOT NULL UNIQUE
            );
            CREATE TABLE sub_agent_tasks (
                sub_agent_id TEXT PRIMARY KEY,
                parent_session_id TEXT NOT NULL
            );
            CREATE TABLE harness_turn_claims (
                session_id TEXT PRIMARY KEY,
                thread_id TEXT
            );
            CREATE TABLE harness_thread_ownership (
                project_dir TEXT NOT NULL,
                thread_id TEXT NOT NULL,
                session_id TEXT NOT NULL,
                state TEXT NOT NULL,
                checkpoint_id TEXT,
                PRIMARY KEY (project_dir, thread_id)
            );
            CREATE TABLE harness_operations (
                operation_id TEXT PRIMARY KEY,
                project_dir TEXT NOT NULL,
                session_id TEXT NOT NULL,
                thread_id TEXT,
                status TEXT NOT NULL,
                checkpoint_id TEXT
            );
            CREATE TABLE agent_mailboxes (
                mailbox_id TEXT PRIMARY KEY,
                project_dir TEXT NOT NULL,
                thread_id TEXT,
                run_id TEXT,
                state TEXT NOT NULL,
                lease_owner TEXT,
                payload_blob_hash TEXT
            );
            CREATE TABLE agent_mailbox_payloads (
                hash TEXT PRIMARY KEY,
                payload TEXT NOT NULL
            );",
        )
        .unwrap();
        conn
    }

    fn global_db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE harness_runs (
                id TEXT PRIMARY KEY,
                thread_id TEXT NOT NULL,
                project_dir TEXT NOT NULL,
                status TEXT NOT NULL
            );
            CREATE TABLE harness_turn_items (
                id TEXT PRIMARY KEY,
                run_id TEXT NOT NULL,
                thread_id TEXT NOT NULL,
                project_dir TEXT NOT NULL
            );
            CREATE TABLE harness_thread_checkpoints (
                id TEXT PRIMARY KEY,
                thread_id TEXT NOT NULL,
                project_dir TEXT NOT NULL,
                session_id TEXT
            );
            CREATE TABLE harness_thread_markers (
                id TEXT PRIMARY KEY,
                thread_id TEXT NOT NULL
            );
            CREATE TABLE harness_thread_goals (
                thread_id TEXT PRIMARY KEY
            );
            CREATE TABLE harness_thread_instruction_state (
                thread_id TEXT PRIMARY KEY
            );
            CREATE TABLE harness_pending_tasks (
                id TEXT PRIMARY KEY,
                dir TEXT NOT NULL,
                thread_id TEXT,
                prompt TEXT NOT NULL,
                payload TEXT NOT NULL,
                queued_at_ms INTEGER NOT NULL
            );
            CREATE TABLE harness_thread_worktrees (
                thread_id TEXT PRIMARY KEY,
                project_dir TEXT NOT NULL,
                worktree_dir TEXT NOT NULL
            );
            CREATE TABLE harness_project_leases (
                dir TEXT PRIMARY KEY,
                lease_id TEXT NOT NULL,
                owner_pid INTEGER NOT NULL,
                owner_started_s INTEGER NOT NULL,
                acquired_at_ms INTEGER NOT NULL,
                expires_at_ms INTEGER NOT NULL
            );
            CREATE TABLE supervision_tasks (
                id TEXT PRIMARY KEY,
                parent_thread_id TEXT,
                project_dir TEXT NOT NULL,
                title TEXT NOT NULL,
                description TEXT NOT NULL,
                kind TEXT NOT NULL,
                status TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL
            );
            CREATE TABLE supervision_dispatches (
                id TEXT PRIMARY KEY,
                task_id TEXT NOT NULL
            );
            CREATE TABLE supervision_messages (
                id TEXT PRIMARY KEY,
                task_id TEXT NOT NULL
            );
            CREATE TABLE supervision_gates (
                id TEXT PRIMARY KEY,
                task_id TEXT NOT NULL
            );",
        )
        .unwrap();
        conn
    }

    fn seed_thread(project: &Connection, global: &Connection, thread: &str, follow_up: &str) {
        project
            .execute(
                "INSERT INTO agent_events (session_id, seq, kind, payload, created_at)
                 VALUES (?1, 0, 'session.meta', json_object('thread_id', ?1), 'now'),
                        (?2, 0, 'session.meta', json_object('thread_id', ?1), 'now'),
                        (?2, 1, 'chat.turn', json_object('content', 'hi'), 'now')",
                params![thread, follow_up],
            )
            .unwrap();
        project
            .execute(
                "INSERT INTO chat_history (session_id, content) VALUES (?1, 'hi'), (?2, 'ho')",
                params![thread, follow_up],
            )
            .unwrap();
        project
            .execute(
                "INSERT INTO durable_session_events (session_id, event_type, payload_json, timestamp_ms)
                 VALUES (?1, 'x', '{}', 1), (?2, 'x', '{}', 1)",
                params![thread, follow_up],
            )
            .unwrap();
        project
            .execute(
                "INSERT INTO execution_records (id, session_id) VALUES (?1, ?2), (?3, ?4)",
                params![
                    format!("e1-{thread}"),
                    thread,
                    format!("e2-{follow_up}"),
                    follow_up
                ],
            )
            .unwrap();
        project
            .execute(
                "INSERT INTO context_usage_log (session_id) VALUES (?1), (?2)",
                params![thread, follow_up],
            )
            .unwrap();
        project
            .execute(
                "INSERT INTO conversation_summaries (id, session_id) VALUES (?1, ?2), (?3, ?4)",
                params![
                    format!("c1-{thread}"),
                    thread,
                    format!("c2-{follow_up}"),
                    follow_up
                ],
            )
            .unwrap();
        project
            .execute(
                "INSERT INTO sub_agent_tasks (sub_agent_id, parent_session_id)
                 VALUES (?1, ?2), (?3, ?4)",
                params![
                    format!("s1-{thread}"),
                    thread,
                    format!("s2-{follow_up}"),
                    follow_up
                ],
            )
            .unwrap();
        project
            .execute(
                "INSERT INTO harness_turn_claims (session_id, thread_id) VALUES (?1, ?2)",
                params![format!("claim-{thread}"), thread],
            )
            .unwrap();
        // Hibernation ownership, an operation journal row keyed only by
        // session, mailbox rows and a content-addressed payload shared by both
        // threads. `other-<thread>` stands for a thread that must survive.
        project
            .execute(
                "INSERT INTO harness_thread_ownership
                   (project_dir, thread_id, session_id, state, checkpoint_id)
                 VALUES ('/p', ?1, ?2, 'suspended', ?3),
                        ('/p', ?4, ?4, 'suspended', ?5)",
                params![
                    thread,
                    format!("hibernated-{thread}"),
                    format!("cp1-{thread}"),
                    format!("other-{thread}"),
                    format!("cp-other-{thread}")
                ],
            )
            .unwrap();
        project
            .execute(
                "INSERT INTO harness_operations
                   (operation_id, project_dir, session_id, thread_id, status, checkpoint_id)
                 VALUES (?1, '/p', ?2, ?3, 'uncertain', ?4),
                        (?5, '/p', ?6, NULL, 'in_flight', NULL),
                        (?7, '/p', ?8, ?9, 'in_flight', NULL)",
                params![
                    format!("op1-{thread}"),
                    thread,
                    thread,
                    format!("cp1-{thread}"),
                    format!("op2-{thread}"),
                    follow_up,
                    format!("op3-{thread}"),
                    format!("other-{thread}"),
                    format!("other-{thread}")
                ],
            )
            .unwrap();
        project
            .execute(
                "INSERT OR IGNORE INTO agent_mailbox_payloads (hash, payload)
                 VALUES ('shared-hash', '{}')",
                [],
            )
            .unwrap();
        project
            .execute(
                "INSERT INTO agent_mailboxes
                   (mailbox_id, project_dir, thread_id, run_id, state, lease_owner,
                    payload_blob_hash)
                 VALUES (?1, '/p', ?2, ?3, 'pending', 'worker-a', 'shared-hash'),
                        (?4, '/p', ?5, ?5, 'pending', NULL, 'shared-hash')",
                params![
                    format!("mbox1-{thread}"),
                    thread,
                    follow_up,
                    format!("mbox2-{thread}"),
                    format!("other-{thread}")
                ],
            )
            .unwrap();

        global
            .execute(
                "INSERT INTO harness_runs (id, thread_id, project_dir, status)
                 VALUES (?1, ?1, '/p', 'completed'), (?2, ?1, '/p', 'completed'),
                        (?3, 'other-thread', '/p', 'completed')",
                params![thread, follow_up, format!("other-run-{thread}")],
            )
            .unwrap();
        global
            .execute(
                "INSERT INTO harness_turn_items (id, run_id, thread_id, project_dir)
                 VALUES (?1, ?2, ?2, '/p'), (?3, ?4, ?2, '/p'),
                        (?5, ?6, 'other-thread', '/p')",
                params![
                    format!("i1-{thread}"),
                    thread,
                    format!("i2-{follow_up}"),
                    follow_up,
                    format!("i3-{thread}"),
                    format!("other-run-{thread}")
                ],
            )
            .unwrap();
        global
            .execute(
                "INSERT INTO harness_thread_checkpoints (id, thread_id, project_dir, session_id)
                 VALUES (?1, ?2, '/p', ?2), (?3, ?2, '/p', ?4)",
                params![
                    format!("cp1-{thread}"),
                    thread,
                    format!("cp2-{follow_up}"),
                    follow_up
                ],
            )
            .unwrap();
        global
            .execute(
                "INSERT INTO harness_thread_markers (id, thread_id) VALUES (?1, ?2)",
                params![format!("m1-{thread}"), thread],
            )
            .unwrap();
        global
            .execute(
                "INSERT INTO harness_thread_goals (thread_id) VALUES (?1)",
                params![thread],
            )
            .unwrap();
        global
            .execute(
                "INSERT INTO harness_thread_instruction_state (thread_id) VALUES (?1)",
                params![thread],
            )
            .unwrap();
        global
            .execute(
                "INSERT INTO harness_thread_worktrees (thread_id, project_dir, worktree_dir)
                 VALUES (?1, '/p', '/wt')",
                params![thread],
            )
            .unwrap();
        global
            .execute(
                "INSERT INTO supervision_tasks
                 (id, parent_thread_id, project_dir, title, description, kind, status,
                  created_at_ms, updated_at_ms)
                 VALUES (?1, ?2, '/p', 't', 'd', 'k', 'running', 1, 1),
                        (?3, 'other-thread', '/p', 't', 'd', 'k', 'running', 1, 1)",
                params![format!("task1-{thread}"), thread, format!("task2-{thread}")],
            )
            .unwrap();
        global
            .execute(
                "INSERT INTO supervision_dispatches (id, task_id) VALUES (?1, ?2), (?3, ?4)",
                params![
                    format!("d1-{thread}"),
                    format!("task1-{thread}"),
                    format!("d2-{thread}"),
                    format!("task2-{thread}")
                ],
            )
            .unwrap();
    }

    #[test]
    fn deletes_every_run_and_event_but_preserves_worktrees_and_other_threads() {
        let mut project = project_db();
        let mut global = global_db();
        seed_thread(&project, &global, "thread-a", "follow-up-a");
        seed_thread(&project, &global, "thread-b", "follow-up-b");
        global
            .execute(
                "INSERT INTO harness_project_leases
                   (dir, lease_id, owner_pid, owner_started_s, acquired_at_ms, expires_at_ms)
                 VALUES ('/p', 'lease-1', 1, 1, 1, 9999999999999)",
                [],
            )
            .unwrap();

        let ids = gather_session_ids(&project, &global, "thread-a").unwrap();
        assert!(ids.contains(&"thread-a".to_string()));
        assert!(ids.contains(&"follow-up-a".to_string()));
        // A hibernated continuation owns its session even without a claim.
        assert!(ids.contains(&"hibernated-thread-a".to_string()));

        let project_counts = delete_project_thread(&mut project, "thread-a", &ids).unwrap();
        let global_counts = delete_global_thread(&mut global, "thread-a", &ids).unwrap();
        assert!(project_counts.deleted_events >= 3);
        assert_eq!(project_counts.deleted_ownership, 1);
        assert_eq!(project_counts.deleted_operations, 2);
        assert_eq!(project_counts.deleted_mailbox, 1);
        assert_eq!(global_counts.deleted_runs, 2);
        assert_eq!(global_counts.deleted_turn_items, 2);
        assert_eq!(global_counts.deleted_checkpoints, 2);

        let left_events: i64 = project
            .query_row(
                "SELECT COUNT(*) FROM agent_events WHERE session_id IN ('thread-a', 'follow-up-a')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(left_events, 0);
        let other_thread: i64 = global
            .query_row(
                "SELECT COUNT(*) FROM harness_runs WHERE thread_id = 'thread-b'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(other_thread, 2);
        let worktree: i64 = global
            .query_row(
                "SELECT COUNT(*) FROM harness_thread_worktrees WHERE thread_id = 'thread-a'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(worktree, 1, "the isolated checkout mapping must survive");
        let other_supervision: i64 = global
            .query_row(
                "SELECT COUNT(*) FROM supervision_tasks WHERE id = ?1",
                params!["task2-thread-a"],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(other_supervision, 1);
        // The start lease is shared by the whole project, not owned by a thread.
        let lease: i64 = global
            .query_row(
                "SELECT COUNT(*) FROM harness_project_leases WHERE dir = '/p'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(lease, 1, "a shared project lease must survive");
        // Another thread's durable metadata and the shared payload stay.
        let other_metadata: i64 = project
            .query_row(
                "SELECT (SELECT COUNT(*) FROM harness_thread_ownership
                          WHERE thread_id = 'other-thread-a')
                      + (SELECT COUNT(*) FROM harness_operations
                          WHERE thread_id = 'other-thread-a')
                      + (SELECT COUNT(*) FROM agent_mailboxes
                          WHERE thread_id = 'other-thread-a')
                      + (SELECT COUNT(*) FROM agent_mailbox_payloads
                          WHERE hash = 'shared-hash')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(other_metadata, 4);
    }

    /// Worker chat transcripts and run projection rows are keyed by the
    /// sub-agent id, not the parent session. They must be discovered (through
    /// nested delegates too) and removed with the thread.
    #[test]
    fn deleting_a_thread_removes_worker_transcripts_and_runs() {
        let mut project = project_db();
        let mut global = global_db();
        seed_thread(&project, &global, "thread-a", "follow-up-a");
        project
            .execute(
                "INSERT INTO sub_agent_tasks (sub_agent_id, parent_session_id)
                 VALUES ('child-worker', 's1-thread-a')",
                [],
            )
            .unwrap();
        for worker in ["s1-thread-a", "s2-follow-up-a", "child-worker"] {
            project
                .execute(
                    "INSERT INTO agent_events (session_id, seq, kind, payload, created_at)
                     VALUES (?1, 1, 'chat.turn', '{\"role\":\"user\",\"content\":\"do it\"}', 'now')",
                    params![worker],
                )
                .unwrap();
            global
                .execute(
                    "INSERT INTO harness_runs (id, thread_id, project_dir, status)
                     VALUES (?1, ?1, '/p', 'unknown')",
                    params![worker],
                )
                .unwrap();
            global
                .execute(
                    "INSERT INTO harness_turn_items (id, run_id, thread_id, project_dir)
                     VALUES (?1, ?2, ?2, '/p')",
                    params![format!("item-{worker}"), worker],
                )
                .unwrap();
        }

        let ids = gather_session_ids(&project, &global, "thread-a").unwrap();
        assert!(ids.contains(&"child-worker".to_string()));
        delete_project_thread(&mut project, "thread-a", &ids).unwrap();
        delete_global_thread(&mut global, "thread-a", &ids).unwrap();

        let events: i64 = project
            .query_row(
                "SELECT COUNT(*) FROM agent_events
                 WHERE session_id IN ('s1-thread-a', 's2-follow-up-a', 'child-worker')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(events, 0);
        let runs: i64 = global
            .query_row(
                "SELECT COUNT(*) FROM harness_runs
                 WHERE id IN ('s1-thread-a', 's2-follow-up-a', 'child-worker')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(runs, 0);
        let items: i64 = global
            .query_row(
                "SELECT COUNT(*) FROM harness_turn_items
                 WHERE run_id IN ('s1-thread-a', 's2-follow-up-a', 'child-worker')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(items, 0);
    }

    #[test]
    fn deletion_is_idempotent() {
        let mut project = project_db();
        let mut global = global_db();
        seed_thread(&project, &global, "thread-a", "follow-up-a");
        let ids = gather_session_ids(&project, &global, "thread-a").unwrap();
        delete_project_thread(&mut project, "thread-a", &ids).unwrap();
        delete_global_thread(&mut global, "thread-a", &ids).unwrap();

        // A retry after a crash (or a double click) must be a no-op, not an
        // error and not a second delete of unrelated rows.
        let ids = gather_session_ids(&project, &global, "thread-a").unwrap();
        let project_counts = delete_project_thread(&mut project, "thread-a", &ids).unwrap();
        let global_counts = delete_global_thread(&mut global, "thread-a", &ids).unwrap();
        assert_eq!(project_counts.deleted_events, 0);
        assert_eq!(global_counts.deleted_runs, 0);
        assert_eq!(global_counts.deleted_turn_items, 0);
    }

    #[test]
    fn tombstone_is_durable_and_carries_project_dirs() {
        let global = global_db();
        assert!(!is_tombstoned(&global, "thread-a").unwrap());
        tombstone_thread(&global, "thread-a", &["/p".to_string()]).unwrap();
        assert!(is_tombstoned(&global, "thread-a").unwrap());
        assert!(tombstoned_set(&global).unwrap().contains("thread-a"));
        let pending = pending_deletions(&global).unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].thread_id, "thread-a");
        assert_eq!(pending[0].project_dirs, vec!["/p".to_string()]);
        clear_tombstone(&global, "thread-a").unwrap();
        assert!(!is_tombstoned(&global, "thread-a").unwrap());
        assert!(tombstoned_set(&global).unwrap().is_empty());
    }

    #[test]
    fn older_schemas_are_cleaned_by_the_columns_they_have() {
        let mut project = Connection::open_in_memory().unwrap();
        project
            .execute_batch(
                "CREATE TABLE harness_thread_ownership (thread_id TEXT, session_id TEXT);
                 CREATE TABLE harness_operations (session_id TEXT);
                 CREATE TABLE agent_mailboxes (run_id TEXT);",
            )
            .unwrap();
        project
            .execute(
                "INSERT INTO harness_thread_ownership (thread_id, session_id)
                 VALUES ('thread-a', 's1'), ('thread-b', 's2'), (NULL, 's1')",
                [],
            )
            .unwrap();
        project
            .execute(
                "INSERT INTO harness_operations (session_id) VALUES ('s1'), ('s2')",
                [],
            )
            .unwrap();
        project
            .execute(
                "INSERT INTO agent_mailboxes (run_id) VALUES ('s1'), ('s2')",
                [],
            )
            .unwrap();

        let ids = vec!["thread-a".to_string(), "s1".to_string()];
        let counts = delete_project_thread(&mut project, "thread-a", &ids).unwrap();
        // The thread row and the threadless row of the same session go; the
        // other thread keeps its row.
        assert_eq!(counts.deleted_ownership, 2);
        assert_eq!(counts.deleted_operations, 1);
        assert_eq!(counts.deleted_mailbox, 1);
        let left: i64 = project
            .query_row(
                "SELECT (SELECT COUNT(*) FROM harness_thread_ownership)
                      + (SELECT COUNT(*) FROM harness_operations)
                      + (SELECT COUNT(*) FROM agent_mailboxes)",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(left, 3);

        // A database that predates all of these tables deletes what it has.
        let mut bare = Connection::open_in_memory().unwrap();
        bare.execute_batch("CREATE TABLE chat_history (session_id TEXT, content TEXT)")
            .unwrap();
        let counts = delete_project_thread(&mut bare, "thread-a", &ids).unwrap();
        assert_eq!(counts.deleted_events, 0);
        assert_eq!(counts.deleted_ownership, 0);
    }

    #[test]
    fn a_failure_rolls_the_whole_project_delete_back() {
        let mut project = project_db();
        let global = global_db();
        seed_thread(&project, &global, "thread-a", "follow-up-a");
        project
            .execute_batch(
                "CREATE TRIGGER block_operation_delete BEFORE DELETE ON harness_operations
                 BEGIN
                   SELECT RAISE(ABORT, 'blocked by test');
                 END;",
            )
            .unwrap();

        let ids = gather_session_ids(&project, &global, "thread-a").unwrap();
        let error = delete_project_thread(&mut project, "thread-a", &ids).unwrap_err();
        assert!(
            error.contains("harness_operations"),
            "unexpected error: {error}"
        );
        // Every earlier delete in the transaction is rolled back too.
        let events: i64 = project
            .query_row(
                "SELECT COUNT(*) FROM agent_events
                 WHERE session_id IN ('thread-a', 'follow-up-a')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(events, 3);
        let ownership: i64 = project
            .query_row(
                "SELECT COUNT(*) FROM harness_thread_ownership WHERE thread_id = 'thread-a'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(ownership, 1);
    }

    #[test]
    fn pending_work_blocks_a_delete() {
        let global = global_db();
        global
            .execute(
                "INSERT INTO harness_pending_tasks (id, dir, thread_id, prompt, payload, queued_at_ms)
                 VALUES ('q1', '/p', NULL, 'x', '{\"thread_id\":\"thread-a\"}', 1)",
                [],
            )
            .unwrap();
        assert!(thread_has_pending_work(&global, "thread-a").unwrap());
        assert!(!thread_has_pending_work(&global, "thread-b").unwrap());
    }

    #[test]
    fn interrupted_projection_rows_are_discovered() {
        let project = project_db();
        let global = global_db();
        // No session.meta at all: only a projected run and a turn claim. This is
        // the shape left by a crash between the provider call and the meta write.
        global
            .execute(
                "INSERT INTO harness_runs (id, thread_id, project_dir, status)
                 VALUES ('crash-session', 'thread-a', '/p', 'interrupted')",
                [],
            )
            .unwrap();
        project
            .execute(
                "INSERT INTO harness_turn_claims (session_id, thread_id)
                 VALUES ('claim-session', 'thread-a')",
                [],
            )
            .unwrap();
        let ids = gather_session_ids(&project, &global, "thread-a").unwrap();
        assert!(ids.contains(&"crash-session".to_string()));
        assert!(ids.contains(&"claim-session".to_string()));
    }

    #[test]
    fn legacy_missing_projection_schema_is_skipped_not_an_error() {
        let project = Connection::open_in_memory().unwrap();
        // A very old project database with no session.meta / turn-claim table.
        project
            .execute_batch("CREATE TABLE chat_history (id INTEGER PRIMARY KEY, content TEXT)")
            .unwrap();
        let global = Connection::open_in_memory().unwrap();
        // A pre-thread-key projection: the table exists but the column does not.
        global
            .execute_batch("CREATE TABLE harness_runs (id TEXT PRIMARY KEY)")
            .unwrap();

        let ids = gather_session_ids(&project, &global, "thread-a").unwrap();
        assert_eq!(ids, vec!["thread-a".to_string()]);
        assert!(gather_project_dirs(&global, "thread-a").unwrap().is_empty());
    }

    #[test]
    fn discovery_propagates_unexpected_row_errors() {
        let project = project_db();
        let global = Connection::open_in_memory().unwrap();
        global
            .execute_batch(
                "CREATE TABLE harness_runs (
                    id TEXT PRIMARY KEY,
                    thread_id TEXT NOT NULL,
                    project_dir TEXT NOT NULL
                )",
            )
            .unwrap();
        // SQLite allows a BLOB in a TEXT column; reading the selected `id` as
        // String is the unexpected condition this path must not swallow.
        global
            .execute(
                "INSERT INTO harness_runs (id, thread_id, project_dir) VALUES (X'00', 'thread-a', '/p')",
                [],
            )
            .unwrap();

        let error = gather_session_ids(&project, &global, "thread-a").unwrap_err();
        assert!(error.contains("harness_runs"), "unexpected error: {error}");
        assert!(
            error.contains("read thread session"),
            "unexpected error: {error}"
        );
    }

    #[test]
    fn project_dir_discovery_propagates_unexpected_row_errors() {
        let global = Connection::open_in_memory().unwrap();
        global
            .execute_batch(
                "CREATE TABLE harness_runs (
                    id TEXT PRIMARY KEY,
                    thread_id TEXT NOT NULL,
                    project_dir TEXT NOT NULL
                )",
            )
            .unwrap();
        global
            .execute(
                "INSERT INTO harness_runs (id, thread_id, project_dir) VALUES ('bad', 'thread-a', X'00')",
                [],
            )
            .unwrap();
        // `project_dir` is the selected column, so this row reaches the read
        // and must surface the type error rather than being skipped.

        let error = gather_project_dirs(&global, "thread-a").unwrap_err();
        assert!(error.contains("project dir"), "unexpected error: {error}");
    }

    #[test]
    fn malformed_tombstone_schema_is_an_error_not_a_silent_empty_set() {
        let global = Connection::open_in_memory().unwrap();
        global
            .execute_batch("CREATE TABLE harness_deleted_threads (project_dirs TEXT)")
            .unwrap();
        assert!(is_tombstoned(&global, "thread-a").is_err());
        assert!(tombstoned_set(&global).is_err());
        assert!(pending_deletions(&global).is_err());
    }
}
