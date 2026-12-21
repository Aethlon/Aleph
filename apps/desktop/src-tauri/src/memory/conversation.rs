use rusqlite::params;
use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct ConversationSummary {
    pub id: String,
    pub session_id: String,
    pub summary: String,
    pub key_topics: Option<String>,
    pub message_count: i64,
    pub compressed_at: i64,
}

#[tauri::command]
pub async fn store_conversation_summary(
    app_handle: tauri::AppHandle,
    dir: String,
    session_id: String,
    summary: String,
    key_topics: Option<String>,
    message_count: i64,
) -> Result<ConversationSummary, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let conn = crate::memory::schema::get_memory_db_connection(&app_handle, &dir)?;
        let id = uuid::Uuid::new_v4().to_string();
        let now = chrono::Utc::now().timestamp_millis();
        conn.execute(
            "INSERT OR REPLACE INTO conversation_summaries (id, session_id, summary, key_topics, message_count, compressed_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![id, session_id, summary, key_topics, message_count, now],
        ).map_err(|e| e.to_string())?;
        Ok(ConversationSummary { id, session_id, summary, key_topics, message_count, compressed_at: now })
    })
    .await
    .map_err(|e| format!("store_conversation_summary join failed: {}", e))?
}

#[tauri::command]
pub async fn get_conversation_summary(
    app_handle: tauri::AppHandle,
    dir: String,
    session_id: String,
) -> Result<Option<ConversationSummary>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let conn = crate::memory::schema::get_memory_db_connection(&app_handle, &dir)?;
        let mut stmt = conn.prepare(
            "SELECT id, session_id, summary, key_topics, message_count, compressed_at FROM conversation_summaries WHERE session_id = ?1"
        ).map_err(|e| e.to_string())?;
        let mut rows = stmt.query(params![session_id]).map_err(|e| e.to_string())?;
        if let Some(row) = rows.next().map_err(|e| e.to_string())? {
            Ok(Some(ConversationSummary {
                id: row.get(0).map_err(|e| e.to_string())?, session_id: row.get(1).map_err(|e| e.to_string())?, summary: row.get(2).map_err(|e| e.to_string())?,
                key_topics: row.get(3).map_err(|e| e.to_string())?, message_count: row.get(4).map_err(|e| e.to_string())?, compressed_at: row.get(5).map_err(|e| e.to_string())?,
            }))
        } else { Ok(None) }
    })
    .await
    .map_err(|e| format!("get_conversation_summary join failed: {}", e))?
}

#[tauri::command]
pub async fn list_conversation_summaries(
    app_handle: tauri::AppHandle,
    dir: String,
    limit: Option<usize>,
) -> Result<Vec<ConversationSummary>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let conn = crate::memory::schema::get_memory_db_connection(&app_handle, &dir)?;
        let lim = limit.unwrap_or(20) as i64;
        let mut stmt = conn.prepare(
            "SELECT id, session_id, summary, key_topics, message_count, compressed_at FROM conversation_summaries ORDER BY compressed_at DESC LIMIT ?1"
        ).map_err(|e| e.to_string())?;
        let rows = stmt.query_map(params![lim], |row| {
            Ok(ConversationSummary {
                id: row.get(0)?, session_id: row.get(1)?, summary: row.get(2)?,
                key_topics: row.get(3)?, message_count: row.get(4)?, compressed_at: row.get(5)?,
            })
        }).map_err(|e| e.to_string())?;
        let mut summaries = Vec::new();
        for r in rows { summaries.push(r.map_err(|e| e.to_string())?); }
        Ok(summaries)
    })
    .await
    .map_err(|e| format!("list_conversation_summaries join failed: {}", e))?
}
