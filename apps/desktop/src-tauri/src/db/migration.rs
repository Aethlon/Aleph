use rusqlite::Connection;
use std::fs;
use std::path::PathBuf;
use tauri::Manager;

use super::hash_path;

pub fn migrate_to_unified(app_handle: &tauri::AppHandle, dir: &str) -> Result<(), String> {
    let app_data = app_handle
        .path()
        .app_data_dir()
        .map_err(|e| e.to_string())?;
    let clean_dir = crate::shell::strip_unc_prefix(PathBuf::from(dir));
    let dir_str = clean_dir.to_string_lossy().to_string();
    let project_hash = hash_path(&dir_str);
    let project_db_dir = app_data.join("projects").join(&project_hash);

    if !project_db_dir.exists() {
        return Ok(());
    }

    let unified_path = project_db_dir.join("haru.db");
    let chat_db_path = project_db_dir.join("chat.db");
    let index_db_path = project_db_dir.join("index.db");
    let memory_db_path = project_db_dir.join("memory.db");

    let has_old_dbs = chat_db_path.exists() || index_db_path.exists() || memory_db_path.exists();
    if !has_old_dbs {
        return Ok(());
    }

    if unified_path.exists() {
        if chat_db_path.exists() {
            let _ = fs::rename(&chat_db_path, project_db_dir.join("chat.db.bak"));
        }
        if index_db_path.exists() {
            let _ = fs::rename(&index_db_path, project_db_dir.join("index.db.bak"));
        }
        if memory_db_path.exists() {
            let _ = fs::rename(&memory_db_path, project_db_dir.join("memory.db.bak"));
        }
        return Ok(());
    }

    let unified = Connection::open(&unified_path).map_err(|e| e.to_string())?;
    unified
        .execute("PRAGMA foreign_keys = ON", [])
        .map_err(|e| e.to_string())?;

    if chat_db_path.exists() {
        let chat_conn = Connection::open(&chat_db_path).map_err(|e| e.to_string())?;
        migrate_table(&unified, &chat_conn, "chat_history", "chat_history")?;
        migrate_table(&unified, &chat_conn, "pilot_memory", "pilot_memory")?;
        migrate_table(
            &unified,
            &chat_conn,
            "durable_session_events",
            "durable_session_events",
        )?;
        drop(chat_conn);
        let _ = fs::rename(&chat_db_path, project_db_dir.join("chat.db.bak"));
    }

    if index_db_path.exists() {
        let index_conn = Connection::open(&index_db_path).map_err(|e| e.to_string())?;
        migrate_table(&unified, &index_conn, "files", "files")?;
        migrate_table(&unified, &index_conn, "symbols", "symbols")?;
        migrate_table(&unified, &index_conn, "imports", "imports")?;
        migrate_table(
            &unified,
            &index_conn,
            "references_table",
            "references_table",
        )?;
        migrate_table(&unified, &index_conn, "summaries", "summaries")?;
        migrate_table(
            &unified,
            &index_conn,
            "session_metadata",
            "session_metadata",
        )?;
        migrate_table(
            &unified,
            &index_conn,
            "memory_embeddings",
            "memory_embeddings",
        )?;
        migrate_table(&unified, &index_conn, "context_history", "context_history")?;
        drop(index_conn);
        let _ = fs::rename(&index_db_path, project_db_dir.join("index.db.bak"));
    }

    if memory_db_path.exists() {
        let memory_conn = Connection::open(&memory_db_path).map_err(|e| e.to_string())?;
        migrate_table(&unified, &memory_conn, "knowledge_facts", "knowledge_facts")?;
        migrate_table(&unified, &memory_conn, "decisions", "decisions")?;
        migrate_table(&unified, &memory_conn, "plans", "plans")?;
        migrate_table(
            &unified,
            &memory_conn,
            "execution_records",
            "execution_records",
        )?;
        migrate_table(
            &unified,
            &memory_conn,
            "semantic_embeddings",
            "semantic_embeddings",
        )?;
        migrate_table(
            &unified,
            &memory_conn,
            "conversation_summaries",
            "conversation_summaries",
        )?;
        drop(memory_conn);
        let _ = fs::rename(&memory_db_path, project_db_dir.join("memory.db.bak"));
    }

    drop(unified);
    Ok(())
}

fn migrate_table(
    unified: &Connection,
    source: &Connection,
    table_name: &str,
    target_table: &str,
) -> Result<(), String> {
    let table_exists: bool = source
        .prepare(&format!(
            "SELECT name FROM sqlite_master WHERE type='table' AND name='{}'",
            table_name
        ))
        .and_then(|mut stmt| {
            stmt.query_row([], |row| {
                let name: String = row.get(0)?;
                Ok(name == table_name)
            })
        })
        .unwrap_or(false);

    if !table_exists {
        return Ok(());
    }

    let columns = get_table_columns(source, table_name)?;
    let cols = columns.join(", ");
    let insert_sql = format!(
        "INSERT OR IGNORE INTO {} ({}) SELECT {} FROM {}",
        target_table, cols, cols, table_name
    );

    let _ = unified.execute_batch("PRAGMA foreign_keys = OFF");
    match unified.execute_batch(&insert_sql) {
        Ok(()) => {}
        Err(e) => {
            eprintln!("Warning: Failed to migrate table {}: {}", table_name, e);
        }
    }
    let _ = unified.execute_batch("PRAGMA foreign_keys = ON");

    Ok(())
}

fn get_table_columns(conn: &Connection, table_name: &str) -> Result<Vec<String>, String> {
    let mut stmt = conn
        .prepare(&format!("PRAGMA table_info({})", table_name))
        .map_err(|e| e.to_string())?;
    let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
    let mut columns = Vec::new();
    while let Some(row) = rows.next().map_err(|e| e.to_string())? {
        let col_name: String = row.get(1).map_err(|e| e.to_string())?;
        columns.push(col_name);
    }
    Ok(columns)
}
