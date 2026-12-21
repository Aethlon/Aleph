//! Explicit durable runs and turn items.
//!
//! Sessions are the runtime object; runs are the durable projection the UI and
//! future remote clients read. A run is one harness session (one fresh-context
//! execution in a thread), and a turn item is one durable message or tool call
//! inside it. Both tables live in the global DB so a thread can be reconstructed
//! without opening every project database.
//!
//! Projection is incremental and idempotent:
//! - a session upsert projects its run row;
//! - every `chat.turn` insert projects its items;
//! - `backfill_dir` replays older `session.meta` / `chat.turn` rows into the
//!   same tables, so sessions created before this feature appear unchanged.
//!
//! IDs are derived from the source event (`<run>:<seq>:message`,
//! `<run>:<seq>:tool:<n>`), which makes a backfill after a crash harmless.

use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use tauri::AppHandle;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DurableRun {
    pub id: String,
    pub thread_id: String,
    pub project_dir: String,
    pub worktree: Option<String>,
    pub worktree_branch: Option<String>,
    pub status: String,
    pub mode: Option<String>,
    pub intent: String,
    pub summary: Option<String>,
    pub error: Option<String>,
    pub started_at_ms: i64,
    pub ended_at_ms: Option<i64>,
    pub turns_used: u32,
    pub tokens_used: u64,
    pub item_count: u32,
    pub updated_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_ledger: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TurnItem {
    pub id: String,
    pub run_id: String,
    pub thread_id: String,
    pub project_dir: String,
    pub seq: i64,
    /// message | tool
    pub item_type: String,
    pub role: Option<String>,
    pub text: String,
    pub tool_name: Option<String>,
    pub status: Option<String>,
    /// Serialized source event. For tool items this carries the *bounded*
    /// tool text only (`swarm::tools` caps it, with the
    /// `[showing first N of M chars; full output saved to <path>]` marker
    /// when the full output was spilled under `.haru/tool-output/`); the
    /// full pre-truncation output is never copied into this column.
    pub payload_json: String,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BackfillReport {
    pub projects: usize,
    pub runs: usize,
    pub items: usize,
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// The runs projection schema. Shared by the live connection and the SQLite
/// tests so a test never exercises a shape production does not create.
fn ensure_schema(conn: &rusqlite::Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS harness_runs (
           id TEXT PRIMARY KEY,
           thread_id TEXT NOT NULL,
           project_dir TEXT NOT NULL,
           worktree TEXT,
           worktree_branch TEXT,
           status TEXT NOT NULL,
           mode TEXT,
           intent TEXT NOT NULL DEFAULT '',
           summary TEXT,
           error TEXT,
           started_at_ms INTEGER NOT NULL,
           ended_at_ms INTEGER,
           turns_used INTEGER NOT NULL DEFAULT 0,
           tokens_used INTEGER NOT NULL DEFAULT 0,
           item_count INTEGER NOT NULL DEFAULT 0,
           updated_at_ms INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS idx_harness_runs_thread
           ON harness_runs (thread_id, started_at_ms DESC);
         CREATE TABLE IF NOT EXISTS harness_turn_items (
           id TEXT PRIMARY KEY,
           run_id TEXT NOT NULL,
           thread_id TEXT NOT NULL,
           project_dir TEXT NOT NULL,
           seq INTEGER NOT NULL,
           item_type TEXT NOT NULL,
           role TEXT,
           text TEXT NOT NULL DEFAULT '',
           tool_name TEXT,
           status TEXT,
           payload_json TEXT NOT NULL DEFAULT '{}',
           created_at_ms INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS idx_harness_turn_items_run
           ON harness_turn_items (run_id, seq ASC, id ASC);",
    )
    .map_err(|e| e.to_string())
}

fn db_conn(app: &AppHandle) -> Result<crate::db::DbPooledConn, String> {
    let conn = crate::db::get_global_db_connection(app)?;
    ensure_schema(&conn)?;
    Ok(conn)
}

fn row_run(row: &rusqlite::Row<'_>) -> rusqlite::Result<DurableRun> {
    Ok(DurableRun {
        id: row.get(0)?,
        thread_id: row.get(1)?,
        project_dir: row.get(2)?,
        worktree: row.get(3)?,
        worktree_branch: row.get(4)?,
        status: row.get(5)?,
        mode: row.get(6)?,
        intent: row.get(7)?,
        summary: row.get(8)?,
        error: row.get(9)?,
        started_at_ms: row.get(10)?,
        ended_at_ms: row.get(11)?,
        turns_used: row.get::<_, i64>(12)?.max(0) as u32,
        tokens_used: row.get::<_, i64>(13)?.max(0) as u64,
        item_count: row.get::<_, i64>(14)?.max(0) as u32,
        updated_at_ms: row.get(15)?,
        execution_ledger: None,
    })
}

const RUN_COLUMNS: &str = "id, thread_id, project_dir, worktree, worktree_branch,
    status, mode, intent, summary, error, started_at_ms, ended_at_ms,
    turns_used, tokens_used, item_count, updated_at_ms";

#[derive(Debug, Clone)]
struct RunSeed {
    id: String,
    thread_id: String,
    project_dir: String,
    worktree: Option<String>,
    worktree_branch: Option<String>,
    status: String,
    mode: Option<String>,
    intent: String,
    summary: Option<String>,
    error: Option<String>,
    started_at_ms: i64,
    ended_at_ms: Option<i64>,
    turns_used: u32,
    updated_at_ms: i64,
}

/// A meta row recorded while a session was running can outlive the process that
/// wrote it. Only a session still in memory is allowed to claim "running";
/// everything else is an interrupted run, not a permanently live one. `is_live`
/// is passed in so callers never hold the SESSIONS lock across this projection.
fn effective_status(meta_status: &str, ended_at_ms: Option<i64>, is_live: bool) -> String {
    if meta_status == "running" && ended_at_ms.is_none() && !is_live {
        "interrupted".to_string()
    } else {
        meta_status.to_string()
    }
}

fn run_seed_from_value(dir: &str, session_id: &str, value: &Value, is_live: bool) -> RunSeed {
    let meta_status = value
        .get("status")
        .and_then(|v| v.as_str())
        .unwrap_or("unknown");
    let ended_at_ms = value.get("ended_at_ms").and_then(|v| v.as_i64());
    let started_at_ms = value
        .get("started_at_ms")
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    RunSeed {
        id: session_id.to_string(),
        thread_id: value
            .get("thread_id")
            .and_then(|v| v.as_str())
            .filter(|v| !v.is_empty())
            .unwrap_or(session_id)
            .to_string(),
        project_dir: value
            .get("dir")
            .and_then(|v| v.as_str())
            .unwrap_or(dir)
            .to_string(),
        worktree: value
            .get("worktree")
            .and_then(|v| v.as_str())
            .map(str::to_string),
        worktree_branch: value
            .get("worktree_branch")
            .and_then(|v| v.as_str())
            .map(str::to_string),
        status: effective_status(meta_status, ended_at_ms, is_live),
        mode: value
            .get("mode")
            .and_then(|v| v.as_str())
            .map(str::to_string),
        intent: value
            .get("prompt")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string(),
        summary: value
            .get("last_summary")
            .and_then(|v| v.as_str())
            .map(str::to_string),
        error: value
            .get("error")
            .and_then(|v| v.as_str())
            .map(str::to_string),
        started_at_ms,
        ended_at_ms,
        turns_used: value
            .get("turns_used")
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as u32,
        updated_at_ms: ended_at_ms.unwrap_or_else(now_ms),
    }
}

fn upsert_run(conn: &rusqlite::Connection, seed: &RunSeed) -> Result<(), String> {
    conn.execute(
        "INSERT INTO harness_runs
           (id, thread_id, project_dir, worktree, worktree_branch, status, mode,
            intent, summary, error, started_at_ms, ended_at_ms, turns_used,
            tokens_used, item_count, updated_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, 0, 0, ?14)
         ON CONFLICT(id) DO UPDATE SET
           thread_id = excluded.thread_id,
           project_dir = excluded.project_dir,
           worktree = excluded.worktree,
           worktree_branch = excluded.worktree_branch,
           status = excluded.status,
           mode = excluded.mode,
           intent = excluded.intent,
           summary = excluded.summary,
           error = excluded.error,
           started_at_ms = excluded.started_at_ms,
           ended_at_ms = excluded.ended_at_ms,
           turns_used = excluded.turns_used,
           updated_at_ms = excluded.updated_at_ms",
        params![
            &seed.id,
            &seed.thread_id,
            &seed.project_dir,
            &seed.worktree,
            &seed.worktree_branch,
            &seed.status,
            &seed.mode,
            &seed.intent,
            &seed.summary,
            &seed.error,
            seed.started_at_ms,
            seed.ended_at_ms,
            seed.turns_used as i64,
            seed.updated_at_ms
        ],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// Live projection from the in-memory session state. Best-effort.
pub fn project_run(app: &AppHandle, dir: &str, state: &crate::agent::harness::HarnessSessionState) {
    let Ok(value) = serde_json::to_value(state) else {
        return;
    };
    let seed = run_seed_from_value(dir, &state.session_id, &value, true);
    // A live run cannot be deleted (the command refuses running threads), but
    // a stale background continuation can settle after the user removed the
    // conversation. Never let that write a new projection row. An unreadable
    // tombstone is treated as "do not write": a missing projection is repaired
    // by backfill, while a resurrection is not.
    let conn = match db_conn(app) {
        Ok(conn) => conn,
        Err(error) => {
            tracing::warn!("project run {}: {error}", state.session_id);
            return;
        }
    };
    match crate::agent::thread_cleanup::is_tombstoned(&conn, &seed.thread_id).and_then(|deleted| {
        if deleted {
            Ok(true)
        } else {
            crate::agent::thread_cleanup::is_tombstoned(&conn, &seed.id)
        }
    }) {
        Ok(true) => return,
        Ok(false) => {}
        Err(error) => {
            tracing::warn!("project run {} skipped: {error}", state.session_id);
            return;
        }
    }
    match upsert_run(&conn, &seed) {
        Ok(()) => {}
        Err(e) => tracing::warn!("project run {}: {}", state.session_id, e),
    }
}

/// Re-project the current status for a session id (finish/error/abort paths).
pub fn project_session_by_id(session_id: &str) {
    let Some(app) = crate::agent::permission_store::app_handle() else {
        return;
    };
    let state = {
        let sessions = crate::agent::harness::SESSIONS.lock();
        sessions.get(session_id).cloned()
    };
    if let Some(state) = state {
        project_run(&app, &state.dir, &state);
    }
}

#[derive(Debug, Clone)]
struct ProjectedItem {
    id: String,
    item_type: &'static str,
    role: Option<String>,
    text: String,
    tool_name: Option<String>,
    status: Option<String>,
    payload_json: String,
    seq: i64,
}

/// Pure payload → item projection, so the shape is testable without a database.
fn turn_items_from_payload(run_id: &str, seq: i64, payload: &Value) -> Vec<ProjectedItem> {
    let mut items = Vec::new();
    let mut tool_positions: HashMap<String, usize> = HashMap::new();
    let role = payload
        .get("role")
        .and_then(|v| v.as_str())
        .unwrap_or("assistant")
        .to_string();

    if let Some(events) = payload
        .get("parts")
        .and_then(|p| p.get("events"))
        .and_then(|v| v.as_array())
        .filter(|arr| !arr.is_empty())
    {
        for (index, ev) in events.iter().enumerate() {
            let kind = ev.get("kind").and_then(|v| v.as_str()).unwrap_or("event");
            match kind {
                "tool" => {
                    let name = ev
                        .get("name")
                        .and_then(|v| v.as_str())
                        .unwrap_or("tool")
                        .to_string();
                    let call_id = ev
                        .get("call_id")
                        .and_then(|v| v.as_str())
                        .map(str::to_string);
                    let item = ProjectedItem {
                        id: format!("{run_id}:{seq}:tool:{index}"),
                        item_type: "tool",
                        role: Some(role.clone()),
                        text: name.clone(),
                        tool_name: Some(name),
                        status: ev
                            .get("status")
                            .and_then(|v| v.as_str())
                            .map(str::to_string),
                        payload_json: ev.to_string(),
                        seq,
                    };
                    // A turn payload carries both the call event and its
                    // result event under one call_id. Keep only the final
                    // event, so a tool call is one row in Runs and one call in
                    // the eval, not two.
                    match call_id {
                        Some(call_id) => match tool_positions.get(&call_id) {
                            Some(position) => items[*position] = item,
                            None => {
                                tool_positions.insert(call_id, items.len());
                                items.push(item);
                            }
                        },
                        None => items.push(item),
                    }
                }
                "reasoning" | "commentary" | "message" => {
                    let text = ev
                        .get("text")
                        .and_then(|v| v.as_str())
                        .unwrap_or_default()
                        .to_string();
                    if text.trim().is_empty() {
                        continue;
                    }
                    items.push(ProjectedItem {
                        id: format!("{run_id}:{seq}:{kind}:{index}"),
                        item_type: "message",
                        role: Some(role.clone()),
                        text,
                        tool_name: None,
                        status: None,
                        payload_json: ev.to_string(),
                        seq,
                    });
                }
                _ => {
                    items.push(ProjectedItem {
                        id: format!("{run_id}:{seq}:ev:{index}"),
                        item_type: "message",
                        role: Some(role.clone()),
                        text: ev
                            .get("text")
                            .and_then(|v| v.as_str())
                            .unwrap_or(kind)
                            .to_string(),
                        tool_name: None,
                        status: ev
                            .get("status")
                            .and_then(|v| v.as_str())
                            .map(str::to_string),
                        payload_json: ev.to_string(),
                        seq,
                    });
                }
            }
        }
        if !items.is_empty() {
            return items;
        }
    }

    let text = payload
        .get("content")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();
    // A tool-only turn has no prose. Do not project an empty message item for
    // it; the tool rows are the record.
    if !text.trim().is_empty() {
        items.push(ProjectedItem {
            id: format!("{run_id}:{seq}:message"),
            item_type: "message",
            role: Some(role.clone()),
            text,
            tool_name: None,
            status: None,
            payload_json: payload.to_string(),
            seq,
        });
    }

    if let Some(tools) = payload
        .get("parts")
        .and_then(|p| p.get("tools"))
        .and_then(|v| v.as_array())
    {
        for (index, tool) in tools.iter().enumerate() {
            let name = tool
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("tool")
                .to_string();
            items.push(ProjectedItem {
                id: format!("{run_id}:{seq}:tool:{index}"),
                item_type: "tool",
                role: Some(role.clone()),
                text: name.clone(),
                tool_name: Some(name),
                status: tool
                    .get("status")
                    .and_then(|v| v.as_str())
                    .map(str::to_string),
                payload_json: tool.to_string(),
                seq,
            });
        }
    }

    if items.is_empty() {
        // Every recorded turn must own at least one durable row. Usage is
        // counted on a turn's first projection, detected by "this turn already
        // has rows", so an empty or failed turn with no prose and no tools
        // needs an anchor or its usage would be re-counted on every replay.
        // The text is empty, so the Runs panel does not render it.
        items.push(ProjectedItem {
            id: format!("{run_id}:{seq}:message"),
            item_type: "message",
            role: Some(role),
            text: String::new(),
            tool_name: None,
            status: None,
            payload_json: payload.to_string(),
            seq,
        });
    }
    items
}

/// Provider-reported usage for one turn.
///
/// `None` means the payload carries no usage (`{}` on user turns, or a provider
/// that did not report it). That is not a confirmed zero, so callers must leave
/// an existing total alone instead of writing 0 over it.
fn projection_tokens(payload: &Value) -> Option<u64> {
    let usage = payload.get("usage")?.as_object()?;
    if let Some(total) = usage.get("total_tokens").and_then(Value::as_u64) {
        return Some(total);
    }
    match (
        usage.get("prompt_tokens").and_then(Value::as_u64),
        usage.get("completion_tokens").and_then(Value::as_u64),
    ) {
        (Some(prompt), Some(completion)) => Some(prompt.saturating_add(completion)),
        _ => None,
    }
}

/// Project one `chat.turn` payload. Returns the number of new items written.
///
/// Usage belongs to the turn, not to the rows it happens to produce: a
/// tool-only assistant turn has no message row, and a failed turn may own
/// nothing but its anchor. It is counted on the turn's first projection and
/// never again, so replaying the same event (backfill runs on every Runs read)
/// cannot double count it.
fn project_turn_item_conn(
    conn: &rusqlite::Connection,
    dir: &str,
    session_id: &str,
    seq: i64,
    payload: &Value,
) -> Result<usize, String> {
    let thread_id: Option<String> = conn
        .query_row(
            "SELECT thread_id FROM harness_runs WHERE id = ?1",
            params![session_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    let thread_id = match thread_id {
        Some(thread_id) => thread_id,
        None => {
            // A turn can arrive before the meta projection (or for an old
            // session that has no meta row). Keep it rather than dropping it.
            if crate::agent::thread_cleanup::is_tombstoned(conn, session_id)? {
                return Ok(0);
            }
            let seed = RunSeed {
                id: session_id.to_string(),
                thread_id: session_id.to_string(),
                project_dir: dir.to_string(),
                worktree: None,
                worktree_branch: None,
                status: "unknown".to_string(),
                mode: None,
                intent: payload
                    .get("role")
                    .and_then(|v| v.as_str())
                    .filter(|role| *role == "user")
                    .and_then(|_| payload.get("content"))
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_string(),
                summary: None,
                error: None,
                started_at_ms: payload
                    .get("ts")
                    .and_then(|v| v.as_i64())
                    .unwrap_or_else(now_ms),
                ended_at_ms: None,
                turns_used: 0,
                updated_at_ms: now_ms(),
            };
            upsert_run(conn, &seed)?;
            seed.thread_id
        }
    };
    // A turn can settle just after its thread was deleted. The tombstone makes
    // that write a no-op instead of a resurrection; the next launch retries the
    // deletion and clears it.
    if crate::agent::thread_cleanup::is_tombstoned(conn, &thread_id)? {
        return Ok(0);
    }
    let ts = payload
        .get("ts")
        .and_then(|v| v.as_i64())
        .unwrap_or_else(now_ms);
    let items = turn_items_from_payload(session_id, seq, payload);
    // Backfill replays turns that are already complete. This read-only check
    // keeps those replays from taking a write lock at all: when every item id
    // is stored, the insert below could add nothing and the turn has already
    // counted its usage.
    let mut already_complete = !items.is_empty();
    for item in &items {
        let exists: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM harness_turn_items WHERE id = ?1)",
                params![&item.id],
                |row| row.get(0),
            )
            .map_err(|e| e.to_string())?;
        if !exists {
            already_complete = false;
            break;
        }
    }
    if already_complete {
        return Ok(0);
    }
    // Immediate transaction: the "has this turn been projected yet?" read and
    // the insert/update derived from it must not interleave with another
    // connection projecting the same turn, or both could count its usage.
    let tx = rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    let turn_already_projected: bool = tx
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM harness_turn_items WHERE run_id = ?1 AND seq = ?2)",
            params![session_id, seq],
            |row| row.get(0),
        )
        .map_err(|e| e.to_string())?;
    // `None` is unavailable usage, not zero: leave the run's total untouched
    // rather than writing a confirmed zero over it.
    let tokens = if turn_already_projected {
        None
    } else {
        projection_tokens(payload)
    };
    let mut added = 0usize;
    for item in &items {
        let rows = tx
            .execute(
                "INSERT OR IGNORE INTO harness_turn_items
                   (id, run_id, thread_id, project_dir, seq, item_type, role, text,
                    tool_name, status, payload_json, created_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                params![
                    &item.id,
                    session_id,
                    &thread_id,
                    dir,
                    item.seq,
                    item.item_type,
                    &item.role,
                    &item.text,
                    &item.tool_name,
                    &item.status,
                    &item.payload_json,
                    ts
                ],
            )
            .map_err(|e| e.to_string())?;
        added += rows;
    }
    if added > 0 || tokens.is_some() {
        tx.execute(
            "UPDATE harness_runs
             SET item_count = item_count + ?2,
                 tokens_used = tokens_used + ?3,
                 updated_at_ms = ?4
             WHERE id = ?1",
            params![
                session_id,
                added as i64,
                tokens.unwrap_or_default().min(i64::MAX as u64) as i64,
                now_ms()
            ],
        )
        .map_err(|e| e.to_string())?;
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(added)
}

fn project_turn_item(
    app: &AppHandle,
    dir: &str,
    session_id: &str,
    seq: i64,
    payload: &Value,
) -> Result<usize, String> {
    let conn = db_conn(app)?;
    project_turn_item_conn(&conn, dir, session_id, seq, payload)
}

/// Best-effort live hook for `record_chat_turn`.
pub fn project_chat_turn(app: &AppHandle, dir: &str, session_id: &str, seq: i64, payload: &Value) {
    if let Err(e) = project_turn_item(app, dir, session_id, seq, payload) {
        tracing::warn!("project chat turn {session_id}:{seq}: {e}");
    }
}

/// Replace the projected status/payload of a turn's tool rows after the real
/// results exist.
///
/// The initial projection happens when the assistant row is recorded, before
/// the tools run, so it can only carry a provisional status. The Runs tab reads
/// `harness_turn_items`, not `agent_events`; without this update it would keep
/// showing the provisional value (the old code wrote `ok`, which made a failed
/// Code Mode run look successful).
pub fn update_turn_tool_statuses(app: &AppHandle, session_id: &str, seq: i64, tools: &[Value]) {
    let Ok(conn) = db_conn(app) else {
        return;
    };
    for (index, tool) in tools.iter().enumerate() {
        let status = tool.get("status").and_then(Value::as_str);
        let _ = conn.execute(
            "UPDATE harness_turn_items
             SET status = ?4, payload_json = ?5
             WHERE run_id = ?1 AND seq = ?2 AND id = ?3",
            params![
                session_id,
                seq,
                format!("{session_id}:{seq}:tool:{index}"),
                status,
                tool.to_string()
            ],
        );
    }
}

/// Re-derive a run's usage from its recorded turns.
///
/// The first-projection rule prevents new double counting, but rows written
/// before it existed were never counted at all (a tool-only assistant turn
/// projects no message row). Backfill replays every turn, so it can repair
/// those totals from the event log. The update *sets* the sum instead of
/// adding to it, so replaying the same log any number of times converges on
/// the same value. A session whose turns report no usage is left untouched:
/// missing usage is not a confirmed zero.
fn reconcile_usage_conn(
    conn: &rusqlite::Connection,
    usage_by_session: &HashMap<String, HashMap<i64, Option<u64>>>,
) -> Result<(), String> {
    for (session_id, turns) in usage_by_session {
        let mut total = 0u64;
        let mut known = false;
        for usage in turns.values().flatten() {
            total = total.saturating_add(*usage);
            known = true;
        }
        if !known {
            continue;
        }
        conn.execute(
            "UPDATE harness_runs SET tokens_used = ?2
             WHERE id = ?1 AND tokens_used != ?2",
            params![session_id, total.min(i64::MAX as u64) as i64],
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Snapshot of live session ids. The lock is released before the caller
/// touches a database, so SESSIONS is never held across DB work.
fn live_session_ids() -> HashSet<String> {
    crate::agent::harness::SESSIONS
        .lock()
        .values()
        .filter(|state| state.ended_at_ms.is_none() && state.status == "running")
        .map(|state| state.session_id.clone())
        .collect()
}

fn backfill_dir(app: &AppHandle, dir: &str) -> Result<BackfillReport, String> {
    let project = crate::db::get_db_connection(app, dir)?;
    let global = db_conn(app)?;
    let mut report = BackfillReport::default();
    let deleted_threads = crate::agent::thread_cleanup::tombstoned_set(&global)?;
    // Liveness is snapshotted before the scan. A live run can finish while
    // backfill reads its events, so the usage reconcile below re-checks after
    // and treats a session live in either snapshot as live.
    let live_before = live_session_ids();

    let mut metas: HashMap<String, Value> = HashMap::new();
    {
        let mut stmt = project
            .prepare(
                "SELECT session_id, payload FROM agent_events
                 WHERE kind = 'session.meta' ORDER BY rowid ASC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|e| e.to_string())?;
        for row in rows {
            let row = row.map_err(|e| e.to_string())?;
            if let Ok(value) = serde_json::from_str::<Value>(&row.1) {
                metas.insert(row.0, value); // last meta wins
            }
        }
    }
    let mut deleted_sessions = HashSet::new();
    for (session_id, meta) in metas {
        let seed = run_seed_from_value(dir, &session_id, &meta, live_before.contains(&session_id));
        if deleted_threads.contains(&seed.thread_id) || deleted_threads.contains(&session_id) {
            // A deletion interrupted before the project rows were removed must
            // not be projected back into the Runs tab on the next launch.
            deleted_sessions.insert(session_id);
            continue;
        }
        upsert_run(&global, &seed)?;
        report.runs += 1;
    }

    // Stream the turns: a project can hold thousands of chat payloads, and
    // only the usage per turn has to survive projection. A row that cannot be
    // read fails the backfill instead of being silently skipped, and a corrupt
    // payload marks its session unreadable so reconciliation never lowers a
    // known total from a partial log.
    let mut usage_by_session: HashMap<String, HashMap<i64, Option<u64>>> = HashMap::new();
    let mut unreadable_sessions: HashSet<String> = HashSet::new();
    {
        let mut stmt = project
            .prepare(
                "SELECT session_id, seq, payload FROM agent_events
                 WHERE kind = 'chat.turn' ORDER BY rowid ASC",
            )
            .map_err(|e| e.to_string())?;
        let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
        while let Some(row) = rows.next().map_err(|e| e.to_string())? {
            let session_id: String = row.get(0).map_err(|e| e.to_string())?;
            if deleted_sessions.contains(&session_id) || deleted_threads.contains(&session_id) {
                continue;
            }
            let seq: i64 = row.get(1).map_err(|e| e.to_string())?;
            let raw: String = row.get(2).map_err(|e| e.to_string())?;
            let payload = serde_json::from_str::<Value>(&raw)
                .ok()
                .filter(Value::is_object);
            let Some(payload) = payload else {
                unreadable_sessions.insert(session_id);
                continue;
            };
            usage_by_session
                .entry(session_id.clone())
                .or_default()
                .entry(seq)
                .or_insert_with(|| projection_tokens(&payload));
            report.items += project_turn_item_conn(&global, dir, &session_id, seq, &payload)?;
        }
    }
    let live_after = live_session_ids();
    usage_by_session.retain(|session_id, _| {
        !live_before.contains(session_id)
            && !live_after.contains(session_id)
            && !unreadable_sessions.contains(session_id)
    });
    reconcile_usage_conn(&global, &usage_by_session)?;
    Ok(report)
}

/// Backfill one project, or every known project when `dir` is omitted.
pub fn backfill_all(app: &AppHandle, dir: Option<String>) -> Result<BackfillReport, String> {
    let mut dirs: Vec<String> = Vec::new();
    if let Some(dir) = dir {
        dirs.push(dir);
    } else {
        for project in crate::projects::load_all() {
            if !dirs.contains(&project.path) {
                dirs.push(project.path);
            }
        }
        let live_dirs: Vec<String> = {
            let sessions = crate::agent::harness::SESSIONS.lock();
            sessions
                .values()
                .map(|session| session.dir.clone())
                .collect()
        };
        for dir in live_dirs {
            if !dirs.contains(&dir) {
                dirs.push(dir);
            }
        }
    }
    let mut report = BackfillReport::default();
    for dir in dirs {
        match backfill_dir(app, &dir) {
            Ok(next) => {
                report.projects += 1;
                report.runs += next.runs;
                report.items += next.items;
            }
            Err(e) => tracing::warn!("backfill runs for {dir}: {e}"),
        }
    }
    Ok(report)
}

fn runs_for_thread(app: &AppHandle, dir: &str, thread_id: &str) -> Result<Vec<DurableRun>, String> {
    let conn = db_conn(app)?;
    let sql = format!(
        "SELECT {RUN_COLUMNS} FROM harness_runs
         WHERE thread_id = ?1 AND project_dir = ?2 ORDER BY started_at_ms DESC"
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![thread_id, dir], row_run)
        .map_err(|e| e.to_string())?;
    let mut runs = rows
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    drop(stmt);
    drop(conn);
    let project = crate::db::get_db_connection(app, dir)?;
    for run in &mut runs {
        // A damaged checkpoint blocks recovery of its own run, but must
        // not hide other runs or the original transcript in Review.
        match super::ledger_journal::latest(&project, &run.id) {
            Ok(Some(ledger)) => run.execution_ledger = Some(ledger.projection()),
            Ok(None) => {}
            Err(error) => tracing::warn!("Run {} ledger unavailable: {error}", run.id),
        }
    }
    Ok(runs)
}

fn payload_call_id(payload_json: &str) -> Option<String> {
    serde_json::from_str::<Value>(payload_json)
        .ok()
        .and_then(|value| {
            value
                .get("call_id")
                .and_then(|id| id.as_str())
                .map(str::to_string)
        })
}

/// Rows projected before the call/result dedupe still hold two tool items for
/// one call. Collapse them on read, keeping the later row (the one that carries
/// the output) without rewriting history.
fn dedupe_tool_items(rows: Vec<TurnItem>) -> Vec<TurnItem> {
    let mut positions: HashMap<String, usize> = HashMap::new();
    let mut deduped: Vec<TurnItem> = Vec::with_capacity(rows.len());
    for item in rows {
        if item.item_type == "tool" {
            if let Some(call_id) = payload_call_id(&item.payload_json) {
                // Scope by turn: some providers reuse `call-0` in every turn,
                // and those are different calls.
                let key = format!("{}:{}", item.seq, call_id);
                if let Some(position) = positions.get(&key).copied() {
                    deduped[position] = item;
                    continue;
                }
                positions.insert(key, deduped.len());
            }
        }
        deduped.push(item);
    }
    deduped
}

fn items_for_run(app: &AppHandle, run_id: &str) -> Result<Vec<TurnItem>, String> {
    let conn = db_conn(app)?;
    let mut stmt = conn
        .prepare(
            "SELECT id, run_id, thread_id, project_dir, seq, item_type, role, text,
                    tool_name, status, payload_json, created_at_ms
             FROM harness_turn_items WHERE run_id = ?1
             ORDER BY seq ASC,
                      CASE item_type WHEN 'message' THEN 0 ELSE 1 END,
                      id ASC",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![run_id], |row| {
            Ok(TurnItem {
                id: row.get(0)?,
                run_id: row.get(1)?,
                thread_id: row.get(2)?,
                project_dir: row.get(3)?,
                seq: row.get(4)?,
                item_type: row.get(5)?,
                role: row.get(6)?,
                text: row.get(7)?,
                tool_name: row.get(8)?,
                status: row.get(9)?,
                payload_json: row.get(10)?,
                created_at_ms: row.get(11)?,
            })
        })
        .map_err(|e| e.to_string())?;
    let rows = rows
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    Ok(dedupe_tool_items(rows))
}

#[tauri::command]
pub async fn harness_thread_runs(
    app_handle: AppHandle,
    thread_id: String,
    dir: String,
) -> Result<Vec<DurableRun>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        backfill_dir(&app_handle, &dir)?;
        runs_for_thread(&app_handle, &dir, &thread_id)
    })
    .await
    .map_err(|e| format!("harness_thread_runs join failed: {e}"))?
}

#[tauri::command]
pub async fn harness_run_items(
    app_handle: AppHandle,
    run_id: String,
) -> Result<Vec<TurnItem>, String> {
    tauri::async_runtime::spawn_blocking(move || items_for_run(&app_handle, &run_id))
        .await
        .map_err(|e| format!("harness_run_items join failed: {e}"))?
}

#[tauri::command]
pub async fn harness_runs_backfill(
    app_handle: AppHandle,
    dir: Option<String>,
) -> Result<BackfillReport, String> {
    tauri::async_runtime::spawn_blocking(move || backfill_all(&app_handle, dir))
        .await
        .map_err(|e| format!("harness_runs_backfill join failed: {e}"))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chat_turn_projects_one_message_and_one_item_per_tool() {
        let payload = serde_json::json!({
            "role": "assistant",
            "content": "done",
            "parts": {
                "text": "done",
                "tools": [
                    { "name": "read_file", "status": "ok" },
                    { "name": "apply_patch", "status": "ok" }
                ]
            },
            "usage": { "total_tokens": 42 },
            "ts": 1000
        });
        let items = turn_items_from_payload("run-1", 7, &payload);
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].item_type, "message");
        assert_eq!(items[0].role.as_deref(), Some("assistant"));
        assert_eq!(items[0].text, "done");
        assert_eq!(items[1].tool_name.as_deref(), Some("read_file"));
        assert_eq!(items[2].id, "run-1:7:tool:1");
        assert_eq!(projection_tokens(&payload), Some(42));
    }

    #[test]
    fn call_and_result_events_project_one_tool_item() {
        let payload = serde_json::json!({
            "role": "assistant",
            "content": "",
            "parts": {
                "events": [
                    {
                        "kind": "tool",
                        "name": "run_command",
                        "call_id": "turn-1-call-0",
                        "status": "running"
                    },
                    {
                        "kind": "tool",
                        "name": "run_command",
                        "call_id": "turn-1-call-0",
                        "status": "ok",
                        "output": "hello"
                    }
                ]
            }
        });
        let items = turn_items_from_payload("run-1", 3, &payload);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].item_type, "tool");
        assert_eq!(items[0].text, "run_command");
        assert!(items[0].payload_json.contains("hello"));
        assert_eq!(items[0].status.as_deref(), Some("ok"));
    }

    #[test]
    fn projected_tool_payload_carries_only_the_bounded_output_text() {
        // The full text lives in the spill file; the durable projection only
        // ever sees the bounded text with its marker, so `payload_json`
        // carries the marker and never the spilled body.
        let bounded = format!(
            "{}\n[showing first 12 of 9999 chars; full output saved to \
             /proj/.haru/tool-output/tool_x_run_command.txt]",
            "a".repeat(12)
        );
        let payload = serde_json::json!({
            "role": "assistant",
            "content": "",
            "parts": {
                "events": [
                    {
                        "kind": "tool",
                        "name": "run_command",
                        "call_id": "turn-1-call-0",
                        "status": "ok",
                        "output": bounded
                    }
                ]
            }
        });
        let items = turn_items_from_payload("run-1", 3, &payload);
        assert_eq!(items.len(), 1);
        assert!(items[0]
            .payload_json
            .contains("[showing first 12 of 9999 chars; full output saved to"));
        assert!(!items[0].payload_json.contains("SECRET_TAIL"));
    }

    #[test]
    fn usage_without_total_falls_back_to_prompt_plus_completion() {
        let payload = serde_json::json!({
            "usage": { "prompt_tokens": 7, "completion_tokens": 3 }
        });
        assert_eq!(projection_tokens(&payload), Some(10));
        // One half is not a total: missing usage stays unavailable, not zero.
        let partial = serde_json::json!({ "usage": { "prompt_tokens": 7 } });
        assert_eq!(projection_tokens(&partial), None);
    }

    #[test]
    fn a_stale_running_meta_becomes_interrupted() {
        assert_eq!(effective_status("running", None, false), "interrupted");
        assert_eq!(effective_status("running", None, true), "running");
        assert_eq!(effective_status("completed", Some(1), false), "completed");
    }

    #[test]
    fn user_turn_has_no_tool_items() {
        let payload = serde_json::json!({
            "role": "user",
            "content": "fix it",
            "parts": {},
            "usage": {},
            "ts": 5
        });
        let items = turn_items_from_payload("run-2", 1, &payload);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].text, "fix it");
        assert_eq!(projection_tokens(&payload), None);
    }

    // --- SQLite projection tests -------------------------------------------

    fn test_conn() -> rusqlite::Connection {
        let conn = rusqlite::Connection::open_in_memory().expect("in-memory sqlite");
        ensure_schema(&conn).expect("runs schema");
        conn
    }

    fn seed_run(conn: &rusqlite::Connection, id: &str) {
        upsert_run(
            conn,
            &RunSeed {
                id: id.to_string(),
                thread_id: id.to_string(),
                project_dir: "/project".to_string(),
                worktree: None,
                worktree_branch: None,
                status: "running".to_string(),
                mode: None,
                intent: "test".to_string(),
                summary: None,
                error: None,
                started_at_ms: 1,
                ended_at_ms: None,
                turns_used: 0,
                updated_at_ms: 1,
            },
        )
        .expect("seed run");
    }

    fn run_totals(conn: &rusqlite::Connection, id: &str) -> (u64, u32) {
        conn.query_row(
            "SELECT tokens_used, item_count FROM harness_runs WHERE id = ?1",
            params![id],
            |row| Ok((row.get::<_, i64>(0)? as u64, row.get::<_, i64>(1)? as u32)),
        )
        .expect("run totals")
    }

    #[test]
    fn tool_only_turn_counts_usage_once() {
        let conn = test_conn();
        seed_run(&conn, "run-1");
        let payload = serde_json::json!({
            "role": "assistant",
            "content": "",
            "parts": { "tools": [{ "name": "read_file", "status": "ok" }] },
            "usage": { "total_tokens": 42 },
            "ts": 10
        });
        // No message row is projected, but the usage still belongs to the turn.
        assert_eq!(
            project_turn_item_conn(&conn, "/project", "run-1", 1, &payload).unwrap(),
            1
        );
        assert_eq!(run_totals(&conn, "run-1"), (42, 1));
        // Backfill replays every turn; a replay must not count it again.
        assert_eq!(
            project_turn_item_conn(&conn, "/project", "run-1", 1, &payload).unwrap(),
            0
        );
        assert_eq!(run_totals(&conn, "run-1"), (42, 1));
    }

    #[test]
    fn text_turn_counts_usage_once() {
        let conn = test_conn();
        seed_run(&conn, "run-1");
        let payload = serde_json::json!({
            "role": "assistant",
            "content": "done",
            "parts": { "text": "done" },
            "usage": { "total_tokens": 30 },
            "ts": 11
        });
        assert_eq!(
            project_turn_item_conn(&conn, "/project", "run-1", 1, &payload).unwrap(),
            1
        );
        assert_eq!(run_totals(&conn, "run-1"), (30, 1));
        assert_eq!(
            project_turn_item_conn(&conn, "/project", "run-1", 1, &payload).unwrap(),
            0
        );
        assert_eq!(run_totals(&conn, "run-1"), (30, 1));
    }

    #[test]
    fn usage_accumulates_across_turns() {
        let conn = test_conn();
        seed_run(&conn, "run-1");
        let tool_turn = serde_json::json!({
            "role": "assistant",
            "content": "",
            "parts": { "tools": [{ "name": "read_file" }] },
            "usage": { "total_tokens": 10 }
        });
        let text_turn = serde_json::json!({
            "role": "assistant",
            "content": "done",
            "parts": {},
            "usage": { "total_tokens": 5 }
        });
        project_turn_item_conn(&conn, "/project", "run-1", 1, &tool_turn).unwrap();
        project_turn_item_conn(&conn, "/project", "run-1", 2, &text_turn).unwrap();
        assert_eq!(run_totals(&conn, "run-1").0, 15);
    }

    #[test]
    fn failed_turn_with_no_items_counts_usage_once() {
        let conn = test_conn();
        seed_run(&conn, "run-1");
        let payload = serde_json::json!({
            "role": "assistant",
            "content": "",
            "parts": {},
            "usage": { "total_tokens": 7 },
            "ts": 12
        });
        // The anchor row is the only durable trace of an empty turn.
        assert_eq!(
            project_turn_item_conn(&conn, "/project", "run-1", 1, &payload).unwrap(),
            1
        );
        assert_eq!(run_totals(&conn, "run-1"), (7, 1));
        assert_eq!(
            project_turn_item_conn(&conn, "/project", "run-1", 1, &payload).unwrap(),
            0
        );
        assert_eq!(run_totals(&conn, "run-1"), (7, 1));
    }

    #[test]
    fn unavailable_usage_does_not_write_a_zero() {
        let conn = test_conn();
        seed_run(&conn, "run-1");
        conn.execute(
            "UPDATE harness_runs SET tokens_used = 5 WHERE id = 'run-1'",
            [],
        )
        .unwrap();
        let payload = serde_json::json!({
            "role": "assistant",
            "content": "no usage reported",
            "parts": {},
            "usage": {},
            "ts": 13
        });
        assert_eq!(
            project_turn_item_conn(&conn, "/project", "run-1", 1, &payload).unwrap(),
            1
        );
        assert_eq!(run_totals(&conn, "run-1").0, 5);
    }

    #[test]
    fn a_turn_replayed_with_more_rows_still_counts_usage_once() {
        let conn = test_conn();
        seed_run(&conn, "run-1");
        let first = serde_json::json!({
            "role": "assistant",
            "content": "done",
            "parts": { "text": "done" },
            "usage": { "total_tokens": 12 }
        });
        let revised = serde_json::json!({
            "role": "assistant",
            "content": "done",
            "parts": {
                "text": "done",
                "tools": [{ "name": "read_file", "status": "ok" }]
            },
            "usage": { "total_tokens": 12 }
        });
        project_turn_item_conn(&conn, "/project", "run-1", 1, &first).unwrap();
        // The tool row is new, but the turn already counted its usage.
        assert_eq!(
            project_turn_item_conn(&conn, "/project", "run-1", 1, &revised).unwrap(),
            1
        );
        assert_eq!(run_totals(&conn, "run-1").0, 12);
    }

    #[test]
    fn late_turn_cannot_seed_a_deleted_run() {
        let conn = test_conn();
        crate::agent::thread_cleanup::tombstone_thread(&conn, "deleted", &[]).unwrap();
        let turn = serde_json::json!({"role":"assistant","usage":{"total_tokens":8}});
        assert_eq!(
            project_turn_item_conn(&conn, "/p", "deleted", 1, &turn).unwrap(),
            0
        );
        let runs: i64 = conn
            .query_row("SELECT count(*) FROM harness_runs", [], |row| row.get(0))
            .unwrap();
        assert_eq!(runs, 0);
    }

    #[test]
    fn backfill_reconcile_repairs_legacy_usage_without_double_counting() {
        let conn = test_conn();
        seed_run(&conn, "run-1");
        // Legacy state: the tool-only turn has rows but its usage was dropped
        // because no message row was ever inserted.
        let without_usage = serde_json::json!({
            "role": "assistant",
            "content": "",
            "parts": { "tools": [{ "name": "read_file", "status": "ok" }] },
            "usage": {},
            "ts": 14
        });
        project_turn_item_conn(&conn, "/project", "run-1", 1, &without_usage).unwrap();
        assert_eq!(run_totals(&conn, "run-1").0, 0);

        let usage = HashMap::from([(
            "run-1".to_string(),
            HashMap::from([(1_i64, Some(40_u64)), (2, Some(2)), (3, None)]),
        )]);
        reconcile_usage_conn(&conn, &usage).unwrap();
        assert_eq!(run_totals(&conn, "run-1").0, 42);
        // Replaying the same log converges on the same total.
        reconcile_usage_conn(&conn, &usage).unwrap();
        assert_eq!(run_totals(&conn, "run-1").0, 42);

        // The same turn projected again with its usage present must not add
        // it on top of the reconciled total.
        let with_usage = serde_json::json!({
            "role": "assistant",
            "content": "",
            "parts": { "tools": [{ "name": "read_file", "status": "ok" }] },
            "usage": { "total_tokens": 40 },
            "ts": 14
        });
        project_turn_item_conn(&conn, "/project", "run-1", 1, &with_usage).unwrap();
        assert_eq!(run_totals(&conn, "run-1").0, 42);
    }

    #[test]
    fn reconcile_leaves_usage_alone_when_no_turn_reports_it() {
        let conn = test_conn();
        seed_run(&conn, "run-1");
        conn.execute(
            "UPDATE harness_runs SET tokens_used = 9 WHERE id = 'run-1'",
            [],
        )
        .unwrap();
        let usage = HashMap::from([("run-1".to_string(), HashMap::from([(1_i64, None)]))]);
        reconcile_usage_conn(&conn, &usage).unwrap();
        assert_eq!(run_totals(&conn, "run-1").0, 9);
    }

    /// Optional replay against a real recorded project database.
    ///
    /// Run with `HARU_REPLAY_DB=<haru.db>` (a project directory is accepted
    /// too). It opens the database read-only, projects only its `chat.turn`
    /// events into a fresh in-memory runs schema twice, and checks that each
    /// run's total equals the usage recorded in those events and is unchanged
    /// by the replay. Nothing from the database is printed.
    #[test]
    #[ignore = "reads a recorded project database from HARU_REPLAY_DB"]
    fn replay_recorded_usage_twice() {
        let path = std::env::var("HARU_REPLAY_DB").expect("set HARU_REPLAY_DB to a project DB");
        let mut db_path = std::path::PathBuf::from(path.trim());
        assert!(!db_path.as_os_str().is_empty());
        if db_path.is_dir() {
            db_path = db_path.join("haru.db");
        }
        let source = rusqlite::Connection::open_with_flags(
            &db_path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .expect("open HARU_REPLAY_DB read-only");
        let dir = db_path
            .parent()
            .and_then(|parent| parent.to_str())
            .unwrap_or_default()
            .to_string();

        // Both passes and the oracle must see the same snapshot, even if
        // the desktop is still appending events. Stream one payload at a time.
        let source = source.unchecked_transaction().unwrap();

        // Independent oracle: don't use the production parser to test itself.
        let expected = source
            .prepare(
                "WITH first_turns AS (
                   SELECT session_id, payload, row_number() OVER (
                     PARTITION BY session_id, seq ORDER BY rowid
                   ) AS occurrence FROM agent_events WHERE kind = 'chat.turn'
                 )
                 SELECT session_id, sum(coalesce(json_extract(payload,'$.usage.total_tokens'),
                     json_extract(payload,'$.usage.prompt_tokens') +
                     json_extract(payload,'$.usage.completion_tokens'))) AS tokens
                 FROM first_turns WHERE occurrence = 1
                 GROUP BY session_id HAVING tokens IS NOT NULL",
            )
            .unwrap()
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, u64>(1)?))
            })
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        assert!(
            !expected.is_empty(),
            "no recorded usage to check in HARU_REPLAY_DB"
        );

        let global = test_conn();
        let project = |global: &rusqlite::Connection| -> usize {
            let mut added = 0usize;
            let mut stmt = source
                .prepare(
                    "SELECT session_id, seq, payload FROM agent_events
                 WHERE kind = 'chat.turn' ORDER BY rowid ASC",
                )
                .unwrap();
            let mut rows = stmt.query([]).unwrap();
            while let Some(row) = rows.next().unwrap() {
                let session_id: String = row.get(0).unwrap();
                let seq: i64 = row.get(1).unwrap();
                let payload =
                    serde_json::from_str(row.get_ref(2).unwrap().as_str().unwrap()).unwrap();
                added += project_turn_item_conn(global, &dir, &session_id, seq, &payload)
                    .expect("project recorded turn");
            }
            added
        };

        assert!(
            project(&global) > 0,
            "nothing projected from HARU_REPLAY_DB"
        );
        for (run_id, expected_tokens) in &expected {
            assert_eq!(run_totals(&global, run_id).0, *expected_tokens);
        }

        // Replaying the same recorded events must add no rows and no usage.
        assert_eq!(project(&global), 0);
        for (run_id, expected_tokens) in &expected {
            assert_eq!(run_totals(&global, run_id).0, *expected_tokens);
            if run_id.starts_with("d3c1dd91") || run_id.starts_with("8c0ed0a0") {
                eprintln!("{}: {expected_tokens} tokens on both passes", &run_id[..8]);
            }
        }
    }
}
