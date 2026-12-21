//! User-centric shared memory: cross-project, propose → approve workflow.
//!
//! Entries are global to the user (not per-project) and persist in the
//! `shared_memories` table of the global DB. Proposals land as drafts; an
//! approved entry with the same scope + title short-circuits re-proposals.

use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SharedMemoryEntry {
    pub id: String,
    pub scope: String,
    pub title: String,
    pub body: String,
    pub source_project_id: String,
    pub source_project_path: Option<String>,
    pub visibility: String,
    pub tags: Vec<String>,
    pub created_at: i64,
    pub updated_at: i64,
    pub approved_at: Option<i64>,
}

const FIELDS: &str = "id, scope, title, body, source_project_id, source_project_path, visibility, tags, created_at, updated_at, approved_at";

/// Rows one listing returns. The shared store is the user's cross-project
/// knowledge base, not a log: a page of the newest entries is what every
/// caller renders, and an uncapped query would pull all of it into RAM.
const LIST_MAX: usize = 500;
/// Rows one ranked query considers before truncating to the caller's limit.
const QUERY_SCAN_MAX: usize = 500;

fn row_to_entry(row: &rusqlite::Row) -> rusqlite::Result<SharedMemoryEntry> {
    let tags_json: String = row.get(7)?;
    Ok(SharedMemoryEntry {
        id: row.get(0)?,
        scope: row.get(1)?,
        title: row.get(2)?,
        body: row.get(3)?,
        source_project_id: row.get(4)?,
        source_project_path: row.get(5)?,
        visibility: row.get(6)?,
        tags: serde_json::from_str(&tags_json).unwrap_or_default(),
        created_at: row.get(8)?,
        updated_at: row.get(9)?,
        approved_at: row.get(10)?,
    })
}

fn fetch_by_id(conn: &Connection, id: &str) -> Result<Option<SharedMemoryEntry>, String> {
    let sql = format!("SELECT {} FROM shared_memories WHERE id = ?1", FIELDS);
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let mut rows = stmt.query(params![id]).map_err(|e| e.to_string())?;
    match rows.next().map_err(|e| e.to_string())? {
        Some(row) => Ok(Some(row_to_entry(row).map_err(|e| e.to_string())?)),
        None => Ok(None),
    }
}

/// Propose a shared memory entry. Dedupes: an existing row (any visibility)
/// with the same scope + title is returned unchanged instead of inserting a
/// new draft.
pub fn propose(
    app_handle: &tauri::AppHandle,
    dir: &str,
    scope: &str,
    title: &str,
    body: &str,
    tags: Vec<String>,
) -> Result<SharedMemoryEntry, String> {
    let conn = crate::db::get_global_db_connection(app_handle)?;

    let sql = format!(
        "SELECT {} FROM shared_memories WHERE scope = ?1 AND title = ?2 LIMIT 1",
        FIELDS
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let mut rows = stmt
        .query(params![scope, title])
        .map_err(|e| e.to_string())?;
    if let Some(row) = rows.next().map_err(|e| e.to_string())? {
        return row_to_entry(row).map_err(|e| e.to_string());
    }

    let id = uuid::Uuid::new_v4().to_string();
    let now = chrono::Utc::now().timestamp_millis();
    let source_project_id = crate::db::hash_path(dir);
    let tags_json = serde_json::to_string(&tags).unwrap_or_else(|_| "[]".to_string());

    conn.execute(
        &format!(
            "INSERT INTO shared_memories ({}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'draft', ?7, ?8, ?8, NULL)",
            FIELDS
        ),
        params![id, scope, title, body, source_project_id, dir, tags_json, now],
    )
    .map_err(|e| e.to_string())?;

    Ok(SharedMemoryEntry {
        id,
        scope: scope.to_string(),
        title: title.to_string(),
        body: body.to_string(),
        source_project_id,
        source_project_path: Some(dir.to_string()),
        visibility: "draft".to_string(),
        tags,
        created_at: now,
        updated_at: now,
        approved_at: None,
    })
}

/// List entries, newest first. `None` = all visibilities.
pub fn list(
    app_handle: &tauri::AppHandle,
    visibility: Option<&str>,
) -> Result<Vec<SharedMemoryEntry>, String> {
    let conn = crate::db::get_global_db_connection(app_handle)?;
    let mut entries = Vec::new();
    match visibility {
        Some(v) => {
            let sql = format!(
                "SELECT {} FROM shared_memories WHERE visibility = ?1 ORDER BY created_at DESC LIMIT ?2",
                FIELDS
            );
            let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
            let mut rows = stmt
                .query(params![v, LIST_MAX as i64])
                .map_err(|e| e.to_string())?;
            while let Some(row) = rows.next().map_err(|e| e.to_string())? {
                entries.push(row_to_entry(row).map_err(|e| e.to_string())?);
            }
        }
        None => {
            let sql = format!(
                "SELECT {} FROM shared_memories ORDER BY created_at DESC LIMIT ?1",
                FIELDS
            );
            let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
            let mut rows = stmt.query([LIST_MAX as i64]).map_err(|e| e.to_string())?;
            while let Some(row) = rows.next().map_err(|e| e.to_string())? {
                entries.push(row_to_entry(row).map_err(|e| e.to_string())?);
            }
        }
    }
    Ok(entries)
}

fn set_visibility(
    app_handle: &tauri::AppHandle,
    id: &str,
    visibility: &str,
) -> Result<SharedMemoryEntry, String> {
    let conn = crate::db::get_global_db_connection(app_handle)?;
    let now = chrono::Utc::now().timestamp_millis();
    let approved_at = if visibility == "approved" {
        Some(now)
    } else {
        None
    };

    let changed = conn
        .execute(
            "UPDATE shared_memories SET visibility = ?1, updated_at = ?2, approved_at = ?3 WHERE id = ?4",
            params![visibility, now, approved_at, id],
        )
        .map_err(|e| e.to_string())?;
    if changed == 0 {
        return Err(format!("Shared memory entry not found: {}", id));
    }

    let entry = fetch_by_id(&conn, id)?
        .ok_or_else(|| format!("Shared memory entry disappeared: {}", id))?;

    crate::event_bus::publish(
        "session.memory.updated",
        serde_json::json!({
            "id": entry.id,
            "scope": entry.scope,
            "source": entry.source_project_id,
            "title": entry.title,
            "visibility": visibility,
        }),
    );
    Ok(entry)
}

/// Approve a draft so it becomes eligible for `query` / `query_for_context`.
pub fn approve(app_handle: &tauri::AppHandle, id: &str) -> Result<SharedMemoryEntry, String> {
    set_visibility(app_handle, id, "approved")
}

/// Reject a draft; it stays in the DB but is excluded from query results.
pub fn reject(app_handle: &tauri::AppHandle, id: &str) -> Result<SharedMemoryEntry, String> {
    set_visibility(app_handle, id, "rejected")
}

/// Keyword-overlap ranked search over APPROVED entries.
pub fn query(
    app_handle: &tauri::AppHandle,
    query: &str,
    limit: usize,
) -> Result<Vec<SharedMemoryEntry>, String> {
    let conn = crate::db::get_global_db_connection(app_handle)?;
    // Rank a bounded window of the newest approved entries instead of loading
    // the whole store on every prompt build.
    let sql = format!(
        "SELECT {} FROM shared_memories WHERE visibility = 'approved'
         ORDER BY created_at DESC LIMIT ?1",
        FIELDS
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let mut entries = Vec::new();
    let mut rows = stmt
        .query([QUERY_SCAN_MAX as i64])
        .map_err(|e| e.to_string())?;
    while let Some(row) = rows.next().map_err(|e| e.to_string())? {
        entries.push(row_to_entry(row).map_err(|e| e.to_string())?);
    }

    let ranked = crate::memory::ranking::rank_by_term_overlap(
        entries,
        query,
        |e| format!("{} {} {}", e.title, e.body, e.tags.join(" ")),
        |e| Some(e.created_at),
    );
    Ok(ranked.into_iter().take(limit).map(|r| r.item).collect())
}

/// Render top approved matches as markdown context for the agent prompt.
/// Returns an empty string when there are no matches.
pub fn query_for_context(
    app_handle: &tauri::AppHandle,
    _dir: &str,
    query: &str,
    limit: usize,
) -> String {
    match self::query(app_handle, query, limit) {
        Ok(entries) if !entries.is_empty() => entries
            .iter()
            .map(|e| {
                let source = e
                    .source_project_path
                    .as_deref()
                    .unwrap_or(&e.source_project_id);
                let body = if e.body.chars().count() > 600 {
                    format!("{}...", e.body.chars().take(600).collect::<String>())
                } else {
                    e.body.clone()
                };
                format!("### {} [{}] (from {})\n{}", e.title, e.scope, source, body)
            })
            .collect::<Vec<_>>()
            .join("\n\n"),
        _ => String::new(),
    }
}

/// Tauri command wrappers (programmatic callers can use the plain fns above).
pub mod commands {
    #[tauri::command]
    pub async fn memory_shared_propose(
        app_handle: tauri::AppHandle,
        dir: String,
        scope: String,
        title: String,
        body: String,
        tags: Option<Vec<String>>,
    ) -> Result<serde_json::Value, String> {
        tauri::async_runtime::spawn_blocking(move || {
            let entry = super::propose(
                &app_handle,
                &dir,
                &scope,
                &title,
                &body,
                tags.unwrap_or_default(),
            )?;
            serde_json::to_value(entry).map_err(|e| e.to_string())
        })
        .await
        .map_err(|e| format!("memory_shared_propose join failed: {}", e))?
    }

    #[tauri::command]
    pub async fn memory_shared_list(
        app_handle: tauri::AppHandle,
        visibility: Option<String>,
    ) -> Result<Vec<serde_json::Value>, String> {
        tauri::async_runtime::spawn_blocking(move || {
            let entries = super::list(&app_handle, visibility.as_deref())?;
            entries
                .into_iter()
                .map(|e| serde_json::to_value(e).map_err(|err| err.to_string()))
                .collect()
        })
        .await
        .map_err(|e| format!("memory_shared_list join failed: {}", e))?
    }

    #[tauri::command]
    pub async fn memory_shared_approve(
        app_handle: tauri::AppHandle,
        id: String,
    ) -> Result<serde_json::Value, String> {
        tauri::async_runtime::spawn_blocking(move || {
            let entry = super::approve(&app_handle, &id)?;
            serde_json::to_value(entry).map_err(|e| e.to_string())
        })
        .await
        .map_err(|e| format!("memory_shared_approve join failed: {}", e))?
    }

    #[tauri::command]
    pub async fn memory_shared_reject(
        app_handle: tauri::AppHandle,
        id: String,
    ) -> Result<serde_json::Value, String> {
        tauri::async_runtime::spawn_blocking(move || {
            let entry = super::reject(&app_handle, &id)?;
            serde_json::to_value(entry).map_err(|e| e.to_string())
        })
        .await
        .map_err(|e| format!("memory_shared_reject join failed: {}", e))?
    }

    #[tauri::command]
    pub async fn memory_shared_query(
        app_handle: tauri::AppHandle,
        query: String,
        limit: Option<usize>,
    ) -> Result<Vec<serde_json::Value>, String> {
        tauri::async_runtime::spawn_blocking(move || {
            let entries = super::query(&app_handle, &query, limit.unwrap_or(10))?;
            entries
                .into_iter()
                .map(|e| serde_json::to_value(e).map_err(|err| err.to_string()))
                .collect()
        })
        .await
        .map_err(|e| format!("memory_shared_query join failed: {}", e))?
    }
}
