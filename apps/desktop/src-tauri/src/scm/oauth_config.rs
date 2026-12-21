//! GitHub OAuth app configuration for the local Aleph backend.
//!
//! The desktop can use a shared/brokered Aleph OAuth app without asking every
//! user to paste a Client ID. The Client ID and optional Client Secret are
//! stored in the global database (secret encrypted with the app key), with
//! environment overrides for managed/cloud deployments.

use serde::Serialize;
use tauri::AppHandle;

const DEFAULT_DASHBOARD_URL: &str = "https://aleph.aethlon.xyz";

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GitHubOAuthConfig {
    pub configured: bool,
    pub client_id: Option<String>,
    pub client_secret_set: bool,
    pub callback_url: String,
    pub source: Option<String>,
    pub authorize_url: String,
    pub device_code_url: String,
    pub token_url: String,
}

fn ensure_tables(conn: &rusqlite::Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS scm_oauth_configs (
            provider TEXT PRIMARY KEY,
            client_id TEXT NOT NULL,
            client_secret_encrypted TEXT NOT NULL DEFAULT '',
            updated_at_ms INTEGER NOT NULL
         );",
    )
    .map_err(|e| e.to_string())
}

fn db_conn(app: &AppHandle) -> Result<crate::db::DbPooledConn, String> {
    let conn = crate::db::get_global_db_connection(app)?;
    ensure_tables(&conn)?;
    Ok(conn)
}

fn dashboard_base() -> String {
    std::env::var("ALEPH_DASHBOARD_URL")
        .ok()
        .map(|value| value.trim().trim_end_matches('/').to_string())
        .filter(|value| value.starts_with("https://") || value.starts_with("http://"))
        .unwrap_or_else(|| DEFAULT_DASHBOARD_URL.to_string())
}

fn callback_url() -> String {
    std::env::var("HARU_GITHUB_OAUTH_CALLBACK_URL")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| format!("{}/api/integrations/github/callback", dashboard_base()))
}

fn env_client_id() -> Option<(String, &'static str)> {
    for key in ["HARU_GITHUB_OAUTH_CLIENT_ID", "GITHUB_OAUTH_CLIENT_ID"] {
        if let Ok(value) = std::env::var(key) {
            let trimmed = value.trim();
            if !trimmed.is_empty() {
                return Some((trimmed.to_string(), key));
            }
        }
    }
    None
}

fn env_client_secret() -> Option<String> {
    for key in [
        "HARU_GITHUB_OAUTH_CLIENT_SECRET",
        "GITHUB_OAUTH_CLIENT_SECRET",
    ] {
        if let Ok(value) = std::env::var(key) {
            let trimmed = value.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

fn stored_row(app: &AppHandle) -> Result<Option<(String, String)>, String> {
    let conn = db_conn(app)?;
    let row = conn
        .query_row(
            "SELECT client_id, client_secret_encrypted FROM scm_oauth_configs WHERE provider = 'github'",
            [],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        )
        .ok();
    Ok(row)
}

pub fn get_config(app: &AppHandle) -> Result<GitHubOAuthConfig, String> {
    let stored = stored_row(app)?;
    let env_id = env_client_id();
    let stored_id = stored
        .as_ref()
        .map(|(id, _)| id.trim().to_string())
        .filter(|id| !id.is_empty());
    let (client_id, source) = if let Some((id, key)) = env_id {
        (Some(id), Some(key.to_string()))
    } else if let Some(id) = stored_id {
        (Some(id), Some("stored".to_string()))
    } else {
        (None, None)
    };
    let stored_secret = stored
        .as_ref()
        .map(|(_, secret)| !secret.trim().is_empty())
        .unwrap_or(false);
    let callback = callback_url();
    Ok(GitHubOAuthConfig {
        configured: client_id.is_some(),
        client_id,
        client_secret_set: env_client_secret().is_some() || stored_secret,
        callback_url: callback,
        source,
        authorize_url: "https://github.com/login/oauth/authorize".to_string(),
        device_code_url: "https://github.com/login/device/code".to_string(),
        token_url: "https://github.com/login/oauth/access_token".to_string(),
    })
}

pub fn set_config(
    app: &AppHandle,
    client_id: &str,
    client_secret: Option<&str>,
) -> Result<GitHubOAuthConfig, String> {
    let clean_id = client_id.trim();
    if clean_id.is_empty() {
        return Err("GitHub OAuth Client ID cannot be empty.".to_string());
    }
    if clean_id.len() > 256 || clean_id.chars().any(char::is_control) {
        return Err("GitHub OAuth Client ID is invalid.".to_string());
    }
    let conn = db_conn(app)?;
    let existing_secret: String = conn
        .query_row(
            "SELECT client_secret_encrypted FROM scm_oauth_configs WHERE provider = 'github'",
            [],
            |row| row.get(0),
        )
        .unwrap_or_default();
    let secret_encrypted = match client_secret
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        Some(secret) => crate::db::encrypt_content(secret),
        None => existing_secret,
    };
    conn.execute(
        "INSERT INTO scm_oauth_configs (provider, client_id, client_secret_encrypted, updated_at_ms)
         VALUES ('github', ?1, ?2, ?3)
         ON CONFLICT(provider) DO UPDATE SET
            client_id = excluded.client_id,
            client_secret_encrypted = excluded.client_secret_encrypted,
            updated_at_ms = excluded.updated_at_ms",
        rusqlite::params![
            clean_id,
            secret_encrypted,
            chrono::Utc::now().timestamp_millis()
        ],
    )
    .map_err(|e| e.to_string())?;
    get_config(app)
}

pub fn clear_config(app: &AppHandle) -> Result<GitHubOAuthConfig, String> {
    let conn = db_conn(app)?;
    conn.execute(
        "DELETE FROM scm_oauth_configs WHERE provider = 'github'",
        [],
    )
    .map_err(|e| e.to_string())?;
    get_config(app)
}

/// Resolve the OAuth Client ID for a device-flow start. Explicit UI input
/// wins, then environment variables, then the stored Aleph OAuth app.
pub fn resolve_client_id(explicit: Option<&str>) -> Result<String, String> {
    if let Some(id) = explicit.map(str::trim).filter(|value| !value.is_empty()) {
        return Ok(id.to_string());
    }
    if let Some((id, _)) = env_client_id() {
        return Ok(id);
    }
    if let Some(app) = crate::agent::permission_store::app_handle() {
        if let Ok(Some((id, _))) = stored_row(app) {
            let trimmed = id.trim();
            if !trimmed.is_empty() {
                return Ok(trimmed.to_string());
            }
        }
    }
    Err(
        "GitHub OAuth is not configured. Set the Aleph OAuth App Client ID in Settings -> Source Control (or HARU_GITHUB_OAUTH_CLIENT_ID)."
            .to_string(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_client_id_wins_and_empty_is_rejected() {
        assert_eq!(resolve_client_id(Some("  abc123 ")).unwrap(), "abc123");
        assert!(resolve_client_id(Some("   ")).is_err());
    }
}
