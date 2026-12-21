//! Durable completion inbox for supervised workers.
//!
//! Every settled dispatch writes exactly one inbox row keyed by `dispatch_id`
//! (UNIQUE). Delivery to the parent is claim-based:
//!
//! 1. a drain claims all pending rows for one parent thread in an immediate
//!    transaction, marking them `claimed` with a per-attempt owner;
//! 2. if the parent thread has a running session, the aggregated result is
//!    published as a system notice and the rows become `notified`;
//! 3. otherwise a continuation is queued/started through the harness
//!    (`harness_start_task`), and the rows become `queued` or `delivered`;
//! 4. a retryable failure releases the claim back to `pending` so a restart or
//!    later drain can retry; a cancelled parent/task/thread marks the rows
//!    `cancelled` and never wakes the parent.
//!
//! Multiple workers that finish while the parent is idle (or while the app is
//! down) are aggregated into one notice/continuation so the parent is not
//! woken once per worker.

use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::sync::{LazyLock, Mutex};
use tauri::AppHandle;

pub const STATUS_PENDING: &str = "pending";
pub const STATUS_CLAIMED: &str = "claimed";
pub const STATUS_NOTIFIED: &str = "notified";
pub const STATUS_QUEUED: &str = "queued";
pub const STATUS_DELIVERED: &str = "delivered";
pub const STATUS_CANCELLED: &str = "cancelled";
pub const STATUS_FAILED: &str = "failed";
/// Terminal state for a completion that has no parent to notify.
pub const STATUS_UNASSIGNED: &str = "unassigned";

pub const OUTCOME_COMPLETED: &str = "completed";
pub const OUTCOME_FAILED: &str = "failed";
pub const OUTCOME_CANCELLED: &str = "cancelled";

/// A claimed batch whose owner never reports back (crash mid-delivery) is
/// retried after this lease. Startup recovery resets all claimed rows because
/// the previous process is gone.
pub const CLAIM_LEASE_MS: i64 = 5 * 60 * 1000;
pub const MAX_DELIVERY_ATTEMPTS: i64 = 5;
pub const MAX_BATCH_ENTRIES: i64 = 64;

/// Parent threads with a continuation decision in flight in this process.
/// A second drain for the same thread leaves its rows pending for the winner's
/// next pass instead of starting a duplicate continuation.
static DECIDING: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(|| Mutex::new(HashSet::new()));

/// Held while one drain owns the delivery decision for a parent thread.
struct DecisionGuard(String);

impl Drop for DecisionGuard {
    fn drop(&mut self) {
        let mut deciding = DECIDING.lock().unwrap_or_else(|poison| poison.into_inner());
        deciding.remove(&self.0);
    }
}

fn begin_decision(parent_thread_id: &str) -> Option<DecisionGuard> {
    let mut deciding = DECIDING.lock().unwrap_or_else(|poison| poison.into_inner());
    if !deciding.insert(parent_thread_id.to_string()) {
        return None;
    }
    Some(DecisionGuard(parent_thread_id.to_string()))
}

const INBOX_COLUMNS: &str = "id, dispatch_id, task_id, project_dir, parent_thread_id,
    parent_run_id, status, outcome, summary, error, changed_files_json, body,
    claimed_by, claimed_at_ms, attempts, delivered_at_ms, delivered_to, last_error,
    created_at_ms, updated_at_ms";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct InboxEntry {
    pub id: String,
    pub dispatch_id: String,
    pub task_id: String,
    pub project_dir: String,
    pub parent_thread_id: Option<String>,
    pub parent_run_id: Option<String>,
    /// pending | claimed | notified | queued | delivered | cancelled | failed | unassigned
    pub status: String,
    /// completed | failed | cancelled
    pub outcome: String,
    pub summary: Option<String>,
    pub error: Option<String>,
    pub changed_files: Vec<String>,
    pub body: String,
    pub claimed_by: Option<String>,
    pub claimed_at_ms: Option<i64>,
    pub attempts: i64,
    pub delivered_at_ms: Option<i64>,
    pub delivered_to: Option<String>,
    pub last_error: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// A claimed set of pending completions for one parent thread.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InboxBatch {
    pub owner: String,
    pub parent_thread_id: String,
    pub entries: Vec<InboxEntry>,
    /// Aggregated body shared by notices and continuation prompts.
    pub detail: String,
}

pub struct EnqueueCompletion<'a> {
    pub dispatch_id: &'a str,
    pub task_id: &'a str,
    pub project_dir: &'a str,
    pub parent_thread_id: Option<&'a str>,
    pub parent_run_id: Option<&'a str>,
    pub outcome: &'a str,
    pub summary: Option<&'a str>,
    pub error: Option<&'a str>,
    pub changed_files: &'a [String],
    pub body: &'a str,
}

pub(crate) fn ensure_schema(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS supervision_inbox (
           id TEXT PRIMARY KEY,
           dispatch_id TEXT NOT NULL UNIQUE,
           task_id TEXT NOT NULL,
           project_dir TEXT NOT NULL,
           parent_thread_id TEXT,
           parent_run_id TEXT,
           status TEXT NOT NULL,
           outcome TEXT NOT NULL,
           summary TEXT,
           error TEXT,
           changed_files_json TEXT NOT NULL DEFAULT '[]',
           body TEXT NOT NULL,
           claimed_by TEXT,
           claimed_at_ms INTEGER,
           attempts INTEGER NOT NULL DEFAULT 0,
           delivered_at_ms INTEGER,
           delivered_to TEXT,
           last_error TEXT,
           created_at_ms INTEGER NOT NULL,
           updated_at_ms INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS supervision_inbox_parent
           ON supervision_inbox(parent_thread_id, status, created_at_ms);
         CREATE INDEX IF NOT EXISTS supervision_inbox_status
           ON supervision_inbox(status, created_at_ms);",
    )
    .map_err(|e| e.to_string())
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn row_entry(row: &rusqlite::Row<'_>) -> rusqlite::Result<InboxEntry> {
    let files: String = row.get(10)?;
    Ok(InboxEntry {
        id: row.get(0)?,
        dispatch_id: row.get(1)?,
        task_id: row.get(2)?,
        project_dir: row.get(3)?,
        parent_thread_id: row.get(4)?,
        parent_run_id: row.get(5)?,
        status: row.get(6)?,
        outcome: row.get(7)?,
        summary: row.get(8)?,
        error: row.get(9)?,
        changed_files: serde_json::from_str(&files).unwrap_or_default(),
        body: row.get(11)?,
        claimed_by: row.get(12)?,
        claimed_at_ms: row.get(13)?,
        attempts: row.get(14)?,
        delivered_at_ms: row.get(15)?,
        delivered_to: row.get(16)?,
        last_error: row.get(17)?,
        created_at_ms: row.get(18)?,
        updated_at_ms: row.get(19)?,
    })
}

/// Insert one completion. Returns `None` when this dispatch already has an
/// inbox row (duplicate completion event / replay).
pub fn enqueue_completion_conn(
    conn: &Connection,
    input: &EnqueueCompletion<'_>,
    now: i64,
) -> Result<Option<InboxEntry>, String> {
    let parent_thread = input
        .parent_thread_id
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let parent_run = input
        .parent_run_id
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let status = if parent_thread.is_some() {
        STATUS_PENDING
    } else {
        STATUS_UNASSIGNED
    };
    let id = format!("inbox-{}", uuid::Uuid::new_v4());
    let files_json =
        serde_json::to_string(input.changed_files).unwrap_or_else(|_| "[]".to_string());
    let changed = conn
        .execute(
            "INSERT OR IGNORE INTO supervision_inbox
               (id, dispatch_id, task_id, project_dir, parent_thread_id, parent_run_id,
                status, outcome, summary, error, changed_files_json, body, claimed_by,
                claimed_at_ms, attempts, delivered_at_ms, delivered_to, last_error,
                created_at_ms, updated_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, NULL, NULL, 0,
                     NULL, NULL, NULL, ?13, ?13)",
            params![
                id,
                input.dispatch_id,
                input.task_id,
                input.project_dir,
                parent_thread,
                parent_run,
                status,
                input.outcome,
                input.summary,
                input.error,
                files_json,
                input.body,
                now,
            ],
        )
        .map_err(|e| e.to_string())?;
    if changed == 0 {
        return Ok(None);
    }
    entry_by_id_conn(conn, &id)
}

pub fn entry_by_id_conn(conn: &Connection, id: &str) -> Result<Option<InboxEntry>, String> {
    conn.query_row(
        &format!("SELECT {INBOX_COLUMNS} FROM supervision_inbox WHERE id = ?1"),
        params![id],
        row_entry,
    )
    .optional()
    .map_err(|e| e.to_string())
}

pub fn entry_by_dispatch_conn(
    conn: &Connection,
    dispatch_id: &str,
) -> Result<Option<InboxEntry>, String> {
    conn.query_row(
        &format!("SELECT {INBOX_COLUMNS} FROM supervision_inbox WHERE dispatch_id = ?1"),
        params![dispatch_id],
        row_entry,
    )
    .optional()
    .map_err(|e| e.to_string())
}

pub fn entries_for_parent_conn(
    conn: &Connection,
    parent_thread_id: &str,
    limit: i64,
) -> Result<Vec<InboxEntry>, String> {
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {INBOX_COLUMNS} FROM supervision_inbox
             WHERE parent_thread_id = ?1
             ORDER BY created_at_ms ASC, id ASC LIMIT ?2"
        ))
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![parent_thread_id, limit], row_entry)
        .map_err(|e| e.to_string())?;
    Ok(rows.filter_map(Result::ok).collect())
}

/// Inbox rows for a project (and optionally one parent thread), newest first.
/// This is the Supervisor's delivery view: `failed` rows carry the reason the
/// parent was never woken in `last_error`.
pub fn entries_for_project_conn(
    conn: &Connection,
    project_dir: Option<&str>,
    parent_thread_id: Option<&str>,
    limit: i64,
) -> Result<Vec<InboxEntry>, String> {
    let bounded = limit.clamp(1, 500);
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {INBOX_COLUMNS} FROM supervision_inbox
             WHERE (?1 IS NULL OR project_dir = ?1)
               AND (?2 IS NULL OR parent_thread_id = ?2)
             ORDER BY created_at_ms DESC, id DESC LIMIT ?3"
        ))
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![project_dir, parent_thread_id, bounded], row_entry)
        .map_err(|e| e.to_string())?;
    Ok(rows.filter_map(Result::ok).collect())
}

pub fn pending_for_parent_conn(
    conn: &Connection,
    parent_thread_id: &str,
) -> Result<Vec<InboxEntry>, String> {
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {INBOX_COLUMNS} FROM supervision_inbox
             WHERE parent_thread_id = ?1 AND status = 'pending'
             ORDER BY created_at_ms ASC, id ASC"
        ))
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![parent_thread_id], row_entry)
        .map_err(|e| e.to_string())?;
    Ok(rows.filter_map(Result::ok).collect())
}

/// Parent threads that currently have at least one pending completion.
pub fn pending_parent_threads_conn(conn: &Connection) -> Result<Vec<String>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT parent_thread_id FROM supervision_inbox
             WHERE status = 'pending' AND parent_thread_id IS NOT NULL
               AND TRIM(parent_thread_id) <> ''
             GROUP BY parent_thread_id
             ORDER BY MIN(created_at_ms) ASC",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(|e| e.to_string())?;
    Ok(rows.filter_map(Result::ok).collect())
}

/// Combine worker result bodies into one parent-facing detail block.
pub fn aggregate_body(entries: &[InboxEntry]) -> String {
    if entries.len() == 1 {
        return entries[0].body.clone();
    }
    let mut out = format!("{} supervised worker results:", entries.len());
    for entry in entries {
        out.push_str("\n\n");
        out.push_str(&entry.body);
    }
    out
}

/// Short headline used as the notice/continuation label.
pub fn aggregate_title(entries: &[InboxEntry]) -> String {
    if entries.len() <= 1 {
        "Subagent finished".to_string()
    } else {
        format!("Subagents finished ({})", entries.len())
    }
}

/// Internal wake-up prompt. Starts with the marker the transcript recognises as
/// an internal background update (`Background update from HARU:`).
pub fn build_continuation_prompt(detail: &str, title: &str) -> String {
    format!(
        "Background update from HARU: supervised workers you delegated have finished.\n\n{title}\n{detail}\n\nReview these worker results and continue the task if it changes what should happen next; otherwise reply briefly and stop."
    )
}

/// Reset claimed rows whose lease expired (or all claimed rows at startup when
/// `max_age_ms` is `None`). Returns the number of rows recovered.
pub fn recover_claimed_conn(
    conn: &Connection,
    now: i64,
    max_age_ms: Option<i64>,
) -> Result<usize, String> {
    let changed = match max_age_ms {
        Some(age) => conn.execute(
            "UPDATE supervision_inbox
             SET status = 'pending', claimed_by = NULL, claimed_at_ms = NULL,
                 last_error = COALESCE(last_error, 'delivery interrupted'), updated_at_ms = ?1
             WHERE status = 'claimed'
               AND (claimed_at_ms IS NULL OR claimed_at_ms <= ?2)",
            params![now, now.saturating_sub(age)],
        ),
        None => conn.execute(
            "UPDATE supervision_inbox
             SET status = 'pending', claimed_by = NULL, claimed_at_ms = NULL,
                 last_error = COALESCE(last_error, 'delivery interrupted by restart'),
                 updated_at_ms = ?1
             WHERE status = 'claimed'",
            params![now],
        ),
    }
    .map_err(|e| e.to_string())?;
    Ok(changed)
}

/// Claim all pending completions for one parent thread. Immediate transaction
/// plus a guarded UPDATE means two drains can never own the same row.
pub fn claim_batch_conn(
    conn: &mut Connection,
    parent_thread_id: &str,
    owner: &str,
    now: i64,
) -> Result<Option<InboxBatch>, String> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    // Recover an expired lease for this thread before selecting.
    tx.execute(
        "UPDATE supervision_inbox
         SET status = 'pending', claimed_by = NULL, claimed_at_ms = NULL,
             last_error = COALESCE(last_error, 'delivery lease expired'), updated_at_ms = ?1
         WHERE parent_thread_id = ?2 AND status = 'claimed'
           AND (claimed_at_ms IS NULL OR claimed_at_ms <= ?3)",
        params![now, parent_thread_id, now.saturating_sub(CLAIM_LEASE_MS)],
    )
    .map_err(|e| e.to_string())?;
    let entries: Vec<InboxEntry> = {
        let mut stmt = tx
            .prepare(&format!(
                "SELECT {INBOX_COLUMNS} FROM supervision_inbox
                 WHERE parent_thread_id = ?1 AND status = 'pending'
                 ORDER BY created_at_ms ASC, id ASC LIMIT ?2"
            ))
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![parent_thread_id, MAX_BATCH_ENTRIES], row_entry)
            .map_err(|e| e.to_string())?;
        rows.filter_map(Result::ok).collect()
    };
    if entries.is_empty() {
        tx.commit().map_err(|e| e.to_string())?;
        return Ok(None);
    }
    let mut claimed = Vec::with_capacity(entries.len());
    for mut entry in entries {
        let changed = tx
            .execute(
                "UPDATE supervision_inbox
                 SET status = 'claimed', claimed_by = ?3, claimed_at_ms = ?4, updated_at_ms = ?4
                 WHERE id = ?1 AND parent_thread_id = ?2 AND status = 'pending'",
                params![entry.id, parent_thread_id, owner, now],
            )
            .map_err(|e| e.to_string())?;
        if changed != 1 {
            // Another consumer won the row; roll back this attempt.
            return Ok(None);
        }
        entry.status = STATUS_CLAIMED.to_string();
        entry.claimed_by = Some(owner.to_string());
        entry.claimed_at_ms = Some(now);
        entry.updated_at_ms = now;
        claimed.push(entry);
    }
    tx.commit().map_err(|e| e.to_string())?;
    let detail = aggregate_body(&claimed);
    Ok(Some(InboxBatch {
        owner: owner.to_string(),
        parent_thread_id: parent_thread_id.to_string(),
        entries: claimed,
        detail,
    }))
}

/// Mark a claimed batch terminal (notified/queued/delivered/cancelled).
pub fn mark_batch_conn(
    conn: &Connection,
    batch: &InboxBatch,
    status: &str,
    delivered_to: Option<&str>,
    now: i64,
) -> Result<usize, String> {
    let mut total = 0;
    for entry in &batch.entries {
        total += conn
            .execute(
                "UPDATE supervision_inbox
                 SET status = ?3, delivered_to = ?4, delivered_at_ms = ?5, last_error = NULL,
                     claimed_by = NULL, claimed_at_ms = NULL, updated_at_ms = ?5
                 WHERE id = ?1 AND status = 'claimed' AND claimed_by = ?2",
                params![entry.id, batch.owner, status, delivered_to, now],
            )
            .map_err(|e| e.to_string())?;
    }
    Ok(total)
}

/// Release a claimed batch after a retryable delivery failure. Each entry's
/// attempt count increments; after [`MAX_DELIVERY_ATTEMPTS`] it becomes failed
/// instead of retrying forever.
pub fn release_batch_conn(
    conn: &Connection,
    batch: &InboxBatch,
    error: &str,
    now: i64,
) -> Result<usize, String> {
    let mut total = 0;
    for entry in &batch.entries {
        let attempts = entry.attempts + 1;
        let (status, delivered_to): (&str, Option<&str>) = if attempts >= MAX_DELIVERY_ATTEMPTS {
            (STATUS_FAILED, Some(error))
        } else {
            (STATUS_PENDING, None)
        };
        total += conn
            .execute(
                "UPDATE supervision_inbox
                 SET status = ?3, attempts = ?4, last_error = ?5, delivered_to = ?6,
                     delivered_at_ms = CASE WHEN ?3 = 'failed' THEN ?7 ELSE NULL END,
                     claimed_by = NULL, claimed_at_ms = NULL, updated_at_ms = ?7
                 WHERE id = ?1 AND status = 'claimed' AND claimed_by = ?2",
                params![
                    entry.id,
                    batch.owner,
                    status,
                    attempts,
                    error,
                    delivered_to,
                    now
                ],
            )
            .map_err(|e| e.to_string())?;
    }
    Ok(total)
}

fn cancel_pending_where(
    conn: &Connection,
    where_clause: &str,
    key: &str,
    reason: &str,
    now: i64,
) -> Result<usize, String> {
    conn.execute(
        &format!(
            "UPDATE supervision_inbox
             SET status = 'cancelled', delivered_at_ms = ?1, delivered_to = NULL,
                 last_error = ?2, claimed_by = NULL, claimed_at_ms = NULL, updated_at_ms = ?1
             WHERE {where_clause} AND status IN ('pending', 'claimed')"
        ),
        params![now, reason, key],
    )
    .map_err(|e| e.to_string())
}

pub fn cancel_pending_for_dispatch_conn(
    conn: &Connection,
    dispatch_id: &str,
    reason: &str,
    now: i64,
) -> Result<usize, String> {
    cancel_pending_where(conn, "dispatch_id = ?3", dispatch_id, reason, now)
}

pub fn cancel_pending_for_task_conn(
    conn: &Connection,
    task_id: &str,
    reason: &str,
    now: i64,
) -> Result<usize, String> {
    cancel_pending_where(conn, "task_id = ?3", task_id, reason, now)
}

pub fn cancel_pending_for_parent_conn(
    conn: &Connection,
    parent_thread_id: &str,
    reason: &str,
    now: i64,
) -> Result<usize, String> {
    cancel_pending_where(conn, "parent_thread_id = ?3", parent_thread_id, reason, now)
}

// ── App-level delivery ──────────────────────────────────────────────────────

fn live_parent_session(parent_thread_id: &str, parent_run_id: Option<&str>) -> Option<String> {
    let sessions = crate::agent::harness::SESSIONS.lock();
    if let Some(run_id) = parent_run_id {
        if let Some(state) = sessions.get(run_id) {
            let same_thread = state
                .thread_id
                .as_deref()
                .map(|thread| thread == parent_thread_id)
                .unwrap_or(true);
            if same_thread && state.status == "running" && !state.abort {
                return Some(run_id.to_string());
            }
        }
    }
    sessions
        .values()
        .filter(|state| {
            state.thread_id.as_deref() == Some(parent_thread_id)
                && state.status == "running"
                && !state.abort
        })
        .max_by_key(|state| state.task_seq)
        .map(|state| state.session_id.clone())
}

fn parent_runs_aborted_live(entries: &[InboxEntry]) -> bool {
    let sessions = crate::agent::harness::SESSIONS.lock();
    entries.iter().any(|entry| {
        entry
            .parent_run_id
            .as_deref()
            .and_then(|run| sessions.get(run))
            .is_some_and(|state| state.abort)
    })
}

fn latest_thread_meta(
    app: &AppHandle,
    project_dir: &str,
    thread_id: &str,
) -> Option<serde_json::Value> {
    let conn = crate::db::get_db_connection(app, project_dir).ok()?;
    let payload: String = conn
        .query_row(
            "SELECT payload FROM agent_events
             WHERE kind = 'session.meta' AND json_valid(payload)
               AND COALESCE(NULLIF(json_extract(payload, '$.thread_id'), ''), session_id) = ?1
             ORDER BY id DESC LIMIT 1",
            params![thread_id],
            |row| row.get(0),
        )
        .optional()
        .ok()??;
    serde_json_value(&payload)
}

fn serde_json_value(payload: &str) -> Option<serde_json::Value> {
    serde_json::from_str(payload).ok()
}

fn parent_cancellation_reason_sync(app: &AppHandle, batch: &InboxBatch) -> Option<String> {
    let thread = batch.parent_thread_id.as_str();
    if let Ok(conn) = super::db_conn(app) {
        if crate::agent::thread_cleanup::is_tombstoned(&conn, thread).unwrap_or(false) {
            return Some("parent thread deleted".to_string());
        }
    }
    if parent_runs_aborted_live(&batch.entries) {
        return Some("parent run aborted".to_string());
    }
    // After a restart the live registry is empty; the persisted session meta
    // records whether the delegating run was aborted before the app closed.
    let project_dir = batch
        .entries
        .first()
        .map(|entry| entry.project_dir.as_str())
        .unwrap_or_default();
    if project_dir.is_empty() {
        return None;
    }
    if let Some(meta) = latest_thread_meta(app, project_dir, thread) {
        let meta_run = meta.get("session_id").and_then(|v| v.as_str());
        let aborted = meta.get("abort").and_then(|v| v.as_bool()).unwrap_or(false);
        if aborted {
            let matches_parent_run = match (
                meta_run,
                batch
                    .entries
                    .iter()
                    .find_map(|entry| entry.parent_run_id.as_deref()),
            ) {
                (Some(meta_run), Some(parent_run)) => meta_run == parent_run,
                _ => true,
            };
            if matches_parent_run {
                return Some("parent run aborted".to_string());
            }
        }
    }
    None
}

fn preferred_parent_run(entries: &[InboxEntry]) -> Option<String> {
    entries
        .iter()
        .rev()
        .find_map(|entry| entry.parent_run_id.clone())
}

fn build_continuation_options(
    app: &AppHandle,
    batch: &InboxBatch,
    parent_run: Option<&str>,
) -> Result<crate::agent::harness::HarnessOptions, String> {
    use crate::agent::harness::HarnessOptions;

    let thread_id = batch.parent_thread_id.clone();
    let (dir, provider, model, worktree, remote_server_id) = {
        let sessions = crate::agent::harness::SESSIONS.lock();
        let live = parent_run.and_then(|run| sessions.get(run)).or_else(|| {
            sessions
                .values()
                .filter(|state| state.thread_id.as_deref() == Some(thread_id.as_str()))
                .max_by_key(|state| state.task_seq)
        });
        if let Some(state) = live {
            (
                state.dir.clone(),
                state.provider.clone(),
                state.model.clone(),
                state.worktree.clone(),
                state.remote_server_id.clone(),
            )
        } else {
            let fallback_dir = batch
                .entries
                .first()
                .map(|entry| entry.project_dir.clone())
                .unwrap_or_default();
            let meta = latest_thread_meta(app, &fallback_dir, &thread_id);
            let pick_str = |key: &str| {
                meta.as_ref()
                    .and_then(|value| value.get(key))
                    .and_then(|value| value.as_str())
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .map(str::to_string)
            };
            let meta_dir = pick_str("dir").unwrap_or(fallback_dir);
            let meta_worktree = pick_str("worktree").or_else(|| {
                let conn = super::db_conn(app).ok()?;
                let task_id = batch.entries.first().map(|entry| entry.task_id.as_str())?;
                conn.query_row(
                    "SELECT worktree FROM supervision_tasks WHERE id = ?1",
                    params![task_id],
                    |row| row.get::<_, Option<String>>(0),
                )
                .optional()
                .ok()
                .flatten()
                .flatten()
            });
            (
                meta_dir,
                pick_str("provider"),
                pick_str("model"),
                meta_worktree,
                pick_str("remote_server_id"),
            )
        }
    };
    let title = aggregate_title(&batch.entries);
    let prompt = build_continuation_prompt(&batch.detail, &title);
    Ok(HarnessOptions {
        dir,
        session_id: None,
        thread_id: Some(thread_id),
        prompt,
        attachments: Vec::new(),
        system_prompt: None,
        history: None,
        model,
        endpoint_url: None,
        api_key: None,
        max_turns: Some(8),
        mode: Some("agent".to_string()),
        continuity_block: None,
        provider,
        thinking_mode: None,
        thinking_level: None,
        skills: None,
        worktree,
        remote_server_id,
        fallback_provider: None,
        fallback_model: None,
        fallback_endpoint_url: None,
        fallback_api_key: None,
        fresh: Some(true),
        auto_approve_plan: Some(true),
        scheduled_task_id: None,
    })
}

enum BatchAction {
    Notified(String),
    Queued(String),
    Delivered(String),
    Cancelled(String),
    Retry(String),
}

async fn decide_batch(app: &AppHandle, batch: &InboxBatch) -> BatchAction {
    let parent_run = preferred_parent_run(&batch.entries);

    // Cancellation checks (tombstoned thread, aborted live run, persisted abort).
    let cancel_app = app.clone();
    let cancel_batch = batch.clone();
    let cancelled = tauri::async_runtime::spawn_blocking(move || {
        parent_cancellation_reason_sync(&cancel_app, &cancel_batch)
    })
    .await
    .ok()
    .flatten();
    if let Some(reason) = cancelled {
        return BatchAction::Cancelled(reason);
    }

    // A running parent receives the aggregated result as a system notice.
    if let Some(session) = live_parent_session(&batch.parent_thread_id, parent_run.as_deref()) {
        let title = aggregate_title(&batch.entries);
        if crate::agent::harness::publish_system_notice(&session, &title, &batch.detail) {
            return BatchAction::Notified(session);
        }
        // The run may have ended/aborted between the snapshot and the notice.
        let cancel_app = app.clone();
        let cancel_batch = batch.clone();
        let cancelled = tauri::async_runtime::spawn_blocking(move || {
            parent_cancellation_reason_sync(&cancel_app, &cancel_batch)
        })
        .await
        .ok()
        .flatten();
        if let Some(reason) = cancelled {
            return BatchAction::Cancelled(reason);
        }
    }

    // Idle/restarted parent: queue or start a continuation through the same
    // fresh-session path as any other follow-up (lease, queue, tombstone and
    // hibernation checks all live there).
    let build_app = app.clone();
    let build_batch = batch.clone();
    let build_run = parent_run.clone();
    let options = match tauri::async_runtime::spawn_blocking(move || {
        build_continuation_options(&build_app, &build_batch, build_run.as_deref())
    })
    .await
    .map_err(|e| format!("continuation options join failed: {e}"))
    .and_then(|result| result)
    {
        Ok(options) => options,
        Err(error) => return BatchAction::Retry(error),
    };
    match crate::agent::harness::harness_start_task(app.clone(), options).await {
        Ok(id) if id.starts_with("queued-") => BatchAction::Queued(id),
        Ok(id) => BatchAction::Delivered(id),
        Err(error) if error.to_ascii_lowercase().contains("deleted") => {
            BatchAction::Cancelled(error)
        }
        Err(error) => BatchAction::Retry(error),
    }
}

/// Record a terminal delivery failure on the board so the Supervisor shows why
/// a worker result never reached its parent. Returns the messages written
/// (empty while the batch is still retryable). One note per dispatch.
fn note_delivery_failures_conn(
    conn: &Connection,
    batch: &InboxBatch,
    error: &str,
) -> Vec<super::Message> {
    let mut messages = Vec::new();
    for entry in &batch.entries {
        let failed: Option<(String, String)> = conn
            .query_row(
                "SELECT task_id, dispatch_id FROM supervision_inbox
                 WHERE id = ?1 AND status = ?2",
                params![entry.id, STATUS_FAILED],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .ok()
            .flatten();
        let Some((task_id, dispatch_id)) = failed else {
            continue;
        };
        let already: Option<String> = conn
            .query_row(
                "SELECT id FROM supervision_messages
                 WHERE dispatch_id = ?1 AND kind = 'delivery_failed' LIMIT 1",
                params![&dispatch_id],
                |row| row.get(0),
            )
            .optional()
            .ok()
            .flatten();
        if already.is_some() {
            continue;
        }
        let body = format!("delivery_failed task={task_id} dispatch={dispatch_id}\n{error}");
        if let Ok(message) =
            super::insert_message(conn, &task_id, Some(&dispatch_id), "delivery_failed", &body)
        {
            messages.push(message);
        }
    }
    messages
}

/// Drain pending completions for one parent thread. Returns how many batches
/// were delivered/settled.
pub async fn drain_parent_inbox(app: AppHandle, parent_thread_id: String) -> Result<usize, String> {
    if parent_thread_id.trim().is_empty() {
        return Ok(0);
    }
    let mut settled = 0usize;
    for _ in 0..16 {
        // One delivery decision per parent at a time: a second drain for the
        // same thread leaves its rows pending for the winner's next pass
        // instead of starting a duplicate continuation.
        let Some(_decision) = begin_decision(&parent_thread_id) else {
            break;
        };
        let owner = format!("inbox-{}", uuid::Uuid::new_v4());
        let claim_app = app.clone();
        let claim_thread = parent_thread_id.clone();
        let claim_owner = owner.clone();
        let batch =
            tauri::async_runtime::spawn_blocking(move || -> Result<Option<InboxBatch>, String> {
                let mut conn = super::db_conn(&claim_app)?;
                claim_batch_conn(&mut conn, &claim_thread, &claim_owner, now_ms())
            })
            .await
            .map_err(|e| format!("inbox claim join failed: {e}"))??;
        let Some(batch) = batch else { break };
        let action = decide_batch(&app, &batch).await;
        let apply_app = app.clone();
        let apply_batch = batch.clone();
        let applied =
            tauri::async_runtime::spawn_blocking(move || -> Result<&'static str, String> {
                let conn = super::db_conn(&apply_app)?;
                let now = now_ms();
                let applied = match action {
                    BatchAction::Notified(to) => {
                        mark_batch_conn(&conn, &apply_batch, STATUS_NOTIFIED, Some(&to), now)?;
                        "continue"
                    }
                    BatchAction::Queued(to) => {
                        mark_batch_conn(&conn, &apply_batch, STATUS_QUEUED, Some(&to), now)?;
                        "continue"
                    }
                    BatchAction::Delivered(to) => {
                        mark_batch_conn(&conn, &apply_batch, STATUS_DELIVERED, Some(&to), now)?;
                        "continue"
                    }
                    BatchAction::Cancelled(reason) => {
                        mark_batch_conn(&conn, &apply_batch, STATUS_CANCELLED, None, now)?;
                        // Keep the reason in last_error for diagnostics.
                        for entry in &apply_batch.entries {
                            let _ = conn.execute(
                                "UPDATE supervision_inbox SET last_error = ?2
                             WHERE id = ?1 AND status = 'cancelled'",
                                params![entry.id, reason],
                            );
                        }
                        "continue"
                    }
                    BatchAction::Retry(error) => {
                        release_batch_conn(&conn, &apply_batch, &error, now)?;
                        for message in note_delivery_failures_conn(&conn, &apply_batch, &error) {
                            crate::event_bus::publish(
                                "supervision.message",
                                serde_json::json!(message),
                            );
                        }
                        "stop"
                    }
                };
                crate::event_bus::publish(
                    "supervision.inbox",
                    serde_json::json!({
                        "parent_thread_id": apply_batch.parent_thread_id,
                        "result": applied,
                    }),
                );
                Ok(applied)
            })
            .await
            .map_err(|e| format!("inbox settle join failed: {e}"))??;
        if applied == "stop" {
            break;
        }
        settled += 1;
    }
    Ok(settled)
}

/// Drain every parent thread with pending completions (startup recovery).
pub async fn drain_all_pending(app: AppHandle) -> Result<usize, String> {
    let query_app = app.clone();
    let threads = tauri::async_runtime::spawn_blocking(move || -> Result<Vec<String>, String> {
        let conn = super::db_conn(&query_app)?;
        pending_parent_threads_conn(&conn)
    })
    .await
    .map_err(|e| format!("inbox list join failed: {e}"))??;
    let mut total = 0;
    for thread in threads {
        total += drain_parent_inbox(app.clone(), thread).await?;
    }
    Ok(total)
}

/// Spawn a drain for one parent thread after a completion settled.
pub fn spawn_drain_for_parent(app: &AppHandle, parent_thread_id: &str) {
    let thread = parent_thread_id.trim();
    if thread.is_empty() {
        return;
    }
    let app = app.clone();
    let thread = thread.to_string();
    tauri::async_runtime::spawn(async move {
        if let Err(error) = drain_parent_inbox(app, thread).await {
            tracing::warn!("supervision inbox drain failed: {error}");
        }
    });
}

// ── Public app-level inbox accessors ────────────────────────────────────────

pub fn inbox_for_parent_thread(
    app: &AppHandle,
    parent_thread_id: &str,
) -> Result<Vec<InboxEntry>, String> {
    let conn = super::db_conn(app)?;
    entries_for_parent_conn(&conn, parent_thread_id, 200)
}

/// Delivery rows for the Supervisor: project-wide (and optionally one parent
/// thread), newest first.
pub fn inbox_entries(
    app: &AppHandle,
    project_dir: Option<&str>,
    parent_thread_id: Option<&str>,
    limit: Option<i64>,
) -> Result<Vec<InboxEntry>, String> {
    let conn = super::db_conn(app)?;
    entries_for_project_conn(&conn, project_dir, parent_thread_id, limit.unwrap_or(100))
}

pub fn pending_inbox_count(app: &AppHandle) -> Result<i64, String> {
    let conn = super::db_conn(app)?;
    conn.query_row(
        "SELECT COUNT(*) FROM supervision_inbox WHERE status = 'pending'",
        [],
        |row| row.get(0),
    )
    .map_err(|e| e.to_string())
}

/// Aggregate body of all currently pending completions for a parent thread.
pub fn pending_aggregate_for_parent(
    app: &AppHandle,
    parent_thread_id: &str,
) -> Result<Option<String>, String> {
    let conn = super::db_conn(app)?;
    let entries = pending_for_parent_conn(&conn, parent_thread_id)?;
    if entries.is_empty() {
        Ok(None)
    } else {
        Ok(Some(aggregate_body(&entries)))
    }
}

pub fn inbox_entry_for_dispatch(
    app: &AppHandle,
    dispatch_id: &str,
) -> Result<Option<InboxEntry>, String> {
    let conn = super::db_conn(app)?;
    entry_by_dispatch_conn(&conn, dispatch_id)
}

/// Cancel pending completions for a parent thread (for example when the parent
/// run was explicitly stopped). Returns the number of cancelled rows.
pub fn cancel_inbox_for_parent(
    app: &AppHandle,
    parent_thread_id: &str,
    reason: &str,
) -> Result<usize, String> {
    let conn = super::db_conn(app)?;
    cancel_pending_for_parent_conn(&conn, parent_thread_id, reason, now_ms())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::supervision::ensure_schema_conn;

    fn test_conn() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        ensure_schema_conn(&conn).unwrap();
        conn
    }

    fn enqueue(
        conn: &Connection,
        dispatch: &str,
        task: &str,
        thread: Option<&str>,
        run: Option<&str>,
        body: &str,
    ) -> Option<InboxEntry> {
        enqueue_completion_conn(
            conn,
            &EnqueueCompletion {
                dispatch_id: dispatch,
                task_id: task,
                project_dir: "/proj",
                parent_thread_id: thread,
                parent_run_id: run,
                outcome: OUTCOME_COMPLETED,
                summary: Some(body),
                error: None,
                changed_files: &[],
                body,
            },
            100,
        )
        .unwrap()
    }

    #[test]
    fn enqueue_is_deduplicated_by_dispatch_id() {
        let conn = test_conn();
        let first = enqueue(
            &conn,
            "d1",
            "t1",
            Some("thread-1"),
            Some("run-1"),
            "first body",
        );
        assert!(first.is_some());
        let second = enqueue(
            &conn,
            "d1",
            "t1",
            Some("thread-1"),
            Some("run-1"),
            "second body",
        );
        assert!(second.is_none());
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM supervision_inbox", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(count, 1);
        let entry = entry_by_dispatch_conn(&conn, "d1").unwrap().unwrap();
        assert_eq!(entry.body, "first body");
    }

    #[test]
    fn completion_without_parent_is_terminal_unassigned() {
        let conn = test_conn();
        let entry = enqueue(&conn, "d1", "t1", None, None, "body").unwrap();
        assert_eq!(entry.status, STATUS_UNASSIGNED);
        assert!(pending_parent_threads_conn(&conn).unwrap().is_empty());
    }

    #[test]
    fn claim_is_exclusive_and_marks_all_pending_for_parent() {
        let mut conn = test_conn();
        enqueue(&conn, "d1", "t1", Some("thread-1"), Some("run-1"), "one");
        enqueue(&conn, "d2", "t2", Some("thread-1"), Some("run-1"), "two");
        enqueue(&conn, "d3", "t3", Some("thread-2"), Some("run-2"), "other");
        let batch = claim_batch_conn(&mut conn, "thread-1", "owner-a", 200)
            .unwrap()
            .unwrap();
        assert_eq!(batch.entries.len(), 2);
        assert_eq!(batch.entries[0].status, STATUS_CLAIMED);
        assert_eq!(batch.entries[0].claimed_by.as_deref(), Some("owner-a"));
        assert!(batch.detail.contains("one"));
        assert!(batch.detail.contains("two"));
        assert!(!batch.detail.contains("other"));
        // Second claimant sees nothing for this thread.
        assert!(claim_batch_conn(&mut conn, "thread-1", "owner-b", 200)
            .unwrap()
            .is_none());
        // Other thread remains available.
        let other = claim_batch_conn(&mut conn, "thread-2", "owner-b", 200)
            .unwrap()
            .unwrap();
        assert_eq!(other.entries.len(), 1);
    }

    #[test]
    fn mark_batch_is_guarded_by_owner() {
        let mut conn = test_conn();
        enqueue(&conn, "d1", "t1", Some("thread-1"), None, "one");
        let batch = claim_batch_conn(&mut conn, "thread-1", "owner-a", 200)
            .unwrap()
            .unwrap();
        let mut forged = batch.clone();
        forged.owner = "owner-b".to_string();
        assert_eq!(
            mark_batch_conn(&conn, &forged, STATUS_NOTIFIED, Some("sess-1"), 300).unwrap(),
            0
        );
        assert_eq!(
            mark_batch_conn(&conn, &batch, STATUS_NOTIFIED, Some("sess-1"), 300).unwrap(),
            1
        );
        let entry = entry_by_dispatch_conn(&conn, "d1").unwrap().unwrap();
        assert_eq!(entry.status, STATUS_NOTIFIED);
        assert_eq!(entry.delivered_to.as_deref(), Some("sess-1"));
        assert_eq!(entry.delivered_at_ms, Some(300));
    }

    #[test]
    fn retryable_release_returns_to_pending_and_eventually_fails() {
        let mut conn = test_conn();
        enqueue(&conn, "d1", "t1", Some("thread-1"), None, "one");
        for attempt in 1..MAX_DELIVERY_ATTEMPTS {
            let batch = claim_batch_conn(&mut conn, "thread-1", "owner", 100 + attempt)
                .unwrap()
                .unwrap();
            assert_eq!(
                release_batch_conn(&conn, &batch, "start failed", 200 + attempt).unwrap(),
                1
            );
            let entry = entry_by_dispatch_conn(&conn, "d1").unwrap().unwrap();
            assert_eq!(entry.status, STATUS_PENDING);
            assert_eq!(entry.attempts, attempt);
            assert_eq!(entry.last_error.as_deref(), Some("start failed"));
        }
        let batch = claim_batch_conn(&mut conn, "thread-1", "owner", 999)
            .unwrap()
            .unwrap();
        release_batch_conn(&conn, &batch, "still failing", 1000).unwrap();
        let entry = entry_by_dispatch_conn(&conn, "d1").unwrap().unwrap();
        assert_eq!(entry.status, STATUS_FAILED);
        assert_eq!(entry.attempts, MAX_DELIVERY_ATTEMPTS);
        assert!(claim_batch_conn(&mut conn, "thread-1", "owner", 1001)
            .unwrap()
            .is_none());
    }

    #[test]
    fn expired_claim_is_recovered_by_next_drain() {
        let mut conn = test_conn();
        enqueue(&conn, "d1", "t1", Some("thread-1"), None, "one");
        let _ = claim_batch_conn(&mut conn, "thread-1", "dead-owner", 100)
            .unwrap()
            .unwrap();
        // Within lease: no reclaim.
        assert!(
            claim_batch_conn(&mut conn, "thread-1", "owner-b", 100 + CLAIM_LEASE_MS - 1)
                .unwrap()
                .is_none()
        );
        // Past lease: recovered and claimed.
        let batch = claim_batch_conn(&mut conn, "thread-1", "owner-b", 100 + CLAIM_LEASE_MS + 1)
            .unwrap()
            .unwrap();
        assert_eq!(batch.owner, "owner-b");
        assert_eq!(batch.entries.len(), 1);
    }

    #[test]
    fn startup_recovery_resets_all_claimed_rows() {
        let mut conn = test_conn();
        enqueue(&conn, "d1", "t1", Some("thread-1"), None, "one");
        let _ = claim_batch_conn(&mut conn, "thread-1", "owner", 100)
            .unwrap()
            .unwrap();
        assert_eq!(recover_claimed_conn(&conn, 101, None).unwrap(), 1);
        let entry = entry_by_dispatch_conn(&conn, "d1").unwrap().unwrap();
        assert_eq!(entry.status, STATUS_PENDING);
        assert!(entry.claimed_by.is_none());
    }

    #[test]
    fn cancel_prevents_claim_and_wake() {
        let mut conn = test_conn();
        enqueue(&conn, "d1", "t1", Some("thread-1"), None, "one");
        enqueue(&conn, "d2", "t1", Some("thread-1"), None, "two");
        assert_eq!(
            cancel_pending_for_task_conn(&conn, "t1", "Task cancelled", 150).unwrap(),
            2
        );
        let entry = entry_by_dispatch_conn(&conn, "d1").unwrap().unwrap();
        assert_eq!(entry.status, STATUS_CANCELLED);
        assert_eq!(entry.last_error.as_deref(), Some("Task cancelled"));
        assert!(claim_batch_conn(&mut conn, "thread-1", "owner", 200)
            .unwrap()
            .is_none());
    }

    #[test]
    fn cancel_for_parent_cancels_pending_and_claimed() {
        let mut conn = test_conn();
        enqueue(&conn, "d1", "t1", Some("thread-1"), None, "one");
        enqueue(&conn, "d2", "t2", Some("thread-1"), None, "two");
        let _ = claim_batch_conn(&mut conn, "thread-1", "owner", 100)
            .unwrap()
            .unwrap();
        assert_eq!(
            cancel_pending_for_parent_conn(&conn, "thread-1", "parent aborted", 200).unwrap(),
            2
        );
        let entry = entry_by_dispatch_conn(&conn, "d1").unwrap().unwrap();
        assert_eq!(entry.status, STATUS_CANCELLED);
        assert!(entry.claimed_by.is_none());
    }

    #[test]
    fn aggregate_includes_every_worker_result_and_title() {
        let conn = test_conn();
        let one = enqueue(&conn, "d1", "t1", Some("thread-1"), None, "worker one").unwrap();
        let two = enqueue(&conn, "d2", "t2", Some("thread-1"), None, "worker two").unwrap();
        assert_eq!(aggregate_body(&[one.clone()]), "worker one");
        assert_eq!(aggregate_title(&[one.clone()]), "Subagent finished");
        let both = aggregate_body(&[one.clone(), two.clone()]);
        assert!(both.contains("2 supervised worker results"));
        assert!(both.contains("worker one"));
        assert!(both.contains("worker two"));
        assert_eq!(aggregate_title(&[one, two]), "Subagents finished (2)");
        let prompt = build_continuation_prompt("detail", "Subagents finished (2)");
        assert!(prompt.starts_with("Background update from HARU:"));
        assert!(prompt.contains("detail"));
    }

    fn enqueue_at(
        conn: &Connection,
        dispatch: &str,
        task: &str,
        thread: Option<&str>,
        now: i64,
    ) -> InboxEntry {
        enqueue_completion_conn(
            conn,
            &EnqueueCompletion {
                dispatch_id: dispatch,
                task_id: task,
                project_dir: "/proj",
                parent_thread_id: thread,
                parent_run_id: None,
                outcome: OUTCOME_COMPLETED,
                summary: Some("done"),
                error: None,
                changed_files: &[],
                body: "body",
            },
            now,
        )
        .unwrap()
        .unwrap()
    }

    #[test]
    fn project_inbox_filters_by_project_and_parent_newest_first() {
        let conn = test_conn();
        enqueue_at(&conn, "d1", "t1", Some("thread-1"), 100);
        enqueue_at(&conn, "d2", "t2", Some("thread-1"), 200);
        enqueue_at(&conn, "d3", "t3", Some("thread-2"), 300);

        let all = entries_for_project_conn(&conn, Some("/proj"), None, 10).unwrap();
        assert_eq!(all.len(), 3);
        assert_eq!(all[0].dispatch_id, "d3");
        assert_eq!(all[2].dispatch_id, "d1");

        let one_thread =
            entries_for_project_conn(&conn, Some("/proj"), Some("thread-1"), 10).unwrap();
        assert_eq!(one_thread.len(), 2);
        assert_eq!(one_thread[0].dispatch_id, "d2");

        assert!(
            entries_for_project_conn(&conn, Some("/elsewhere"), None, 10)
                .unwrap()
                .is_empty()
        );
        // The limit is bounded rather than rejected.
        assert_eq!(
            entries_for_project_conn(&conn, None, None, 0)
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn continuation_decision_is_exclusive_per_thread() {
        let first = begin_decision("thread-guard-a").unwrap();
        assert!(begin_decision("thread-guard-a").is_none());
        let other = begin_decision("thread-guard-b").unwrap();
        drop(first);
        let again = begin_decision("thread-guard-a").unwrap();
        drop(other);
        drop(again);
    }

    #[test]
    fn exhausted_delivery_notes_a_board_message_once() {
        let mut conn = test_conn();
        enqueue(&conn, "d1", "t1", Some("thread-1"), None, "one");
        for attempt in 0..MAX_DELIVERY_ATTEMPTS {
            let batch = claim_batch_conn(&mut conn, "thread-1", "owner", 100 + attempt)
                .unwrap()
                .unwrap();
            release_batch_conn(&conn, &batch, "start failed", 200 + attempt).unwrap();
        }
        let entry = entry_by_dispatch_conn(&conn, "d1").unwrap().unwrap();
        assert_eq!(entry.status, STATUS_FAILED);
        let batch = InboxBatch {
            owner: "owner".to_string(),
            parent_thread_id: "thread-1".to_string(),
            entries: vec![entry],
            detail: String::new(),
        };
        let messages = note_delivery_failures_conn(&conn, &batch, "start failed");
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].kind, "delivery_failed");
        assert!(messages[0].body.contains("dispatch=d1"));
        // A second pass is deduplicated.
        assert!(note_delivery_failures_conn(&conn, &batch, "start failed").is_empty());
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM supervision_messages WHERE kind = 'delivery_failed'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 1);
    }
}
