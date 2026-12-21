//! Execution checkpoints use the existing project journal. The run index
//! and live subscribers receive only the compact projection.
use super::kernel::ledger::ExecutionLedger;
use rusqlite::{params, Connection, OptionalExtension};

const EVENT: &str = "session.execution_ledger";

pub(crate) fn open(
    app: &tauri::AppHandle,
    project: &str,
    session: &str,
    revision: i64,
    criteria: &[String],
) -> Result<ExecutionLedger, String> {
    let previous = {
        let conn = crate::db::get_db_connection(app, project)?;
        latest(&conn, session)?
    };
    if let Some(ledger) = previous {
        if !ledger.matches_revision(revision) {
            return Err(
                "Requirements changed since this run was suspended. Start a new run.".into(),
            );
        }
        return Ok(ledger);
    }
    let ledger = ExecutionLedger::for_requirements(revision, criteria, session)?;
    if !ledger.is_empty() {
        checkpoint(app, project, session, &ledger)?;
    }
    Ok(ledger)
}

pub(crate) fn latest(conn: &Connection, session: &str) -> Result<Option<ExecutionLedger>, String> {
    let payload: Option<String> = conn
        .query_row(
            "SELECT payload FROM agent_events WHERE session_id = ?1 AND kind = ?2
             ORDER BY seq DESC, id DESC LIMIT 1",
            params![session, EVENT],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    payload
        .map(|raw| {
            ExecutionLedger::from_json(&raw).map_err(|e| format!("Invalid execution ledger: {e}"))
        })
        .transpose()
}

fn append(conn: &Connection, session: &str, payload: &str) -> Result<bool, String> {
    // Allocate the sequence and compare the preceding snapshot under the
    // same SQLite writer lock. Retries with no change cost no journal rows.
    conn.execute(
        "INSERT INTO agent_events(session_id, seq, kind, payload, created_at)
         SELECT ?1, (SELECT coalesce(max(seq),0)+1 FROM agent_events WHERE session_id=?1),
                ?2, ?3, ?4
         WHERE ?3 IS NOT (SELECT payload FROM agent_events WHERE session_id=?1 AND kind=?2
                          ORDER BY seq DESC, id DESC LIMIT 1)",
        params![session, EVENT, payload, chrono::Utc::now().to_rfc3339()],
    )
    .map(|count| count == 1)
    .map_err(|e| e.to_string())
}

pub(crate) fn checkpoint(
    app: &tauri::AppHandle,
    project: &str,
    session: &str,
    ledger: &ExecutionLedger,
) -> Result<(), String> {
    let payload = ledger.to_json().map_err(|e| e.to_string())?;
    let changed = {
        let conn = crate::db::get_db_connection(app, project)?;
        append(&conn, session, &payload)?
    };
    if changed {
        crate::event_bus::session_event(
            session,
            EVENT,
            serde_json::json!({"execution_ledger": ledger.projection()}),
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retries_share_one_checkpoint_and_other_events_keep_their_sequence() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE agent_events(id INTEGER PRIMARY KEY, session_id TEXT,
              seq INTEGER, kind TEXT, payload TEXT, created_at TEXT);
             INSERT INTO agent_events VALUES (1,'a',7,'chat.turn','{}','');",
        )
        .unwrap();
        let first = ExecutionLedger::for_requirements(0, &[], "test")
            .unwrap()
            .to_json()
            .unwrap();
        assert!(append(&conn, "a", &first).unwrap());
        assert!(append(&conn, "b", &first).unwrap());
        assert!(!append(&conn, "a", &first).unwrap());
        assert!(append(&conn, "a", "second").unwrap());
        let seq: i64 = conn
            .query_row(
                "SELECT max(seq) FROM agent_events WHERE session_id='a'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(seq, 9);
        assert!(latest(&conn, "a").is_err());
        assert_eq!(
            latest(&conn, "b").unwrap().unwrap().to_json().unwrap(),
            first
        );
        assert!(latest(&conn, "absent").unwrap().is_none());
    }
}
