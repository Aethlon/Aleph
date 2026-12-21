//! Account cloud sync transport for the Aleph workspace.
//!
//! The desktop stays usable offline. Sync is an explicit authenticated push/pull
//! against the Aleph dashboard/backend using the linked device credential:
//!
//! - `POST {dashboard}/api/sync/push` with `{ schemaVersion, deviceId, snapshot }`
//! - `POST {dashboard}/api/sync/pull` with `{ schemaVersion, deviceId, cursor }`
//!
//! Secrets (provider keys, GitHub tokens, SSH keys, device credentials) are
//! never included in the snapshot. The payload is intentionally a clean JSON
//! envelope so the cloud workspace can reuse the same desktop UI models.

use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};

const SYNC_SCHEMA_VERSION: u32 = 1;
const REQUEST_TIMEOUT_SECS: u64 = 30;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudSyncStatus {
    pub linked: bool,
    pub endpoint: String,
    pub device_id: Option<String>,
    pub cursor: Option<String>,
    pub last_sync_ms: Option<i64>,
    pub last_error: Option<String>,
    pub pending_entities: usize,
    pub schema_version: u32,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudSyncResult {
    pub ok: bool,
    pub cursor: Option<String>,
    pub pushed_entities: usize,
    pub pulled_entities: usize,
    pub status: CloudSyncStatus,
    #[serde(default)]
    pub response: serde_json::Value,
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn endpoint() -> String {
    format!(
        "{}/api/sync",
        crate::network::aethlon_link::dashboard_base_url()
    )
}

fn ensure_tables(conn: &rusqlite::Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS cloud_sync_state (
            id INTEGER PRIMARY KEY CHECK (id = 1),
            cursor TEXT,
            last_sync_ms INTEGER,
            last_error TEXT
         );
         CREATE TABLE IF NOT EXISTS cloud_sync_outbox (
            seq INTEGER PRIMARY KEY AUTOINCREMENT,
            entity_type TEXT NOT NULL,
            entity_id TEXT NOT NULL,
            payload_json TEXT NOT NULL,
            created_at_ms INTEGER NOT NULL
         );",
    )
    .map_err(|e| e.to_string())
}

fn db_conn(app: &AppHandle) -> Result<crate::db::DbPooledConn, String> {
    let conn = crate::db::get_global_db_connection(app)?;
    ensure_tables(&conn)?;
    Ok(conn)
}

fn read_state(conn: &rusqlite::Connection) -> (Option<String>, Option<i64>, Option<String>) {
    conn.query_row(
        "SELECT cursor, last_sync_ms, last_error FROM cloud_sync_state WHERE id = 1",
        [],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )
    .unwrap_or((None, None, None))
}

fn write_state(
    conn: &rusqlite::Connection,
    cursor: Option<&str>,
    error: Option<&str>,
) -> Result<(), String> {
    conn.execute(
        "INSERT INTO cloud_sync_state (id, cursor, last_sync_ms, last_error)
         VALUES (1, ?1, ?2, ?3)
         ON CONFLICT(id) DO UPDATE SET
            cursor = COALESCE(excluded.cursor, cloud_sync_state.cursor),
            last_sync_ms = excluded.last_sync_ms,
            last_error = excluded.last_error",
        rusqlite::params![cursor, now_ms(), error],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

fn pending_count(conn: &rusqlite::Connection) -> usize {
    conn.query_row("SELECT COUNT(*) FROM cloud_sync_outbox", [], |row| {
        row.get::<_, i64>(0)
    })
    .unwrap_or(0)
    .max(0) as usize
}

pub fn status(app: &AppHandle) -> Result<CloudSyncStatus, String> {
    let conn = db_conn(app)?;
    let (cursor, last_sync_ms, last_error) = read_state(&conn);
    let auth = crate::network::aethlon_link::linked_sync_auth(app)?;
    Ok(CloudSyncStatus {
        linked: auth.is_some(),
        endpoint: endpoint(),
        device_id: auth.map(|(device_id, _)| device_id),
        cursor,
        last_sync_ms,
        last_error,
        pending_entities: pending_count(&conn),
        schema_version: SYNC_SCHEMA_VERSION,
    })
}

fn table_exists(conn: &rusqlite::Connection, name: &str) -> bool {
    conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
        rusqlite::params![name],
        |row| row.get::<_, i64>(0),
    )
    .map(|count| count > 0)
    .unwrap_or(false)
}

fn collect_bots(conn: &rusqlite::Connection) -> Vec<serde_json::Value> {
    if !table_exists(conn, "haru_bots") {
        return Vec::new();
    }
    let _ = crate::agent::bots::ensure_bot_schema(conn);
    let Ok(mut stmt) = conn.prepare(
        "SELECT id, name, persona, kind, provider, model, effort, variant,
                fallback_models, dir, thread_id, max_turns, enabled, created_at_ms,
                updated_at_ms, last_run_at_ms, avatar, memory_enabled, memory_notes,
                permission_level, allowed_tools, denied_tools
         FROM haru_bots ORDER BY updated_at_ms DESC",
    ) else {
        return Vec::new();
    };
    let Ok(rows) = stmt.query_map([], |row| {
        Ok(serde_json::json!({
            "id": row.get::<_, String>(0)?,
            "name": row.get::<_, String>(1)?,
            "persona": row.get::<_, String>(2)?,
            "kind": row.get::<_, String>(3)?,
            "provider": row.get::<_, Option<String>>(4)?,
            "model": row.get::<_, Option<String>>(5)?,
            "effort": row.get::<_, Option<String>>(6)?,
            "variant": row.get::<_, Option<String>>(7)?,
            "fallbackModels": row.get::<_, String>(8)?,
            "dir": row.get::<_, String>(9)?,
            "threadId": row.get::<_, Option<String>>(10)?,
            "maxTurns": row.get::<_, Option<i64>>(11)?,
            "enabled": row.get::<_, i64>(12)? != 0,
            "createdAtMs": row.get::<_, i64>(13)?,
            "updatedAtMs": row.get::<_, i64>(14)?,
            "lastRunAtMs": row.get::<_, Option<i64>>(15)?,
            "avatar": row.get::<_, String>(16)?,
            "memoryEnabled": row.get::<_, i64>(17)? != 0,
            "memoryNotes": row.get::<_, String>(18)?,
            "permissionLevel": row.get::<_, String>(19)?,
            "allowedTools": row.get::<_, String>(20)?,
            "deniedTools": row.get::<_, String>(21)?,
        }))
    }) else {
        return Vec::new();
    };
    rows.flatten().collect()
}

fn collect_workspaces(conn: &rusqlite::Connection) -> Vec<serde_json::Value> {
    if !table_exists(conn, "haru_workspaces") {
        return Vec::new();
    }
    let Ok(mut stmt) = conn.prepare(
        "SELECT id, name, path, is_default, created_at_ms FROM haru_workspaces ORDER BY created_at_ms ASC",
    ) else {
        return Vec::new();
    };
    let Ok(rows) = stmt.query_map([], |row| {
        Ok(serde_json::json!({
            "id": row.get::<_, String>(0)?,
            "name": row.get::<_, String>(1)?,
            "path": row.get::<_, String>(2)?,
            "isDefault": row.get::<_, i64>(3)? != 0,
            "createdAtMs": row.get::<_, i64>(4)?,
        }))
    }) else {
        return Vec::new();
    };
    rows.flatten().collect()
}

fn collect_shared_memories(conn: &rusqlite::Connection) -> Vec<serde_json::Value> {
    if !table_exists(conn, "shared_memories") {
        return Vec::new();
    }
    let Ok(mut stmt) = conn.prepare(
        "SELECT id, scope, title, body, source_project_id, source_project_path,
                visibility, tags, created_at, updated_at, approved_at
         FROM shared_memories ORDER BY updated_at DESC LIMIT 500",
    ) else {
        return Vec::new();
    };
    let Ok(rows) = stmt.query_map([], |row| {
        Ok(serde_json::json!({
            "id": row.get::<_, String>(0)?,
            "scope": row.get::<_, String>(1)?,
            "title": row.get::<_, String>(2)?,
            "body": row.get::<_, String>(3)?,
            "sourceProjectId": row.get::<_, String>(4)?,
            "sourceProjectPath": row.get::<_, Option<String>>(5)?,
            "visibility": row.get::<_, String>(6)?,
            "tags": row.get::<_, String>(7)?,
            "createdAt": row.get::<_, i64>(8)?,
            "updatedAt": row.get::<_, i64>(9)?,
            "approvedAt": row.get::<_, Option<i64>>(10)?,
        }))
    }) else {
        return Vec::new();
    };
    rows.flatten().collect()
}

fn collect_project_threads(app: &AppHandle) -> Vec<serde_json::Value> {
    let Ok(app_data) = app.path().app_data_dir() else {
        return Vec::new();
    };
    let projects_dir: PathBuf = app_data.join("projects");
    let Ok(entries) = fs::read_dir(&projects_dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let db_path = entry.path().join("haru.db");
        if !db_path.is_file() {
            continue;
        }
        let Ok(conn) = rusqlite::Connection::open(&db_path) else {
            continue;
        };
        if !table_exists(&conn, "agent_events") {
            continue;
        }
        let dir = fs::read_to_string(entry.path().join("project_info.json"))
            .ok()
            .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
            .and_then(|value| {
                value
                    .get("path")
                    .and_then(|p| p.as_str())
                    .map(str::to_string)
            })
            .unwrap_or_default();
        let Ok(mut stmt) = conn.prepare(
            "SELECT session_id, seq, kind, payload, created_at
             FROM agent_events
             WHERE kind IN ('session.meta', 'chat.turn')
             ORDER BY id DESC LIMIT 2000",
        ) else {
            continue;
        };
        let Ok(rows) = stmt.query_map([], |row| {
            Ok(serde_json::json!({
                "sessionId": row.get::<_, String>(0)?,
                "seq": row.get::<_, i64>(1)?,
                "kind": row.get::<_, String>(2)?,
                "payload": row.get::<_, String>(3)?,
                "createdAt": row.get::<_, String>(4)?,
            }))
        }) else {
            continue;
        };
        let events: Vec<_> = rows.flatten().collect();
        if !events.is_empty() {
            out.push(serde_json::json!({ "dir": dir, "events": events }));
        }
    }
    out
}

/// Build the core workspace snapshot. No credentials or provider secrets are
/// ever included.
pub fn export_snapshot(app: &AppHandle) -> Result<serde_json::Value, String> {
    let conn = db_conn(app)?;
    let auth = crate::network::aethlon_link::linked_sync_auth(app)?;
    Ok(serde_json::json!({
        "schemaVersion": SYNC_SCHEMA_VERSION,
        "generatedAtMs": now_ms(),
        "deviceId": auth.as_ref().map(|(device_id, _)| device_id.clone()),
        "workspaces": collect_workspaces(&conn),
        "bots": collect_bots(&conn),
        "sharedMemories": collect_shared_memories(&conn),
        "projects": collect_project_threads(app),
    }))
}

fn count_snapshot_entities(snapshot: &serde_json::Value) -> usize {
    let mut count = 0;
    for key in ["workspaces", "bots", "sharedMemories", "projects"] {
        if let Some(array) = snapshot.get(key).and_then(|value| value.as_array()) {
            count += array.len();
        }
    }
    count
}

fn client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(REQUEST_TIMEOUT_SECS))
        .user_agent(format!("aleph-desktop/{}", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| format!("Could not create sync HTTP client: {e}"))
}

fn auth_required(app: &AppHandle) -> Result<(String, String), String> {
    crate::network::aethlon_link::linked_sync_auth(app)?.ok_or_else(|| {
        "Link this device to your Aleph account in Settings -> Remote before syncing.".to_string()
    })
}

#[tauri::command]
pub fn cloud_sync_status_cmd(app: AppHandle) -> Result<CloudSyncStatus, String> {
    status(&app)
}

#[tauri::command]
pub fn cloud_sync_snapshot(app: AppHandle) -> Result<serde_json::Value, String> {
    export_snapshot(&app)
}

/// Push the current core workspace snapshot to the Aleph cloud backend.
#[tauri::command]
pub async fn cloud_sync_push(app: AppHandle) -> Result<CloudSyncResult, String> {
    let (device_id, credential) = auth_required(&app)?;
    let snapshot = export_snapshot(&app)?;
    let pushed_entities = count_snapshot_entities(&snapshot);
    let base = crate::network::aethlon_link::dashboard_base_url();
    let url = format!("{base}/api/sync/push");
    let response = client()?
        .post(&url)
        .header("Authorization", format!("Bearer {credential}"))
        .header("X-Aleph-Device-Id", &device_id)
        .json(&serde_json::json!({
            "schemaVersion": SYNC_SCHEMA_VERSION,
            "deviceId": device_id,
            "snapshot": snapshot,
        }))
        .send()
        .await
        .map_err(|error| format!("Cloud sync push failed: {error}"))?;
    let status_code = response.status();
    let body_text = response.text().await.unwrap_or_default();
    let body: serde_json::Value =
        serde_json::from_str(&body_text).unwrap_or(serde_json::Value::Null);
    if !status_code.is_success() {
        let message = body
            .get("error")
            .or_else(|| body.get("message"))
            .and_then(|value| value.as_str())
            .unwrap_or(body_text.as_str())
            .trim()
            .to_string();
        let conn = db_conn(&app)?;
        let _ = write_state(&conn, None, Some(&message));
        return Err(format!(
            "Cloud sync push rejected ({status_code}): {message}"
        ));
    }
    let cursor = body
        .get("cursor")
        .and_then(|value| value.as_str())
        .map(str::to_string);
    let conn = db_conn(&app)?;
    write_state(&conn, cursor.as_deref(), None)?;
    let status = status(&app)?;
    Ok(CloudSyncResult {
        ok: true,
        cursor,
        pushed_entities,
        pulled_entities: 0,
        status,
        response: body,
    })
}

/// Pull remote changes for the linked account.
#[tauri::command]
pub async fn cloud_sync_pull(app: AppHandle) -> Result<CloudSyncResult, String> {
    let (device_id, credential) = auth_required(&app)?;
    let conn = db_conn(&app)?;
    let (cursor, _, _) = read_state(&conn);
    let base = crate::network::aethlon_link::dashboard_base_url();
    let url = format!("{base}/api/sync/pull");
    let response = client()?
        .post(&url)
        .header("Authorization", format!("Bearer {credential}"))
        .header("X-Aleph-Device-Id", &device_id)
        .json(&serde_json::json!({
            "schemaVersion": SYNC_SCHEMA_VERSION,
            "deviceId": device_id,
            "cursor": cursor,
        }))
        .send()
        .await
        .map_err(|error| format!("Cloud sync pull failed: {error}"))?;
    let status_code = response.status();
    let body_text = response.text().await.unwrap_or_default();
    let body: serde_json::Value =
        serde_json::from_str(&body_text).unwrap_or(serde_json::Value::Null);
    if !status_code.is_success() {
        let message = body
            .get("error")
            .or_else(|| body.get("message"))
            .and_then(|value| value.as_str())
            .unwrap_or(body_text.as_str())
            .trim()
            .to_string();
        let _ = write_state(&conn, None, Some(&message));
        return Err(format!(
            "Cloud sync pull rejected ({status_code}): {message}"
        ));
    }
    let next_cursor = body
        .get("cursor")
        .and_then(|value| value.as_str())
        .map(str::to_string)
        .or(cursor);
    let pulled_entities = body
        .get("entities")
        .and_then(|value| value.as_array())
        .map(|items| items.len())
        .unwrap_or(0);
    write_state(&conn, next_cursor.as_deref(), None)?;
    let status = status(&app)?;
    Ok(CloudSyncResult {
        ok: true,
        cursor: next_cursor,
        pushed_entities: 0,
        pulled_entities,
        status,
        response: body,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_snapshot_entities_without_secrets() {
        let snapshot = serde_json::json!({
            "bots": [{ "id": "b1" }],
            "workspaces": [{ "id": "default" }, { "id": "w2" }],
            "projects": [],
        });
        assert_eq!(count_snapshot_entities(&snapshot), 3);
    }
}
