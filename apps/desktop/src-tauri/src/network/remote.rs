//! Remote/server mode: paired-client credentials and the browser console.
//!
//! The HTTP server lives on loopback in `daemon.rs`; this module owns the
//! credential that makes it safe to expose beyond the desktop UI and the
//! self-contained console a paired device loads. Tokens are returned once and
//! only their SHA-256 digest is stored, so a leaked database cannot be replayed
//! against the API.

use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tauri::AppHandle;

/// A client the user has paired with this machine. `token_hint` is the last
/// six characters of the token, enough to tell two pairings apart.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemoteClientInfo {
    pub id: String,
    pub label: String,
    pub token_hint: String,
    pub created_at_ms: i64,
    pub last_seen_at_ms: Option<i64>,
    pub revoked_at_ms: Option<i64>,
}

/// Returned exactly once, when the pairing is created.
#[derive(Debug, Clone, Serialize)]
pub struct RemotePairing {
    pub client: RemoteClientInfo,
    pub token: String,
}

/// One durable conversation, grouped by `thread_id`.
#[derive(Debug, Clone, Serialize)]
pub struct RemoteThread {
    pub thread_id: String,
    pub project_dir: String,
    pub status: String,
    pub updated_at_ms: u64,
    pub latest_prompt: String,
    pub session_count: usize,
    pub session_ids: Vec<String>,
}

pub fn hash_token(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

fn new_token() -> String {
    format!("haru_remote_{}", uuid::Uuid::new_v4().simple().to_string())
}

fn db_conn(app: &AppHandle) -> Result<crate::db::DbPooledConn, String> {
    let conn = crate::db::get_global_db_connection(app)?;
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS remote_clients (
           id TEXT PRIMARY KEY,
           label TEXT NOT NULL,
           token_hash TEXT NOT NULL UNIQUE,
           token_hint TEXT NOT NULL,
           created_at_ms INTEGER NOT NULL,
           last_seen_at_ms INTEGER,
           revoked_at_ms INTEGER
         );",
    )
    .map_err(|e| e.to_string())?;
    Ok(conn)
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

pub fn create_pairing(app: &AppHandle, label: &str) -> Result<RemotePairing, String> {
    let label = label.trim();
    if label.is_empty() {
        return Err("Give the paired device a name".to_string());
    }
    let token = new_token();
    let hint = token
        .chars()
        .rev()
        .take(6)
        .collect::<String>()
        .chars()
        .rev()
        .collect::<String>();
    let client = RemoteClientInfo {
        id: format!("remote-{}", uuid::Uuid::new_v4()),
        label: label.to_string(),
        token_hint: hint,
        created_at_ms: now_ms(),
        last_seen_at_ms: None,
        revoked_at_ms: None,
    };
    let conn = db_conn(app)?;
    conn.execute(
        "INSERT INTO remote_clients
           (id, label, token_hash, token_hint, created_at_ms, last_seen_at_ms, revoked_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, NULL, NULL)",
        params![
            &client.id,
            &client.label,
            hash_token(&token),
            &client.token_hint,
            client.created_at_ms
        ],
    )
    .map_err(|e| e.to_string())?;
    Ok(RemotePairing { client, token })
}

pub fn list_pairings(app: &AppHandle) -> Result<Vec<RemoteClientInfo>, String> {
    let conn = db_conn(app)?;
    let mut stmt = conn
        .prepare(
            "SELECT id, label, token_hint, created_at_ms, last_seen_at_ms, revoked_at_ms
             FROM remote_clients ORDER BY created_at_ms DESC",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |row| {
            Ok(RemoteClientInfo {
                id: row.get(0)?,
                label: row.get(1)?,
                token_hint: row.get(2)?,
                created_at_ms: row.get(3)?,
                last_seen_at_ms: row.get(4)?,
                revoked_at_ms: row.get(5)?,
            })
        })
        .map_err(|e| e.to_string())?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())
}

pub fn revoke_pairing(app: &AppHandle, id: &str) -> Result<(), String> {
    let conn = db_conn(app)?;
    let changed = conn
        .execute(
            "UPDATE remote_clients SET revoked_at_ms = ?2
             WHERE id = ?1 AND revoked_at_ms IS NULL",
            params![id, now_ms()],
        )
        .map_err(|e| e.to_string())?;
    if changed == 0 {
        return Err("That pairing is already revoked or does not exist".to_string());
    }
    Ok(())
}

/// Verify a bearer token and record its last use.
pub fn verify_token(app: &AppHandle, token: &str) -> Result<bool, String> {
    let token = token.trim();
    if token.is_empty() {
        return Ok(false);
    }
    let conn = db_conn(app)?;
    let id: Option<String> = conn
        .query_row(
            "SELECT id FROM remote_clients
             WHERE token_hash = ?1 AND revoked_at_ms IS NULL",
            params![hash_token(token)],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    let Some(id) = id else {
        return Ok(false);
    };
    // Polling clients hit this on every request; record presence at most once
    // every 30s so a 5s refresh does not turn reads into a write storm.
    let now = now_ms();
    let _ = conn.execute(
        "UPDATE remote_clients SET last_seen_at_ms = ?2
         WHERE id = ?1 AND (last_seen_at_ms IS NULL OR last_seen_at_ms < ?3)",
        params![id, now, now - 30_000],
    );
    Ok(true)
}

pub fn active_client_count(app: &AppHandle) -> Result<usize, String> {
    let conn = db_conn(app)?;
    let count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM remote_clients WHERE revoked_at_ms IS NULL",
            [],
            |row| row.get(0),
        )
        .map_err(|e| e.to_string())?;
    Ok(count.max(0) as usize)
}

/// Group flat session rows into threads. Pure so the projection is testable
/// without a database; `harness_list_sessions` is the only source of truth.
pub fn group_threads(sessions: &[serde_json::Value]) -> Vec<RemoteThread> {
    use std::collections::HashMap;

    let mut grouped: HashMap<String, RemoteThread> = HashMap::new();
    for session in sessions {
        let session_id = session
            .get("session_id")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string();
        if session_id.is_empty() {
            continue;
        }
        let thread_id = session
            .get("thread_id")
            .and_then(|v| v.as_str())
            .filter(|v| !v.is_empty())
            .unwrap_or(&session_id)
            .to_string();
        let dir = session
            .get("dir")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string();
        let status = session
            .get("status")
            .and_then(|v| v.as_str())
            .unwrap_or("unknown")
            .to_string();
        let prompt = session
            .get("prompt")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string();
        let started = session
            .get("started_at_ms")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);

        let entry = grouped
            .entry(thread_id.clone())
            .or_insert_with(|| RemoteThread {
                thread_id,
                project_dir: dir.clone(),
                status: status.clone(),
                updated_at_ms: started,
                latest_prompt: prompt.clone(),
                session_count: 0,
                session_ids: Vec::new(),
            });
        let is_latest = started >= entry.updated_at_ms;
        entry.updated_at_ms = entry.updated_at_ms.max(started);
        entry.session_count += 1;
        entry.session_ids.push(session_id);
        // A live run outranks the status of any finished sibling.
        if status == "running" {
            entry.status = "running".to_string();
        } else if entry.status != "running" && is_latest {
            entry.status = status;
        }
        if is_latest {
            entry.latest_prompt = prompt;
        }
        if entry.project_dir.is_empty() {
            entry.project_dir = dir;
        }
    }

    let mut threads: Vec<RemoteThread> = grouped.into_values().collect();
    threads.sort_by(|a, b| b.updated_at_ms.cmp(&a.updated_at_ms));
    threads
}

/* ------------------------------------------------------------------------- */
/* Tauri commands                                                            */
/* ------------------------------------------------------------------------- */

#[tauri::command]
pub fn remote_pair_create(app_handle: AppHandle, label: String) -> Result<RemotePairing, String> {
    create_pairing(&app_handle, &label)
}

#[tauri::command]
pub fn remote_pair_list(app_handle: AppHandle) -> Result<Vec<RemoteClientInfo>, String> {
    list_pairings(&app_handle)
}

#[tauri::command]
pub fn remote_pair_revoke(app_handle: AppHandle, id: String) -> Result<(), String> {
    revoke_pairing(&app_handle, &id)
}

#[tauri::command]
pub async fn remote_server_start(
    app_handle: AppHandle,
    port: u16,
    lan: Option<bool>,
) -> Result<crate::network::DaemonStatus, String> {
    crate::network::daemon::start_daemon_server(app_handle, port, lan.unwrap_or(false)).await
}

#[tauri::command]
pub async fn remote_server_stop() -> Result<(), String> {
    crate::network::daemon::stop_daemon_server().await
}

#[tauri::command]
pub fn remote_server_status(app_handle: AppHandle) -> Result<serde_json::Value, String> {
    crate::network::daemon::daemon_status_json(&app_handle)
}

/// The browser/PWA console served at `/remote`. Kept dependency-free so a
/// phone or another machine needs nothing but a browser and one pairing token.
pub const REMOTE_CONSOLE_HTML: &str = include_str!("../../../src/lib/remote/remoteConsole.html");
pub const REMOTE_MANIFEST: &str = include_str!("../../../src/lib/remote/remoteManifest.json");
pub const REMOTE_SERVICE_WORKER: &str =
    include_str!("../../../src/lib/remote/remoteServiceWorker.js");
pub const REMOTE_ICON: &str = include_str!("../../../src/lib/remote/remoteIcon.svg");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_hash_is_deterministic_and_not_the_token() {
        let token = "haru_remote_test_token";
        let first = hash_token(token);
        assert_eq!(first, hash_token(token));
        assert_eq!(first.len(), 64);
        assert!(!first.contains(token));
        assert_ne!(first, hash_token("haru_remote_other"));
    }

    #[test]
    fn threads_group_by_thread_and_prefer_running_status() {
        let sessions = vec![
            serde_json::json!({
                "session_id": "s1", "thread_id": "t1", "dir": "/repo",
                "status": "completed", "prompt": "first", "started_at_ms": 10
            }),
            serde_json::json!({
                "session_id": "s2", "thread_id": "t1", "dir": "/repo",
                "status": "running", "prompt": "second", "started_at_ms": 20
            }),
            serde_json::json!({
                "session_id": "s3", "dir": "/repo",
                "status": "completed", "prompt": "own thread", "started_at_ms": 15
            }),
        ];
        let threads = group_threads(&sessions);
        assert_eq!(threads.len(), 2);
        let t1 = threads.iter().find(|t| t.thread_id == "t1").unwrap();
        assert_eq!(t1.session_count, 2);
        assert_eq!(t1.latest_prompt, "second");
        assert_eq!(t1.status, "running");
        assert_eq!(t1.updated_at_ms, 20);
        let own = threads.iter().find(|t| t.thread_id == "s3").unwrap();
        assert_eq!(own.session_count, 1);
    }

    #[test]
    fn a_live_run_stays_running_even_if_a_sibling_finished_later() {
        let sessions = vec![
            serde_json::json!({
                "session_id": "s1", "thread_id": "t1", "dir": "/repo",
                "status": "running", "prompt": "live", "started_at_ms": 10
            }),
            serde_json::json!({
                "session_id": "s2", "thread_id": "t1", "dir": "/repo",
                "status": "completed", "prompt": "finished", "started_at_ms": 30
            }),
        ];
        let threads = group_threads(&sessions);
        assert_eq!(threads.len(), 1);
        assert_eq!(threads[0].status, "running");
    }

    #[test]
    fn pwa_manifest_and_shell_assets_are_present() {
        let manifest: serde_json::Value =
            serde_json::from_str(REMOTE_MANIFEST).expect("manifest JSON");
        assert_eq!(manifest["display"], "standalone");
        assert_eq!(manifest["start_url"], "./");
        assert_eq!(manifest["scope"], "./");
        assert_eq!(manifest["icons"][0]["src"], "icon.svg");
        assert!(REMOTE_SERVICE_WORKER.contains("haru-remote-v7"));
        assert!(REMOTE_SERVICE_WORKER.contains("startsWith(API_ROOT)"));
        assert!(REMOTE_ICON.contains("<svg"));
    }
}
