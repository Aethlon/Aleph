use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct EpisodicRecord {
    pub id: String,
    pub session_id: String,
    pub tool_name: String,
    pub duration_ms: i64,
    pub success: bool,
    pub error_message: Option<String>,
    pub retry_count: i64,
    pub input_summary: Option<String>,
    pub created_at: i64,
}

pub struct EpisodicMemoryEngine;

impl EpisodicMemoryEngine {
    /// Recent episodes scoped to one session - used by the semantic loop
    /// detector so it never compares against a *different* session's
    /// history (which would produce false "you've done this before" noise
    /// unrelated to the current task).
    pub fn get_recent_episodes_for_session(
        conn: &Connection,
        session_id: &str,
        limit: usize,
    ) -> Result<Vec<EpisodicRecord>, String> {
        let mut stmt = conn.prepare(
            "SELECT id, session_id, tool_name, duration_ms, success, error_message, retry_count, input_summary, created_at
             FROM execution_records WHERE session_id = ?1 ORDER BY created_at DESC LIMIT ?2"
        ).map_err(|e| e.to_string())?;

        let rows = stmt
            .query_map(params![session_id, limit as i64], |row| {
                let succ_int: i32 = row.get(4)?;
                Ok(EpisodicRecord {
                    id: row.get(0)?,
                    session_id: row.get(1)?,
                    tool_name: row.get(2)?,
                    duration_ms: row.get(3)?,
                    success: succ_int == 1,
                    error_message: row.get(5)?,
                    retry_count: row.get(6)?,
                    input_summary: row.get(7)?,
                    created_at: row.get(8)?,
                })
            })
            .map_err(|e| e.to_string())?;

        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| e.to_string())?);
        }
        Ok(out)
    }

    pub fn get_recent_episodes(
        conn: &Connection,
        limit: usize,
    ) -> Result<Vec<EpisodicRecord>, String> {
        let mut stmt = conn.prepare(
            "SELECT id, session_id, tool_name, duration_ms, success, error_message, retry_count, input_summary, created_at
             FROM execution_records ORDER BY created_at DESC LIMIT ?1"
        ).map_err(|e| e.to_string())?;

        let rows = stmt
            .query_map(params![limit as i64], |row| {
                let succ_int: i32 = row.get(4)?;
                Ok(EpisodicRecord {
                    id: row.get(0)?,
                    session_id: row.get(1)?,
                    tool_name: row.get(2)?,
                    duration_ms: row.get(3)?,
                    success: succ_int == 1,
                    error_message: row.get(5)?,
                    retry_count: row.get(6)?,
                    input_summary: row.get(7)?,
                    created_at: row.get(8)?,
                })
            })
            .map_err(|e| e.to_string())?;

        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| e.to_string())?);
        }
        Ok(out)
    }

    pub fn record_co_occurrence(
        conn: &Connection,
        source_file: &str,
        target_file: &str,
    ) -> Result<(), String> {
        let now = chrono::Utc::now().timestamp();
        conn.execute(
            "INSERT INTO relation_cache (source_file, target_file, relation_type, version, updated_at)
             VALUES (?1, ?2, 'co_occurs_with', 1, ?3)
             ON CONFLICT(source_file, target_file, relation_type) DO UPDATE SET version = version + 1, updated_at = ?3",
            params![source_file, target_file, now],
        ).map_err(|e| e.to_string())?;
        Ok(())
    }
}
