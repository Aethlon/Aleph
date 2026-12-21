//! Phase 17: reviewable improvement proposals.
//!
//! The supervisor may propose, never apply. A proposal records what should
//! change and why; an explicit approval only marks it reviewed. Nothing in
//! this module edits source, moves the active strategy or changes the genome.

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::store;

pub const STATUS_PENDING: &str = "pending";
pub const STATUS_APPROVED: &str = "approved";
pub const STATUS_REJECTED: &str = "rejected";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Proposal {
    pub id: String,
    pub scope: String,
    pub kind: String,
    pub title: String,
    pub rationale: String,
    pub payload: Value,
    pub status: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

pub fn ensure_schema(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS haru_evo_proposals (
            id TEXT PRIMARY KEY,
            scope TEXT NOT NULL,
            kind TEXT NOT NULL,
            title TEXT NOT NULL,
            rationale TEXT NOT NULL,
            payload_json TEXT NOT NULL DEFAULT '{}',
            status TEXT NOT NULL DEFAULT 'pending',
            created_at_ms INTEGER NOT NULL,
            updated_at_ms INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_haru_evo_proposals_scope
            ON haru_evo_proposals(scope, status, created_at_ms DESC);",
    )
    .map_err(|e| format!("evo proposals schema: {e}"))
}

/// Create a pending proposal, or return `None` when an identical pending one
/// already exists. Deduplication keeps a repeated supervisor tick honest.
pub fn create(
    conn: &Connection,
    scope: &str,
    kind: &str,
    title: &str,
    rationale: &str,
    payload: Value,
) -> Result<Option<Proposal>, String> {
    let existing: Option<String> = conn
        .query_row(
            "SELECT id FROM haru_evo_proposals
             WHERE scope = ?1 AND kind = ?2 AND title = ?3 AND status = 'pending'
             LIMIT 1",
            params![scope, kind, title],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| format!("evo proposal lookup: {e}"))?;
    if existing.is_some() {
        return Ok(None);
    }
    let now = store::now_ms();
    let id = uuid::Uuid::new_v4().to_string();
    conn.execute(
        "INSERT INTO haru_evo_proposals
            (id, scope, kind, title, rationale, payload_json, status, created_at_ms, updated_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8)",
        params![
            id,
            scope,
            kind,
            title,
            rationale,
            payload.to_string(),
            STATUS_PENDING,
            now
        ],
    )
    .map_err(|e| format!("evo proposal insert: {e}"))?;
    get(conn, &id)
}

fn map_proposal(row: &rusqlite::Row<'_>) -> rusqlite::Result<Proposal> {
    let payload: String = row.get(5)?;
    Ok(Proposal {
        id: row.get(0)?,
        scope: row.get(1)?,
        kind: row.get(2)?,
        title: row.get(3)?,
        rationale: row.get(4)?,
        payload: serde_json::from_str(&payload).unwrap_or(Value::Null),
        status: row.get(6)?,
        created_at_ms: row.get(7)?,
        updated_at_ms: row.get(8)?,
    })
}

pub fn get(conn: &Connection, id: &str) -> Result<Option<Proposal>, String> {
    conn.query_row(
        "SELECT id, scope, kind, title, rationale, payload_json, status, created_at_ms, updated_at_ms
         FROM haru_evo_proposals WHERE id = ?1",
        params![id],
        map_proposal,
    )
    .optional()
    .map_err(|e| format!("evo proposal get: {e}"))
}

pub fn list(conn: &Connection, scope: &str, limit: usize) -> Result<Vec<Proposal>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT id, scope, kind, title, rationale, payload_json, status, created_at_ms, updated_at_ms
             FROM haru_evo_proposals WHERE scope = ?1
             ORDER BY CASE status WHEN 'pending' THEN 0 ELSE 1 END, created_at_ms DESC LIMIT ?2",
        )
        .map_err(|e| format!("evo proposal list: {e}"))?;
    let rows = stmt
        .query_map(params![scope, limit as i64], map_proposal)
        .map_err(|e| format!("evo proposal list: {e}"))?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("evo proposal row: {e}"))
}

pub fn pending_count(conn: &Connection, scope: &str) -> Result<usize, String> {
    conn.query_row(
        "SELECT COUNT(*) FROM haru_evo_proposals WHERE scope = ?1 AND status = 'pending'",
        params![scope],
        |row| row.get::<_, i64>(0),
    )
    .map(|count| count as usize)
    .map_err(|e| format!("evo proposal count: {e}"))
}

/// Approve or reject a pending proposal. A proposal is decided once.
pub fn decide(conn: &Connection, id: &str, approve: bool) -> Result<Proposal, String> {
    let status = if approve {
        STATUS_APPROVED
    } else {
        STATUS_REJECTED
    };
    let changed = conn
        .execute(
            "UPDATE haru_evo_proposals SET status = ?2, updated_at_ms = ?3
             WHERE id = ?1 AND status = 'pending'",
            params![id, status, store::now_ms()],
        )
        .map_err(|e| format!("evo proposal decide: {e}"))?;
    if changed == 0 {
        return Err("proposal is not pending".to_string());
    }
    get(conn, id)?.ok_or_else(|| "proposal disappeared after its decision".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conn() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        ensure_schema(&conn).unwrap();
        conn
    }

    #[test]
    fn pending_proposals_are_deduplicated() {
        let conn = conn();
        let first = create(
            &conn,
            "scope",
            "strategy",
            "Address repeated planning failures",
            "two episodes",
            serde_json::json!({"cause": "planning_failure"}),
        )
        .unwrap();
        assert!(first.is_some());
        let second = create(
            &conn,
            "scope",
            "strategy",
            "Address repeated planning failures",
            "two episodes",
            serde_json::json!({"cause": "planning_failure"}),
        )
        .unwrap();
        assert!(second.is_none());
        assert_eq!(list(&conn, "scope", 10).unwrap().len(), 1);
    }

    #[test]
    fn a_proposal_is_decided_once() {
        let conn = conn();
        let proposal = create(&conn, "scope", "harness", "t", "r", Value::Null)
            .unwrap()
            .unwrap();
        let approved = decide(&conn, &proposal.id, true).unwrap();
        assert_eq!(approved.status, STATUS_APPROVED);
        assert!(decide(&conn, &proposal.id, false).is_err());
        assert_eq!(pending_count(&conn, "scope").unwrap(), 0);
    }

    #[test]
    fn rejection_is_kept_and_listed_after_pending_items() {
        let conn = conn();
        let rejected = create(&conn, "scope", "vanta", "old", "r", Value::Null)
            .unwrap()
            .unwrap();
        decide(&conn, &rejected.id, false).unwrap();
        create(&conn, "scope", "vanta", "new", "r", Value::Null).unwrap();
        let rows = list(&conn, "scope", 10).unwrap();
        assert_eq!(rows[0].title, "new");
        assert_eq!(rows[1].status, STATUS_REJECTED);
    }
}
