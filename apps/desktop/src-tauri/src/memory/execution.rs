use rusqlite::params;
use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct ExecutionRecord {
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

#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn record_execution(
    app_handle: tauri::AppHandle,
    dir: String,
    session_id: String,
    tool_name: String,
    duration_ms: i64,
    success: bool,
    error_message: Option<String>,
    input_summary: Option<String>,
) -> Result<ExecutionRecord, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let conn = crate::memory::schema::get_memory_db_connection(&app_handle, &dir)?;
        let id = uuid::Uuid::new_v4().to_string();
        let now = chrono::Utc::now().timestamp_millis();
        conn.execute(
            "INSERT INTO execution_records (id, session_id, tool_name, duration_ms, success, error_message, input_summary, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![id, session_id, tool_name, duration_ms, success as i64, error_message, input_summary, now],
        ).map_err(|e| e.to_string())?;
        Ok(ExecutionRecord { id, session_id, tool_name, duration_ms, success, error_message, retry_count: 0, input_summary, created_at: now })
    })
    .await
    .map_err(|e| format!("record_execution join failed: {}", e))?
}

#[tauri::command]
pub async fn get_session_executions(
    app_handle: tauri::AppHandle,
    dir: String,
    session_id: String,
) -> Result<Vec<ExecutionRecord>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let conn = crate::memory::schema::get_memory_db_connection(&app_handle, &dir)?;
        let mut stmt = conn.prepare(
            "SELECT id, session_id, tool_name, duration_ms, success, error_message, retry_count, input_summary, created_at FROM execution_records WHERE session_id = ?1 ORDER BY created_at ASC"
        ).map_err(|e| e.to_string())?;
        let rows = stmt.query_map(params![session_id], |row| {
            Ok(ExecutionRecord {
                id: row.get(0)?, session_id: row.get(1)?, tool_name: row.get(2)?, duration_ms: row.get(3)?,
                success: row.get::<_, i64>(4)? != 0, error_message: row.get(5)?, retry_count: row.get(6)?,
                input_summary: row.get(7)?, created_at: row.get(8)?,
            })
        }).map_err(|e| e.to_string())?;
        let mut records = Vec::new();
        for r in rows { records.push(r.map_err(|e| e.to_string())?); }
        Ok(records)
    })
    .await
    .map_err(|e| format!("get_session_executions join failed: {}", e))?
}

#[tauri::command]
pub async fn get_expensive_operations(
    app_handle: tauri::AppHandle,
    dir: String,
    limit: Option<usize>,
) -> Result<Vec<ExecutionRecord>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let conn = crate::memory::schema::get_memory_db_connection(&app_handle, &dir)?;
        let lim = limit.unwrap_or(10) as i64;
        let mut stmt = conn.prepare(
            "SELECT id, session_id, tool_name, duration_ms, success, error_message, retry_count, input_summary, created_at FROM execution_records ORDER BY duration_ms DESC LIMIT ?1"
        ).map_err(|e| e.to_string())?;
        let rows = stmt.query_map(params![lim], |row| {
            Ok(ExecutionRecord {
                id: row.get(0)?, session_id: row.get(1)?, tool_name: row.get(2)?, duration_ms: row.get(3)?,
                success: row.get::<_, i64>(4)? != 0, error_message: row.get(5)?, retry_count: row.get(6)?,
                input_summary: row.get(7)?, created_at: row.get(8)?,
            })
        }).map_err(|e| e.to_string())?;
        let mut records = Vec::new();
        for r in rows { records.push(r.map_err(|e| e.to_string())?); }
        Ok(records)
    })
    .await
    .map_err(|e| format!("get_expensive_operations join failed: {}", e))?
}

#[tauri::command]
pub async fn get_execution_count(
    app_handle: tauri::AppHandle,
    dir: String,
) -> Result<usize, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let conn = crate::memory::schema::get_memory_db_connection(&app_handle, &dir)?;
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM execution_records", [], |row| {
                row.get(0)
            })
            .map_err(|e| e.to_string())?;
        Ok(count as usize)
    })
    .await
    .map_err(|e| format!("get_execution_count join failed: {}", e))?
}
