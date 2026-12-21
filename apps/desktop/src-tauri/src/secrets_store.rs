//! Encrypted application/project secrets.
//!
//! Values are encrypted with the same AES-GCM key as the rest of HARU's
//! sensitive stores and are never returned by list calls. The UI gets a masked
//! preview; reveal is a separate, explicit command.

use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use tauri::AppHandle;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SecretEntry {
    pub id: String,
    pub key: String,
    pub scope: String,
    pub project_dir: Option<String>,
    pub preview: String,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EnvKeyStatus {
    pub key: String,
    pub scope: String,
    pub has_value: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EnvFileKey {
    pub key: String,
    pub has_value: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EnvFileEntry {
    pub key: String,
    pub value: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EnvFileStatus {
    pub name: String,
    pub path: String,
    pub keys: Vec<EnvFileKey>,
}

fn db_conn(app: &AppHandle) -> Result<crate::db::DbPooledConn, String> {
    let conn = crate::db::get_global_db_connection(app)?;
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS app_secrets (
           id TEXT PRIMARY KEY,
           key TEXT NOT NULL,
           value_encrypted TEXT NOT NULL,
           scope TEXT NOT NULL,
           project_dir TEXT,
           updated_at_ms INTEGER NOT NULL
         );
         CREATE UNIQUE INDEX IF NOT EXISTS idx_app_secrets_scope_key
           ON app_secrets (scope, ifnull(project_dir, ''), key);",
    )
    .map_err(|e| e.to_string())?;
    Ok(conn)
}

fn valid_key(key: &str) -> bool {
    let mut chars = key.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn preview(value: &str) -> String {
    let chars: Vec<char> = value.chars().collect();
    if chars.len() <= 8 {
        return "••••".to_string();
    }
    let head: String = chars.iter().take(3).collect();
    let tail: String = chars.iter().skip(chars.len().saturating_sub(4)).collect();
    format!("{head}…{tail}")
}

fn row_entry(row: &rusqlite::Row<'_>) -> rusqlite::Result<SecretEntry> {
    let encrypted: String = row.get(2)?;
    let value = crate::db::decrypt_content(&encrypted).unwrap_or_default();
    Ok(SecretEntry {
        id: row.get(0)?,
        key: row.get(1)?,
        scope: row.get(3)?,
        project_dir: row.get(4)?,
        preview: preview(&value),
        updated_at_ms: row.get(5)?,
    })
}

fn entry_by_id(app: &AppHandle, id: &str) -> Result<Option<(SecretEntry, String)>, String> {
    let conn = db_conn(app)?;
    conn.query_row(
        "SELECT id, key, value_encrypted, scope, project_dir, updated_at_ms
         FROM app_secrets WHERE id = ?1",
        params![id],
        |row| {
            let entry = row_entry(row)?;
            let encrypted: String = row.get(2)?;
            let value = crate::db::decrypt_content(&encrypted).unwrap_or_default();
            Ok((entry, value))
        },
    )
    .optional()
    .map_err(|e| e.to_string())
}

pub fn list(
    app: &AppHandle,
    scope: Option<String>,
    project_dir: Option<String>,
) -> Result<Vec<SecretEntry>, String> {
    let conn = db_conn(app)?;
    let scope = scope.unwrap_or_else(|| "global".to_string());
    let project = project_dir.unwrap_or_default();
    let mut stmt = conn
        .prepare(
            "SELECT id, key, value_encrypted, scope, project_dir, updated_at_ms
             FROM app_secrets
             WHERE scope = ?1 AND (?1 != 'project' OR project_dir = ?2)
             ORDER BY key COLLATE NOCASE",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![scope, project], row_entry)
        .map_err(|e| e.to_string())?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())
}

/// Environment pairs for a tool process. Project values override global ones
/// with the same key; values never leave this function except into the child
/// process environment.
pub fn resolve_env(app: &AppHandle, project_dir: &str) -> Result<Vec<(String, String)>, String> {
    let conn = db_conn(app)?;
    let mut stmt = conn
        .prepare(
            "SELECT key, value_encrypted, scope, project_dir
             FROM app_secrets
             WHERE scope = 'global' OR (scope = 'project' AND project_dir = ?1)
             ORDER BY CASE scope WHEN 'global' THEN 0 ELSE 1 END, key",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![project_dir], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })
        .map_err(|e| e.to_string())?;
    let mut values = std::collections::BTreeMap::new();
    for row in rows.flatten() {
        let (key, encrypted, _scope) = row;
        if let Ok(value) = crate::db::decrypt_content(&encrypted) {
            // The ORDER BY puts global first, so a later project row wins.
            values.insert(key, value);
        }
    }
    Ok(values.into_iter().collect())
}

/// Environment keys visible to a project, with presence status only. This is
/// what the agent and the Settings table see; values never leave the vault.
pub fn env_keys(app: &AppHandle, project_dir: Option<&str>) -> Result<Vec<EnvKeyStatus>, String> {
    let conn = db_conn(app)?;
    let mut stmt = conn
        .prepare(
            "SELECT key, value_encrypted, scope
             FROM app_secrets
             WHERE scope = 'global' OR (scope = 'project' AND project_dir = ?1)
             ORDER BY CASE scope WHEN 'global' THEN 0 ELSE 1 END, key",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![project_dir.unwrap_or("")], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })
        .map_err(|e| e.to_string())?;
    let mut values: std::collections::BTreeMap<String, EnvKeyStatus> =
        std::collections::BTreeMap::new();
    for row in rows.flatten() {
        let (key, encrypted, scope) = row;
        let has_value = crate::db::decrypt_content(&encrypted)
            .map(|value| !value.is_empty())
            .unwrap_or(false);
        values.insert(
            key.clone(),
            EnvKeyStatus {
                key,
                scope,
                has_value,
            },
        );
    }
    Ok(values.into_values().collect())
}

/// Scan `.env` / `.env.*` files in a project root. Only key names and whether
/// the value is filled are returned; this is the table the Settings page shows.
pub fn env_files(dir: &str) -> Result<Vec<EnvFileStatus>, String> {
    let root = std::path::Path::new(dir);
    let entries = std::fs::read_dir(root).map_err(|e| format!("read {dir}: {e}"))?;
    let mut files = Vec::new();
    for entry in entries.flatten().take(200) {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        if name != ".env" && !name.starts_with(".env.") {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if meta.len() > 1024 * 1024 {
            continue;
        }
        let Ok(raw) = std::fs::read_to_string(&path) else {
            continue;
        };
        let mut keys = Vec::new();
        for line in raw.trim_start_matches('\u{feff}').lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let key = key.trim().trim_start_matches("export ").trim();
            if !valid_key(key) {
                continue;
            }
            keys.push(EnvFileKey {
                key: key.to_string(),
                has_value: !value.trim().trim_matches('"').trim_matches('\'').is_empty(),
            });
        }
        keys.sort_by(|left, right| left.key.cmp(&right.key));
        files.push(EnvFileStatus {
            name,
            path: path.to_string_lossy().to_string(),
            keys,
        });
    }
    files.sort_by(|left, right| left.name.cmp(&right.name));
    Ok(files)
}

#[tauri::command]
pub async fn secrets_env_keys(
    app_handle: AppHandle,
    project_dir: Option<String>,
) -> Result<Vec<EnvKeyStatus>, String> {
    tauri::async_runtime::spawn_blocking(move || env_keys(&app_handle, project_dir.as_deref()))
        .await
        .map_err(|e| format!("secrets_env_keys join failed: {e}"))?
}

#[tauri::command]
pub async fn secrets_env_files(dir: String) -> Result<Vec<EnvFileStatus>, String> {
    tauri::async_runtime::spawn_blocking(move || env_files(&dir))
        .await
        .map_err(|e| format!("secrets_env_files join failed: {e}"))?
}

fn env_file_guard(path: &str) -> Result<&std::path::Path, String> {
    let file = std::path::Path::new(path);
    let name = file
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("");
    if name != ".env" && !name.starts_with(".env.") {
        return Err("Choose a .env or .env.* file.".to_string());
    }
    let meta = std::fs::metadata(file).map_err(|e| format!("read {path}: {e}"))?;
    if !meta.is_file() {
        return Err("That path is not a file.".to_string());
    }
    if meta.len() > 1024 * 1024 {
        return Err("The .env file is larger than 1 MB.".to_string());
    }
    Ok(file)
}

pub fn env_file_read(path: &str) -> Result<Vec<EnvFileEntry>, String> {
    let file = env_file_guard(path)?;
    let raw = std::fs::read_to_string(file).map_err(|e| format!("read {path}: {e}"))?;
    let mut entries = Vec::new();
    for line in raw.trim_start_matches('\u{feff}').lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim().trim_start_matches("export ").trim();
        if !valid_key(key) {
            continue;
        }
        entries.push(EnvFileEntry {
            key: key.to_string(),
            value: value
                .trim()
                .trim_matches('"')
                .trim_matches('\'')
                .to_string(),
        });
    }
    Ok(entries)
}

pub fn env_file_write(path: &str, entries: &[EnvFileEntry]) -> Result<(), String> {
    let file = env_file_guard(path)?;
    let raw = std::fs::read_to_string(file).map_err(|e| format!("read {path}: {e}"))?;
    let mut values = std::collections::BTreeMap::new();
    for entry in entries {
        let key = entry.key.trim();
        if !valid_key(key) {
            return Err(format!("'{key}' is not a valid environment key."));
        }
        if entry.value.contains('\n') || entry.value.contains('\r') {
            return Err(format!(
                "{key} contains a newline; keep values on one line."
            ));
        }
        values.insert(key.to_string(), entry.value.trim().to_string());
    }
    let mut output = String::new();
    for line in raw.trim_start_matches('\u{feff}').lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            output.push_str(line);
            output.push('\n');
            continue;
        }
        let Some((raw_key, _)) = line.split_once('=') else {
            output.push_str(line);
            output.push('\n');
            continue;
        };
        let key = raw_key.trim().trim_start_matches("export ").trim();
        if !valid_key(key) {
            output.push_str(line);
            output.push('\n');
            continue;
        }
        if let Some(value) = values.remove(key) {
            let export = raw_key.trim_start().starts_with("export ");
            output.push_str(if export { "export " } else { "" });
            output.push_str(key);
            output.push('=');
            output.push_str(&value);
            output.push('\n');
        }
    }
    for (key, value) in values {
        output.push_str(&key);
        output.push('=');
        output.push_str(&value);
        output.push('\n');
    }
    std::fs::write(file, output).map_err(|e| format!("write {path}: {e}"))?;
    Ok(())
}

#[tauri::command]
pub async fn secrets_env_file_read(path: String) -> Result<Vec<EnvFileEntry>, String> {
    tauri::async_runtime::spawn_blocking(move || env_file_read(&path))
        .await
        .map_err(|e| format!("secrets_env_file_read join failed: {e}"))?
}

#[tauri::command]
pub async fn secrets_env_file_write(
    path: String,
    entries: Vec<EnvFileEntry>,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || env_file_write(&path, &entries))
        .await
        .map_err(|e| format!("secrets_env_file_write join failed: {e}"))?
}

/// Agent-facing environment catalogue. Never returns a value.
pub async fn agent_env(
    app: &AppHandle,
    project_dir: Option<&str>,
    args: &serde_json::Value,
) -> Result<String, String> {
    let op = args
        .get("op")
        .and_then(|value| value.as_str())
        .unwrap_or("list");
    match op {
        "list" => {
            let keys = env_keys(app, project_dir)?;
            if keys.is_empty() {
                return Ok(
                    "No environment keys are stored. The user can add them in Settings → Servers & Secrets → Environment vault."
                        .to_string(),
                );
            }
            Ok(format!(
                "Environment keys (values are injected into run_command/code_mode; they never enter the prompt):\n{}",
                keys.iter()
                    .map(|key| format!(
                        "- {} [{}] {}",
                        key.key,
                        key.scope,
                        if key.has_value { "filled" } else { "empty" }
                    ))
                    .collect::<Vec<_>>()
                    .join("\n")
            ))
        }
        "has" | "check" => {
            let key = args
                .get("key")
                .and_then(|value| value.as_str())
                .filter(|key| !key.trim().is_empty())
                .ok_or("env has requires 'key'")?;
            let keys = env_keys(app, project_dir)?;
            match keys.into_iter().find(|entry| entry.key == key.trim()) {
                Some(entry) => Ok(format!(
                    "{} is present [{}] and {}.",
                    entry.key,
                    entry.scope,
                    if entry.has_value { "filled" } else { "empty" }
                )),
                None => Ok(format!("{} is not present in this project.", key.trim())),
            }
        }
        other => Err(format!("Unknown env op '{other}'. Use list or has.")),
    }
}

pub fn set(
    app: &AppHandle,
    key: &str,
    value: &str,
    scope: &str,
    project_dir: Option<String>,
) -> Result<SecretEntry, String> {
    let key = key.trim();
    if !valid_key(key) {
        return Err(
            "Use an environment-style key: letters, digits and _, starting with a letter or _."
                .to_string(),
        );
    }
    if value.trim().is_empty() {
        return Err("A secret cannot be empty.".to_string());
    }
    let scope = match scope {
        "global" | "project" => scope,
        _ => return Err("Secret scope must be global or project.".to_string()),
    };
    let project_dir = if scope == "project" {
        Some(
            project_dir
                .filter(|p| !p.trim().is_empty())
                .ok_or("A project secret needs a project directory.")?,
        )
    } else {
        None
    };
    let conn = db_conn(app)?;
    let encrypted = crate::db::encrypt_content(value);
    let now = chrono::Utc::now().timestamp_millis();
    let existing: Option<String> = conn
        .query_row(
            "SELECT id FROM app_secrets
             WHERE scope = ?1 AND ifnull(project_dir, '') = ifnull(?2, '') AND key = ?3",
            params![scope, project_dir, key],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    let id = existing.unwrap_or_else(|| format!("sec-{}", uuid::Uuid::new_v4()));
    conn.execute(
        "INSERT INTO app_secrets (id, key, value_encrypted, scope, project_dir, updated_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT(id) DO UPDATE SET
           key = excluded.key,
           value_encrypted = excluded.value_encrypted,
           scope = excluded.scope,
           project_dir = excluded.project_dir,
           updated_at_ms = excluded.updated_at_ms",
        params![id, key, encrypted, scope, project_dir, now],
    )
    .map_err(|e| e.to_string())?;
    entry_by_id(app, &id)?
        .map(|(entry, _)| entry)
        .ok_or_else(|| "secret was not persisted".to_string())
}

#[tauri::command]
pub async fn secrets_list(
    app_handle: AppHandle,
    scope: Option<String>,
    project_dir: Option<String>,
) -> Result<Vec<SecretEntry>, String> {
    tauri::async_runtime::spawn_blocking(move || list(&app_handle, scope, project_dir))
        .await
        .map_err(|e| format!("secrets_list join failed: {e}"))?
}

#[tauri::command]
pub async fn secrets_set(
    app_handle: AppHandle,
    key: String,
    value: String,
    scope: String,
    project_dir: Option<String>,
) -> Result<SecretEntry, String> {
    tauri::async_runtime::spawn_blocking(move || {
        set(&app_handle, &key, &value, &scope, project_dir)
    })
    .await
    .map_err(|e| format!("secrets_set join failed: {e}"))?
}

#[tauri::command]
pub async fn secrets_delete(app_handle: AppHandle, id: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let conn = db_conn(&app_handle)?;
        conn.execute("DELETE FROM app_secrets WHERE id = ?1", params![id])
            .map(|_| ())
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("secrets_delete join failed: {e}"))?
}

#[tauri::command]
pub async fn secrets_reveal(app_handle: AppHandle, id: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        entry_by_id(&app_handle, &id)?
            .map(|(_, value)| value)
            .ok_or_else(|| "Secret not found".to_string())
    })
    .await
    .map_err(|e| format!("secrets_reveal join failed: {e}"))?
}

/// Import KEY=VALUE pairs from a `.env` file into the encrypted store. The file
/// itself is not copied into the project and values are never logged.
#[tauri::command]
pub async fn secrets_import_env(
    app_handle: AppHandle,
    dir: String,
    scope: String,
    project_dir: Option<String>,
) -> Result<serde_json::Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let path = dir;
        let source = std::path::Path::new(&path);
        let file_name = source
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default();
        if !file_name.starts_with(".env") && !file_name.ends_with(".env") {
            return Err("Choose a .env file (for example .env or .env.local).".to_string());
        }
        let meta = std::fs::metadata(source).map_err(|e| format!("read {path}: {e}"))?;
        if meta.len() > 1024 * 1024 {
            return Err("The .env file is larger than 1 MB.".to_string());
        }
        let raw = std::fs::read_to_string(source).map_err(|e| format!("read {path}: {e}"))?;
        let raw = raw.trim_start_matches('\u{feff}');
        let mut imported = 0usize;
        let mut skipped = 0usize;
        let mut errors: Vec<String> = Vec::new();
        for (index, line) in raw.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                skipped += 1;
                continue;
            };
            let key = key.trim().trim_start_matches("export ").trim();
            let value = value.trim().trim_matches('"').trim_matches('\'');
            if !valid_key(key) {
                skipped += 1;
                continue;
            }
            match set(&app_handle, key, value, &scope, project_dir.clone()) {
                Ok(_) => imported += 1,
                Err(e) => errors.push(format!("line {}: {e}", index + 1)),
            }
        }
        Ok(serde_json::json!({
            "imported": imported,
            "skipped": skipped,
            "errors": errors,
        }))
    })
    .await
    .map_err(|e| format!("secrets_import_env join failed: {e}"))?
}
