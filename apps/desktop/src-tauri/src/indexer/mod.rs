pub mod chunker;
pub mod db;
pub mod dependency_builder;
pub mod deps_traversal;
pub mod ignore_stack;
pub mod impact_analyzer;
pub mod manager;
pub mod merkle_sync;
pub mod parser;
pub mod priority_queue;
pub mod search;
#[cfg(test)]
mod tests_pipeline;
pub mod ts_parser;
pub mod watcher;
pub mod write_txn;
pub mod ws_files;

use std::path::PathBuf;

use manager::get_manager;
use search::SearchResult;
use tauri::AppHandle;

#[tauri::command]
pub async fn start_indexing(app_handle: AppHandle, dir: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || get_manager().start_indexing(app_handle, dir))
        .await
        .map_err(|e| format!("start_indexing join failed: {}", e))?
}

/// Start everything a project needs before an agent reads it: the Vanta index,
/// the Vanta graph, and the file indexer.
///
/// The agent window opens threads directly rather than going through the IDE's
/// `openProject`, so `start_indexing` used to run only when a project was opened
/// in the main window. Vanta then answered "not open" on the first structural
/// question, the model fell back to grep, and the index stayed cold. This is the
/// one entry point for both surfaces; it is idempotent and cheap after the first
/// pass because both stores skip unchanged files.
pub fn ensure_project_indexing_inner(app_handle: &AppHandle, dir: &str) {
    // Open the world (cheap, makes `vanta status` answer "indexing" instead of
    // "not open") and let the pipeline own the walk, parse and graph stages.
    // This used to call `reindex_project` inline, which blocked session start
    // for minutes and duplicated the pipeline's Symbols stage.
    crate::vanta::commands::ensure_indexed(app_handle, dir);

    let app = app_handle.clone();
    let dir = dir.to_string();
    tauri::async_runtime::spawn_blocking(move || {
        if let Err(e) = get_manager().start_indexing(app, dir) {
            tracing::warn!("file indexer auto-start failed: {e}");
        }
    });
}

#[tauri::command]
pub fn ensure_project_indexing(app_handle: AppHandle, dir: String) {
    let app = app_handle.clone();
    tauri::async_runtime::spawn_blocking(move || {
        ensure_project_indexing_inner(&app, &dir);
    });
}

#[tauri::command]
pub async fn get_indexing_status() -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || Ok(get_manager().get_status()))
        .await
        .map_err(|e| format!("get_indexing_status join failed: {}", e))?
}

#[tauri::command]
pub async fn get_indexing_status_detail() -> Result<manager::IndexerStatusSnapshot, String> {
    tauri::async_runtime::spawn_blocking(move || Ok(get_manager().get_status_snapshot()))
        .await
        .map_err(|e| format!("get_indexing_status_detail join failed: {}", e))?
}

#[tauri::command]
pub async fn stop_indexing(app_handle: AppHandle) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || get_manager().stop_indexing(app_handle))
        .await
        .map_err(|e| format!("stop_indexing join failed: {}", e))?
}

#[tauri::command]
pub async fn set_active_file(file_path: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        get_manager().set_active_file(&file_path);
        Ok(())
    })
    .await
    .map_err(|e| format!("set_active_file join failed: {}", e))?
}

#[tauri::command]
pub async fn get_index_ignore(dir: String) -> Result<serde_json::Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let path = PathBuf::from(&dir).join(".haru").join("index.ignore");
        let (content, exists) = match std::fs::read_to_string(&path) {
            Ok(content) => (content, true),
            Err(_) => (String::new(), false),
        };
        Ok(serde_json::json!({
            "path": path.to_string_lossy().to_string(),
            "content": content,
            "exists": exists,
        }))
    })
    .await
    .map_err(|e| format!("get_index_ignore join failed: {}", e))?
}

#[tauri::command]
pub async fn save_index_ignore(dir: String, content: String) -> Result<serde_json::Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let haru_dir = PathBuf::from(&dir).join(".haru");
        std::fs::create_dir_all(&haru_dir).map_err(|e| format!("create_dir_all failed: {}", e))?;
        let path = haru_dir.join("index.ignore");
        std::fs::write(&path, &content).map_err(|e| format!("write failed: {}", e))?;
        ignore_stack::invalidate(&dir);
        Ok(serde_json::json!({
            "ok": true,
            "path": path.to_string_lossy().to_string(),
        }))
    })
    .await
    .map_err(|e| format!("save_index_ignore join failed: {}", e))?
}

#[tauri::command]
pub async fn search_workspace(
    app_handle: AppHandle,
    dir: String,
    query: String,
) -> Result<Vec<SearchResult>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let conn = db::get_db_connection(&app_handle, &dir)?;
        search::execute_search(&conn, &query)
    })
    .await
    .map_err(|e| format!("search_workspace join failed: {}", e))?
}

/// Per-table row counts for the project's index DB - the single source of
/// truth for "what did indexing actually store".
#[tauri::command]
pub async fn indexer_stats(
    app_handle: AppHandle,
    dir: String,
) -> Result<serde_json::Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let conn = db::get_db_connection(&app_handle, &dir)?;
        let count = |table: &str| -> i64 {
            conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
                .unwrap_or(0)
        };
        // Additive self-healing counters (see manager::IndexerRetryStats —
        // #[serde(default)] fields keep older payloads valid).
        let retry = get_manager().retry_stats();
        Ok(serde_json::json!({
            "files": count("files"),
            "symbols": count("symbols"),
            "imports": count("imports"),
            "references": count("references_table"),
            "dependencies": count("symbol_dependencies"),
            "chunks": count("code_chunks"),
            "summaries": count("summaries"),
            "impact_rows": count("impact_map"),
            "retries_total": retry.retries_total,
            "recovered_total": retry.recovered_total,
        }))
    })
    .await
    .map_err(|e| format!("indexer_stats join failed: {}", e))?
}

/// Browser payload for the Index view: indexed files (path, language, size,
/// symbol count) and symbols (name, kind, line, file), filtered by an
/// optional query.
#[tauri::command]
pub async fn indexer_dump(
    app_handle: AppHandle,
    dir: String,
    query: String,
    limit: Option<usize>,
) -> Result<serde_json::Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let conn = db::get_db_connection(&app_handle, &dir)?;
        let limit = limit.unwrap_or(200).clamp(1, 500) as i64;
        let q = query.trim().to_lowercase();

        let mut files_out: Vec<serde_json::Value> = Vec::new();
        {
            let mut stmt = conn
                .prepare(
                    "SELECT f.path, f.language, f.size, COUNT(s.id) \
                     FROM files f LEFT JOIN symbols s ON s.file_id = f.id \
                     GROUP BY f.id ORDER BY f.path LIMIT ?1",
                )
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([limit], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, i64>(2)?,
                        row.get::<_, i64>(3)?,
                    ))
                })
                .map_err(|e| e.to_string())?;
            for row in rows.flatten() {
                if !q.is_empty() && !row.0.to_lowercase().contains(&q) {
                    continue;
                }
                files_out.push(serde_json::json!({
                    "path": row.0,
                    "language": row.1,
                    "size": row.2,
                    "symbols": row.3,
                }));
                if files_out.len() as i64 >= limit {
                    break;
                }
            }
        }

        let mut symbols_out: Vec<serde_json::Value> = Vec::new();
        {
            let rows = if q.is_empty() {
                let mut stmt = conn
                    .prepare(
                        "SELECT s.name, s.kind, s.line, f.path \
                         FROM symbols s JOIN files f ON f.id = s.file_id \
                         ORDER BY s.importance_score DESC, s.name LIMIT ?1",
                    )
                    .map_err(|e| e.to_string())?;
                let collected = stmt
                    .query_map([limit], |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, String>(1)?,
                            row.get::<_, i64>(2)?,
                            row.get::<_, String>(3)?,
                        ))
                    })
                    .map_err(|e| e.to_string())?
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|e| e.to_string())?;
                collected
            } else {
                let mut stmt = conn
                    .prepare(
                        "SELECT s.name, s.kind, s.line, f.path \
                         FROM symbols s JOIN files f ON f.id = s.file_id \
                         WHERE s.name LIKE ?2 \
                         ORDER BY s.importance_score DESC LIMIT ?1",
                    )
                    .map_err(|e| e.to_string())?;
                let collected = stmt
                    .query_map(rusqlite::params![limit, format!("%{}%", q)], |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, String>(1)?,
                            row.get::<_, i64>(2)?,
                            row.get::<_, String>(3)?,
                        ))
                    })
                    .map_err(|e| e.to_string())?
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|e| e.to_string())?;
                collected
            };
            for (name, kind, line, path) in rows {
                symbols_out.push(serde_json::json!({
                    "name": name,
                    "kind": kind,
                    "line": line,
                    "path": path,
                }));
            }
        }

        Ok(serde_json::json!({
            "files": files_out,
            "symbols": symbols_out,
        }))
    })
    .await
    .map_err(|e| format!("indexer_dump join failed: {}", e))?
}

#[tauri::command]
pub async fn get_impact_analysis(
    app_handle: AppHandle,
    dir: String,
    symbol_name: String,
    file_path: Option<String>,
) -> Result<impact_analyzer::ImpactResult, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let conn = db::get_db_connection(&app_handle, &dir)?;
        let analyzer = impact_analyzer::ImpactAnalyzer::new(&conn);
        analyzer.get_impact(&symbol_name, file_path.as_deref())
    })
    .await
    .map_err(|e| format!("get_impact_analysis join failed: {}", e))?
}

#[tauri::command]
pub async fn get_dependency_map(
    app_handle: AppHandle,
    dir: String,
    symbol_names: Vec<String>,
) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let conn = db::get_db_connection(&app_handle, &dir)?;
        let analyzer = impact_analyzer::ImpactAnalyzer::new(&conn);
        analyzer.get_dependency_map(&symbol_names)
    })
    .await
    .map_err(|e| format!("get_dependency_map join failed: {}", e))?
}
