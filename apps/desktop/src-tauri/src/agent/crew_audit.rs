//! Per-crew audit trail for Aleph Crew members.
//!
//! Every Crew tool decision (allowed, blocked, approval required), Crew run
//! lifecycle event, task cancellation/retry and memory write lands in the
//! global `crew_audit_log` table. The table is additive and created lazily, so
//! older databases keep working. Non-Crew sessions never write here: callers
//! only reach this module through a registered Crew session or an explicit
//! Crew command.

use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tauri::AppHandle;

pub const CREW_AUDIT_DECISIONS: &[&str] = &["allowed", "blocked", "approval_required"];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CrewAuditEntry {
    pub id: String,
    pub bot_id: String,
    pub session_id: Option<String>,
    pub thread_id: Option<String>,
    pub action: String,
    pub tool: Option<String>,
    pub decision: String,
    pub reason: Option<String>,
    pub args_digest: Option<String>,
    pub created_at_ms: i64,
}

const AUDIT_COLUMNS: &str =
    "id, bot_id, session_id, thread_id, action, tool, decision, reason, args_digest, created_at_ms";

fn db_conn(app: &AppHandle) -> Result<crate::db::DbPooledConn, String> {
    let conn = crate::db::get_global_db_connection(app)?;
    ensure_crew_audit_schema(&conn)?;
    Ok(conn)
}

pub(crate) fn ensure_crew_audit_schema(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS crew_audit_log (
           id TEXT PRIMARY KEY,
           bot_id TEXT NOT NULL,
           session_id TEXT,
           thread_id TEXT,
           action TEXT NOT NULL,
           tool TEXT,
           decision TEXT NOT NULL,
           reason TEXT,
           args_digest TEXT,
           created_at_ms INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS idx_crew_audit_bot
           ON crew_audit_log(bot_id, created_at_ms DESC);
         CREATE INDEX IF NOT EXISTS idx_crew_audit_session
           ON crew_audit_log(session_id);",
    )
    .map_err(|e| e.to_string())
}

fn row_to_entry(row: &Row<'_>) -> rusqlite::Result<CrewAuditEntry> {
    Ok(CrewAuditEntry {
        id: row.get(0)?,
        bot_id: row.get(1)?,
        session_id: row.get(2)?,
        thread_id: row.get(3)?,
        action: row.get(4)?,
        tool: row.get(5)?,
        decision: row.get(6)?,
        reason: row.get(7)?,
        args_digest: row.get(8)?,
        created_at_ms: row.get(9)?,
    })
}

fn new_audit_id() -> String {
    format!("audit-{}", uuid::Uuid::new_v4())
}

/// Short, stable digest of a tool call's arguments, used for audit correlation
/// without storing potentially secret argument values.
pub fn crew_args_digest(args: &serde_json::Value) -> String {
    let canonical = serde_json::to_string(args).unwrap_or_else(|_| "null".to_string());
    let digest = Sha256::digest(canonical.as_bytes());
    hex::encode(&digest[..16])
}

fn normalize_decision(decision: &str) -> String {
    let normalized = decision.trim().to_ascii_lowercase();
    if CREW_AUDIT_DECISIONS.contains(&normalized.as_str()) {
        normalized
    } else {
        "blocked".to_string()
    }
}

fn record_crew_audit_conn_inner(
    conn: &Connection,
    bot_id: &str,
    session_id: Option<&str>,
    thread_id: Option<&str>,
    action: &str,
    tool: Option<&str>,
    decision: &str,
    reason: Option<&str>,
    args_digest: Option<&str>,
    now_ms: i64,
) -> Result<CrewAuditEntry, String> {
    let bot_id = bot_id.trim();
    if bot_id.is_empty() {
        return Err("Crew audit entries need a bot_id.".to_string());
    }
    let action = action.trim();
    if action.is_empty() {
        return Err("Crew audit entries need an action.".to_string());
    }
    ensure_crew_audit_schema(conn)?;
    let entry = CrewAuditEntry {
        id: new_audit_id(),
        bot_id: bot_id.to_string(),
        session_id: session_id
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string),
        thread_id: thread_id
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string),
        action: action.to_string(),
        tool: tool
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string),
        decision: normalize_decision(decision),
        reason: reason
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(|value| value.chars().take(2000).collect::<String>()),
        args_digest: args_digest
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string),
        created_at_ms: now_ms,
    };
    conn.execute(
        "INSERT INTO crew_audit_log
           (id, bot_id, session_id, thread_id, action, tool, decision, reason, args_digest, created_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![
            &entry.id,
            &entry.bot_id,
            &entry.session_id,
            &entry.thread_id,
            &entry.action,
            &entry.tool,
            &entry.decision,
            &entry.reason,
            &entry.args_digest,
            entry.created_at_ms,
        ],
    )
    .map_err(|e| e.to_string())?;
    Ok(entry)
}

/// Record one audit row on an existing connection (used by tests and by
/// commands that already hold a pooled connection).
#[allow(clippy::too_many_arguments)]
pub fn record_crew_audit_entry_conn(
    conn: &Connection,
    bot_id: &str,
    session_id: Option<&str>,
    thread_id: Option<&str>,
    action: &str,
    tool: Option<&str>,
    decision: &str,
    reason: Option<&str>,
    args_digest: Option<&str>,
    now_ms: i64,
) -> Result<CrewAuditEntry, String> {
    record_crew_audit_conn_inner(
        conn,
        bot_id,
        session_id,
        thread_id,
        action,
        tool,
        decision,
        reason,
        args_digest,
        now_ms,
    )
}

/// Best-effort process-wide audit helper. Uses the registered app handle and
/// silently no-ops when no handle/DB is available, so a guard decision is
/// never allowed to fail open or crash because auditing was unavailable.
#[allow(clippy::too_many_arguments)]
pub fn record_crew_audit(
    bot_id: &str,
    session_id: Option<&str>,
    thread_id: Option<&str>,
    action: &str,
    tool: Option<&str>,
    decision: &str,
    reason: Option<&str>,
    args_digest: Option<&str>,
) {
    let bot_id = bot_id.trim();
    if bot_id.is_empty() {
        return;
    }
    let Some(app) = crate::agent::permission_store::app_handle() else {
        return;
    };
    let Ok(conn) = db_conn(app) else {
        return;
    };
    let _ = record_crew_audit_conn_inner(
        &conn,
        bot_id,
        session_id,
        thread_id,
        action,
        tool,
        decision,
        reason,
        args_digest,
        chrono::Utc::now().timestamp_millis(),
    );
}

fn list_crew_audit_conn(
    conn: &Connection,
    bot_id: Option<&str>,
    limit: usize,
) -> Result<Vec<CrewAuditEntry>, String> {
    ensure_crew_audit_schema(conn)?;
    let limit = limit.clamp(1, 500) as i64;
    let mut out = Vec::new();
    if let Some(bot_id) = bot_id.map(str::trim).filter(|value| !value.is_empty()) {
        let mut stmt = conn
            .prepare(&format!(
                "SELECT {AUDIT_COLUMNS} FROM crew_audit_log \
                 WHERE bot_id = ?1 ORDER BY created_at_ms DESC, rowid DESC LIMIT ?2"
            ))
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![bot_id, limit], row_to_entry)
            .map_err(|e| e.to_string())?;
        for row in rows {
            out.push(row.map_err(|e| e.to_string())?);
        }
    } else {
        let mut stmt = conn
            .prepare(&format!(
                "SELECT {AUDIT_COLUMNS} FROM crew_audit_log \
                 ORDER BY created_at_ms DESC, rowid DESC LIMIT ?1"
            ))
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![limit], row_to_entry)
            .map_err(|e| e.to_string())?;
        for row in rows {
            out.push(row.map_err(|e| e.to_string())?);
        }
    }
    Ok(out)
}

#[allow(dead_code)]
fn get_crew_audit_entry(conn: &Connection, id: &str) -> Result<Option<CrewAuditEntry>, String> {
    ensure_crew_audit_schema(conn)?;
    conn.query_row(
        &format!("SELECT {AUDIT_COLUMNS} FROM crew_audit_log WHERE id = ?1"),
        params![id],
        row_to_entry,
    )
    .optional()
    .map_err(|e| e.to_string())
}

/// Tauri command: list audit entries, optionally filtered to one Crew member.
#[tauri::command]
pub fn crew_audit_list(
    app_handle: AppHandle,
    bot_id: Option<String>,
    limit: Option<usize>,
) -> Result<Vec<CrewAuditEntry>, String> {
    let conn = db_conn(&app_handle)?;
    list_crew_audit_conn(&conn, bot_id.as_deref(), limit.unwrap_or(100))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conn() -> Connection {
        let conn = Connection::open_in_memory().expect("in-memory db");
        ensure_crew_audit_schema(&conn).expect("schema");
        conn
    }

    #[test]
    fn schema_is_additive_and_idempotent() {
        let conn = Connection::open_in_memory().expect("in-memory db");
        ensure_crew_audit_schema(&conn).expect("first");
        ensure_crew_audit_schema(&conn).expect("second");
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM crew_audit_log", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 0);
    }

    #[test]
    fn records_filters_and_limits_entries() {
        let conn = conn();
        let digest = crew_args_digest(&serde_json::json!({ "path": "src/a.rs" }));
        assert_eq!(digest.len(), 32);
        assert_eq!(
            digest,
            crew_args_digest(&serde_json::json!({ "path": "src/a.rs" }))
        );

        let first = record_crew_audit_conn_inner(
            &conn,
            "bot-a",
            Some("s1"),
            Some("t1"),
            "tool.call",
            Some("run_command"),
            "blocked",
            Some("safety floor"),
            Some(&digest),
            10,
        )
        .unwrap();
        assert_eq!(first.decision, "blocked");
        record_crew_audit_conn_inner(
            &conn,
            "bot-a",
            Some("s1"),
            None,
            "tool.call",
            Some("view_file"),
            "allowed",
            None,
            None,
            20,
        )
        .unwrap();
        record_crew_audit_conn_inner(
            &conn,
            "bot-b",
            None,
            None,
            "run.start",
            None,
            "approval_required",
            Some("needs approval"),
            None,
            30,
        )
        .unwrap();

        let all = list_crew_audit_conn(&conn, None, 10).unwrap();
        assert_eq!(all.len(), 3);
        assert_eq!(all[0].bot_id, "bot-b");
        assert_eq!(all[0].decision, "approval_required");
        assert_eq!(all[1].decision, "allowed");

        let only_a = list_crew_audit_conn(&conn, Some("bot-a"), 10).unwrap();
        assert_eq!(only_a.len(), 2);
        assert_eq!(only_a[0].decision, "allowed");
        assert_eq!(only_a[1].tool.as_deref(), Some("run_command"));
        assert_eq!(only_a[1].session_id.as_deref(), Some("s1"));
        assert_eq!(only_a[1].thread_id.as_deref(), Some("t1"));

        let limited = list_crew_audit_conn(&conn, Some("bot-a"), 1).unwrap();
        assert_eq!(limited.len(), 1);
        assert_eq!(limited[0].decision, "allowed");
    }

    #[test]
    fn unknown_decisions_fail_closed_to_blocked() {
        let conn = conn();
        let entry = record_crew_audit_conn_inner(
            &conn,
            "bot-a",
            None,
            None,
            "tool.call",
            Some("x"),
            "something-else",
            None,
            None,
            1,
        )
        .unwrap();
        assert_eq!(entry.decision, "blocked");
        assert!(record_crew_audit_conn_inner(
            &conn, "  ", None, None, "x", None, "allowed", None, None, 2
        )
        .is_err());
    }

    #[test]
    fn entry_lookup_roundtrips() {
        let conn = conn();
        let entry = record_crew_audit_conn_inner(
            &conn,
            "bot-a",
            Some("s"),
            None,
            "memory.remember",
            None,
            "allowed",
            Some("key"),
            None,
            5,
        )
        .unwrap();
        let stored = get_crew_audit_entry(&conn, &entry.id).unwrap().unwrap();
        assert_eq!(stored, entry);
        assert!(get_crew_audit_entry(&conn, "missing").unwrap().is_none());
    }
}
