use rusqlite::params;
use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct Decision {
    pub id: String,
    pub decision: String,
    pub reason: String,
    pub alternatives: Option<String>,
    pub outcome: Option<String>,
    pub confidence: f64,
    pub related_facts: Option<String>,
    pub session_id: Option<String>,
    pub created_at: i64,
}

#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn store_decision(
    app_handle: tauri::AppHandle,
    dir: String,
    decision: String,
    reason: String,
    alternatives: Option<String>,
    outcome: Option<String>,
    confidence: Option<f64>,
    related_facts: Option<String>,
    session_id: Option<String>,
) -> Result<Decision, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let conn = crate::memory::schema::get_memory_db_connection(&app_handle, &dir)?;
        let id = uuid::Uuid::new_v4().to_string();
        let now = chrono::Utc::now().timestamp_millis();
        let conf = confidence.unwrap_or(0.0);
        conn.execute(
            "INSERT INTO decisions (id, decision, reason, alternatives, outcome, confidence, related_facts, session_id, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![id, decision, reason, alternatives, outcome, conf, related_facts, session_id, now],
        ).map_err(|e| e.to_string())?;
        Ok(Decision { id, decision, reason, alternatives, outcome, confidence: conf, related_facts, session_id, created_at: now })
    })
    .await
    .map_err(|e| format!("store_decision join failed: {}", e))?
}

/// Blocking core of [`get_decisions`], reusable from an already-blocking
/// context (the memory overview used to nest `block_on` inside
/// `spawn_blocking` just to reach this query).
pub fn get_decisions_sync(
    conn: &rusqlite::Connection,
    limit: usize,
) -> Result<Vec<Decision>, String> {
    let lim = limit.clamp(1, 200) as i64;
    let mut stmt = conn.prepare(
        "SELECT id, decision, reason, alternatives, outcome, confidence, related_facts, session_id, created_at FROM decisions ORDER BY created_at DESC LIMIT ?1"
    ).map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![lim], |row| {
            Ok(Decision {
                id: row.get(0)?,
                decision: row.get(1)?,
                reason: row.get(2)?,
                alternatives: row.get(3)?,
                outcome: row.get(4)?,
                confidence: row.get(5)?,
                related_facts: row.get(6)?,
                session_id: row.get(7)?,
                created_at: row.get(8)?,
            })
        })
        .map_err(|e| e.to_string())?;
    let mut decs = Vec::new();
    for r in rows {
        decs.push(r.map_err(|e| e.to_string())?);
    }
    Ok(decs)
}

#[tauri::command]
pub async fn get_decisions(
    app_handle: tauri::AppHandle,
    dir: String,
    limit: Option<usize>,
) -> Result<Vec<Decision>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let conn = crate::memory::schema::get_memory_db_connection(&app_handle, &dir)?;
        get_decisions_sync(&conn, limit.unwrap_or(50))
    })
    .await
    .map_err(|e| format!("get_decisions join failed: {}", e))?
}

#[tauri::command]
pub async fn get_recent_decisions(
    app_handle: tauri::AppHandle,
    dir: String,
    limit: Option<usize>,
) -> Result<Vec<Decision>, String> {
    get_decisions(app_handle, dir, limit).await
}
