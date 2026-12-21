//! Bounded audit trail for connector calls. Rows never contain secret values
//! or full request payloads — only the connector id, action, status, a short
//! redacted detail and timing.

use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};

/// Hard retention bound: older rows are pruned after every recorded call.
pub const AUDIT_MAX_ROWS: usize = 1000;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ConnectorCallLog {
    pub id: String,
    pub connector_id: String,
    pub action: String,
    pub status: String,
    pub detail: String,
    pub duration_ms: i64,
    pub created_at_ms: i64,
    /// Convenience flags for the Settings audit list.
    pub ok: bool,
    pub success: bool,
    pub error: Option<String>,
    pub result_preview: Option<String>,
    pub latency_ms: i64,
}

pub fn ensure_audit_schema(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS connector_calls (
           id TEXT PRIMARY KEY,
           connector_id TEXT NOT NULL,
           action TEXT NOT NULL,
           status TEXT NOT NULL,
           detail TEXT NOT NULL DEFAULT '',
           duration_ms INTEGER NOT NULL DEFAULT 0,
           created_at_ms INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS idx_connector_calls_connector
           ON connector_calls(connector_id, created_at_ms DESC);
         CREATE INDEX IF NOT EXISTS idx_connector_calls_created
           ON connector_calls(created_at_ms DESC);",
    )
    .map_err(|e| format!("Could not prepare connector audit table: {e}"))
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// Keep only the newest `max_rows` audit rows (global bound).
pub fn prune_audit(conn: &Connection, max_rows: usize) -> Result<usize, String> {
    let deleted = conn
        .execute(
            "DELETE FROM connector_calls WHERE id NOT IN (
               SELECT id FROM connector_calls
               ORDER BY created_at_ms DESC, rowid DESC
               LIMIT ?1
             )",
            params![max_rows as i64],
        )
        .map_err(|e| format!("Could not prune connector audit rows: {e}"))?;
    Ok(deleted)
}

/// Insert one audit row and enforce the bounded retention window.
pub fn record_call(
    conn: &Connection,
    connector_id: &str,
    action: &str,
    status: &str,
    detail: &str,
    duration_ms: i64,
) -> Result<(), String> {
    let id = format!("call-{}", uuid::Uuid::new_v4());
    let created_at_ms = now_ms();
    conn.execute(
        "INSERT INTO connector_calls
           (id, connector_id, action, status, detail, duration_ms, created_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            id,
            connector_id,
            action,
            status,
            detail,
            duration_ms.max(0),
            created_at_ms
        ],
    )
    .map_err(|e| format!("Could not record connector audit row: {e}"))?;
    prune_audit(conn, AUDIT_MAX_ROWS)?;
    Ok(())
}

fn row_to_log(row: &rusqlite::Row<'_>) -> rusqlite::Result<ConnectorCallLog> {
    let id: String = row.get(0)?;
    let connector_id: String = row.get(1)?;
    let action: String = row.get(2)?;
    let status: String = row.get(3)?;
    let detail: String = row.get(4)?;
    let duration_ms: i64 = row.get(5)?;
    let created_at_ms: i64 = row.get(6)?;
    let ok = status.eq_ignore_ascii_case("ok") || status.eq_ignore_ascii_case("success");
    Ok(ConnectorCallLog {
        id,
        connector_id,
        action,
        status,
        detail: detail.clone(),
        duration_ms,
        created_at_ms,
        ok,
        success: ok,
        error: if ok { None } else { Some(detail.clone()) },
        result_preview: if ok { Some(detail) } else { None },
        latency_ms: duration_ms,
    })
}

/// List audit rows newest-first, optionally scoped to one connector.
pub fn list_audit(
    conn: &Connection,
    connector_id: Option<&str>,
    limit: Option<usize>,
) -> Result<Vec<ConnectorCallLog>, String> {
    let limit = limit.unwrap_or(50).clamp(1, 500) as i64;
    let mut out = Vec::new();
    if let Some(connector_id) = connector_id.map(str::trim).filter(|id| !id.is_empty()) {
        let mut stmt = conn
            .prepare(
                "SELECT id, connector_id, action, status, detail, duration_ms, created_at_ms
                 FROM connector_calls
                 WHERE connector_id = ?1
                 ORDER BY created_at_ms DESC, rowid DESC
                 LIMIT ?2",
            )
            .map_err(|e| format!("Could not read connector audit rows: {e}"))?;
        let rows = stmt
            .query_map(params![connector_id, limit], row_to_log)
            .map_err(|e| format!("Could not read connector audit rows: {e}"))?;
        for row in rows {
            out.push(row.map_err(|e| format!("Could not read connector audit rows: {e}"))?);
        }
    } else {
        let mut stmt = conn
            .prepare(
                "SELECT id, connector_id, action, status, detail, duration_ms, created_at_ms
                 FROM connector_calls
                 ORDER BY created_at_ms DESC, rowid DESC
                 LIMIT ?1",
            )
            .map_err(|e| format!("Could not read connector audit rows: {e}"))?;
        let rows = stmt
            .query_map(params![limit], row_to_log)
            .map_err(|e| format!("Could not read connector audit rows: {e}"))?;
        for row in rows {
            out.push(row.map_err(|e| format!("Could not read connector audit rows: {e}"))?);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mem() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        ensure_audit_schema(&conn).unwrap();
        conn
    }

    #[test]
    fn pruning_keeps_only_the_newest_rows() {
        let conn = mem();
        for index in 0..12 {
            let connector = if index % 2 == 0 { "conn-a" } else { "conn-b" };
            record_call(
                &conn,
                connector,
                "get",
                if index % 3 == 0 { "error" } else { "ok" },
                &format!("call-{index}"),
                index,
            )
            .unwrap();
        }
        let deleted = prune_audit(&conn, 5).unwrap();
        assert_eq!(deleted, 7);
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM connector_calls", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 5);
        let rows = list_audit(&conn, None, Some(10)).unwrap();
        assert_eq!(rows.len(), 5);
        assert_eq!(rows[0].detail, "call-11");
        assert_eq!(rows[4].detail, "call-7");
    }

    #[test]
    fn audit_list_filters_by_connector_and_derives_ok_fields() {
        let conn = mem();
        record_call(&conn, "conn-a", "list_issues", "ok", "status 200", 12).unwrap();
        record_call(
            &conn,
            "conn-a",
            "create_issue",
            "error",
            "HTTP 422: bad",
            30,
        )
        .unwrap();
        record_call(&conn, "conn-b", "post", "ok", "status 204", 5).unwrap();

        let all = list_audit(&conn, None, None).unwrap();
        assert_eq!(all.len(), 3);
        let a = list_audit(&conn, Some("conn-a"), Some(1)).unwrap();
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].action, "create_issue");
        assert!(!a[0].ok);
        assert_eq!(a[0].error.as_deref(), Some("HTTP 422: bad"));
        assert_eq!(a[0].latency_ms, 30);

        let ok_rows = list_audit(&conn, Some("conn-b"), None).unwrap();
        assert!(ok_rows[0].ok);
        assert!(ok_rows[0].success);
        assert!(ok_rows[0].error.is_none());
        assert_eq!(ok_rows[0].result_preview.as_deref(), Some("status 204"));
    }
}
