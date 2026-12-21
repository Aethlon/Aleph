//! Centralized secure credential broker for Source Control (GitHub, Vanta Origin,
//! and SSH/HTTPS transport).
//!
//! Security guarantees:
//! - Secrets (OAuth tokens, PATs, SSH passphrases) are encrypted at rest with
//!   HARU's AES-256-GCM key (`crate::db::encrypt_content`) inside global SQLite
//!   (`scm_provider_connections`) and optionally mirrored into Git's OS-native
//!   credential helper (`git credential approve`).
//! - `SecretValue` wraps sensitive strings with a custom `Debug` implementation
//!   that prints `[REDACTED]`.
//! - Frontend/IPC types only ever receive masked previews (`token_preview`),
//!   non-secret host/account metadata, and `connected` booleans.
//! - Subprocess Git transport never passes raw tokens in CLI arguments; it uses
//!   a transient per-invocation `GIT_ASKPASS` script fed via an environment
//!   variable and cleans up the script on drop.

use std::fmt;
use std::path::{Path, PathBuf};
use std::process::Command;

use rusqlite::{params, OptionalExtension};
use tauri::AppHandle;

use crate::scm::types::{ScmAuthKind, ScmAuthStatus, ScmProviderConnection, ScmProviderKind};

/// Wrapper around a raw credential that prevents accidental logging/Debug leaks.
#[derive(Clone, Default)]
pub struct SecretValue(String);

impl SecretValue {
    pub fn new(raw: String) -> Self {
        Self(raw)
    }

    pub fn expose(&self) -> &str {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.trim().is_empty()
    }
}

impl fmt::Debug for SecretValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}

fn db_conn() -> Result<crate::db::DbPooledConn, String> {
    let app = crate::agent::permission_store::app_handle()
        .ok_or_else(|| "HARU app handle not initialized".to_string())?;
    let conn = crate::db::get_global_db_connection(app)?;
    ensure_tables(&conn)?;
    Ok(conn)
}

pub fn db_conn_with_app(app: &AppHandle) -> Result<crate::db::DbPooledConn, String> {
    let conn = crate::db::get_global_db_connection(app)?;
    ensure_tables(&conn)?;
    Ok(conn)
}

pub fn ensure_tables(conn: &rusqlite::Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS scm_provider_connections (
            id TEXT PRIMARY KEY,
            provider TEXT NOT NULL,
            label TEXT NOT NULL,
            host TEXT NOT NULL,
            base_url TEXT NOT NULL,
            auth_kind TEXT NOT NULL,
            account TEXT,
            secret_encrypted TEXT NOT NULL DEFAULT '',
            ssh_key_path TEXT,
            scopes TEXT NOT NULL DEFAULT '[]',
            updated_at_ms INTEGER NOT NULL
         );
         CREATE UNIQUE INDEX IF NOT EXISTS idx_scm_provider_host
            ON scm_provider_connections (provider, host);",
    )
    .map_err(|e| e.to_string())
}

pub fn normalize_host(raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches('/');
    let stripped = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))
        .unwrap_or(trimmed);
    stripped
        .split('/')
        .next()
        .unwrap_or(stripped)
        .to_ascii_lowercase()
}

pub fn default_base_url(provider: ScmProviderKind, host: &str) -> String {
    let clean = host.trim().trim_end_matches('/');
    match provider {
        ScmProviderKind::Github => {
            if clean.is_empty() || clean == "github.com" || clean == "api.github.com" {
                "https://api.github.com".to_string()
            } else if clean.starts_with("http://") || clean.starts_with("https://") {
                format!("{clean}/api/v3")
            } else {
                format!("https://{clean}/api/v3")
            }
        }
        ScmProviderKind::Origin => {
            if clean.starts_with("http://") || clean.starts_with("https://") {
                clean.to_string()
            } else if clean.starts_with("localhost") || clean.starts_with("127.0.0.1") {
                format!("http://{clean}")
            } else {
                format!("https://{clean}")
            }
        }
        ScmProviderKind::Gitlab => {
            if clean.is_empty() || clean == "gitlab.com" {
                "https://gitlab.com/api/v4".to_string()
            } else if clean.starts_with("http://") || clean.starts_with("https://") {
                format!("{clean}/api/v4")
            } else {
                format!("https://{clean}/api/v4")
            }
        }
        ScmProviderKind::Custom => {
            if clean.starts_with("http://") || clean.starts_with("https://") {
                clean.to_string()
            } else {
                format!("https://{clean}")
            }
        }
    }
}

fn mask_secret(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let chars: Vec<char> = trimmed.chars().collect();
    if chars.len() <= 8 {
        return Some("••••••••".to_string());
    }
    let head: String = chars.iter().take(4).collect();
    let tail: String = chars.iter().skip(chars.len().saturating_sub(4)).collect();
    Some(format!("{head}…{tail}"))
}

fn row_to_connection(row: &rusqlite::Row<'_>) -> rusqlite::Result<ScmProviderConnection> {
    let provider = ScmProviderKind::parse(&row.get::<_, String>(1)?);
    let auth_kind = ScmAuthKind::parse(&row.get::<_, String>(5)?);
    let secret_encrypted: String = row.get(7)?;
    let decrypted = if secret_encrypted.is_empty() {
        String::new()
    } else {
        crate::db::decrypt_content(&secret_encrypted).unwrap_or_default()
    };
    let ssh_key_path: Option<String> = row.get(8)?;
    let scopes_json: String = row.get(9)?;
    let scopes: Vec<String> = serde_json::from_str(&scopes_json).unwrap_or_default();
    let connected = match auth_kind {
        ScmAuthKind::Ssh => ssh_key_path.as_ref().is_some_and(|p| !p.trim().is_empty()),
        _ => !decrypted.trim().is_empty(),
    };
    Ok(ScmProviderConnection {
        id: row.get(0)?,
        provider,
        label: row.get(2)?,
        host: row.get(3)?,
        base_url: row.get(4)?,
        auth_kind,
        account: row.get(6)?,
        connected,
        token_preview: mask_secret(&decrypted),
        ssh_key_path,
        scopes,
        updated_at_ms: row.get(10)?,
    })
}

pub fn list_connections() -> Result<Vec<ScmProviderConnection>, String> {
    let conn = db_conn()?;
    let mut stmt = conn
        .prepare(
            "SELECT id, provider, label, host, base_url, auth_kind, account, secret_encrypted, ssh_key_path, scopes, updated_at_ms
             FROM scm_provider_connections
             ORDER BY provider ASC, updated_at_ms DESC",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], row_to_connection)
        .map_err(|e| e.to_string())?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())
}

#[allow(clippy::too_many_arguments)]
pub fn save_connection(
    provider: ScmProviderKind,
    label: &str,
    host: &str,
    base_url: Option<&str>,
    auth_kind: ScmAuthKind,
    account: Option<&str>,
    secret: Option<&str>,
    ssh_key_path: Option<&str>,
    scopes: &[String],
) -> Result<ScmProviderConnection, String> {
    let clean_host = normalize_host(host);
    if clean_host.is_empty() {
        return Err("Host cannot be empty.".to_string());
    }
    let resolved_base = base_url
        .map(str::trim)
        .filter(|u| !u.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| default_base_url(provider, &clean_host));
    let conn = db_conn()?;
    let now = chrono::Utc::now().timestamp_millis();

    let existing: Option<(String, String)> = conn
        .query_row(
            "SELECT id, secret_encrypted FROM scm_provider_connections WHERE provider = ?1 AND host = ?2",
            params![provider.as_str(), clean_host],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|e| e.to_string())?;

    let (id, secret_encrypted) = match (existing, secret) {
        (Some((old_id, _)), Some(raw)) if !raw.trim().is_empty() => {
            (old_id, crate::db::encrypt_content(raw.trim()))
        }
        (Some((old_id, old_enc)), _) => (old_id, old_enc),
        (None, Some(raw)) if !raw.trim().is_empty() => (
            format!("scm-conn-{}", uuid::Uuid::new_v4()),
            crate::db::encrypt_content(raw.trim()),
        ),
        (None, _) => (format!("scm-conn-{}", uuid::Uuid::new_v4()), String::new()),
    };

    if matches!(auth_kind, ScmAuthKind::Ssh) {
        let key_path = ssh_key_path.map(str::trim).unwrap_or("");
        if key_path.is_empty() {
            return Err("SSH authentication requires an SSH private key path.".to_string());
        }
        if !Path::new(key_path).exists() {
            return Err(format!("SSH key file not found at {key_path}"));
        }
    } else if secret_encrypted.is_empty() {
        return Err("An access token or OAuth credential is required.".to_string());
    }

    let scopes_json = serde_json::to_string(scopes).unwrap_or_else(|_| "[]".to_string());
    let clean_label = if label.trim().is_empty() {
        clean_host.clone()
    } else {
        label.trim().to_string()
    };

    conn.execute(
        "INSERT INTO scm_provider_connections
            (id, provider, label, host, base_url, auth_kind, account, secret_encrypted, ssh_key_path, scopes, updated_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
         ON CONFLICT(id) DO UPDATE SET
            label = excluded.label,
            base_url = excluded.base_url,
            auth_kind = excluded.auth_kind,
            account = COALESCE(excluded.account, scm_provider_connections.account),
            secret_encrypted = excluded.secret_encrypted,
            ssh_key_path = COALESCE(excluded.ssh_key_path, scm_provider_connections.ssh_key_path),
            scopes = excluded.scopes,
            updated_at_ms = excluded.updated_at_ms",
        params![
            id,
            provider.as_str(),
            clean_label,
            clean_host,
            resolved_base,
            auth_kind.as_str(),
            account.map(str::trim).filter(|s| !s.is_empty()),
            secret_encrypted,
            ssh_key_path.map(str::trim).filter(|s| !s.is_empty()),
            scopes_json,
            now
        ],
    )
    .map_err(|e| e.to_string())?;

    // Best-effort mirror to OS native Git credential helper for HTTPS tokens.
    if let Some(raw_token) = secret.map(str::trim).filter(|s| !s.is_empty()) {
        if !matches!(auth_kind, ScmAuthKind::Ssh) {
            let username = account
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("x-access-token");
            let _ = store_in_git_credential_helper(&clean_host, username, raw_token);
        }
    }

    get_connection_by_id(&id)?.ok_or_else(|| "Connection was not persisted".to_string())
}

pub fn delete_connection(id: &str) -> Result<(), String> {
    let conn = db_conn()?;
    let existing: Option<(String, Option<String>)> = conn
        .query_row(
            "SELECT host, account FROM scm_provider_connections WHERE id = ?1",
            params![id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|e| e.to_string())?;

    if let Some((host, account)) = existing {
        let _ = erase_from_git_credential_helper(&host, account.as_deref());
    }

    conn.execute(
        "DELETE FROM scm_provider_connections WHERE id = ?1",
        params![id],
    )
    .map(|_| ())
    .map_err(|e| e.to_string())
}

pub fn get_connection_by_id(id: &str) -> Result<Option<ScmProviderConnection>, String> {
    let conn = db_conn()?;
    conn.query_row(
        "SELECT id, provider, label, host, base_url, auth_kind, account, secret_encrypted, ssh_key_path, scopes, updated_at_ms
         FROM scm_provider_connections WHERE id = ?1",
        params![id],
        row_to_connection,
    )
    .optional()
    .map_err(|e| e.to_string())
}

pub struct ResolvedProviderAuth {
    pub connection: Option<ScmProviderConnection>,
    pub token: Option<SecretValue>,
    pub ssh_key_path: Option<String>,
}

impl fmt::Debug for ResolvedProviderAuth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ResolvedProviderAuth")
            .field("host", &self.connection.as_ref().map(|c| &c.host))
            .field("has_token", &self.token.is_some())
            .field("ssh_key_path", &self.ssh_key_path)
            .finish()
    }
}

/// Resolve credentials in backend memory ONLY for provider API or Git transport.
/// Never serialize or return this struct across Tauri IPC boundaries.
pub fn resolve_auth_for_host(provider: ScmProviderKind, host: &str) -> ResolvedProviderAuth {
    let norm = normalize_host(host);
    if let Ok(conn) = db_conn() {
        let row: Option<(ScmProviderConnection, String)> = conn
            .query_row(
                "SELECT id, provider, label, host, base_url, auth_kind, account, secret_encrypted, ssh_key_path, scopes, updated_at_ms
                 FROM scm_provider_connections
                 WHERE provider = ?1 AND (host = ?2 OR ?2 = '')
                 ORDER BY CASE WHEN host = ?2 THEN 0 ELSE 1 END, updated_at_ms DESC
                 LIMIT 1",
                params![provider.as_str(), norm],
                |r| {
                    let meta = row_to_connection(r)?;
                    let enc: String = r.get(7)?;
                    Ok((meta, enc))
                },
            )
            .optional()
            .ok()
            .flatten();

        if let Some((meta, enc)) = row {
            let token = if !enc.is_empty() {
                crate::db::decrypt_content(&enc)
                    .ok()
                    .filter(|s| !s.trim().is_empty())
                    .map(SecretValue::new)
            } else {
                None
            };
            let ssh_key_path = meta.ssh_key_path.clone();
            return ResolvedProviderAuth {
                connection: Some(meta),
                token,
                ssh_key_path,
            };
        }
    }

    // Optional fallback from environment variables or OS credential helper
    let env_token = match provider {
        ScmProviderKind::Github => std::env::var("GITHUB_TOKEN")
            .or_else(|_| std::env::var("GH_TOKEN"))
            .ok(),
        ScmProviderKind::Origin => std::env::var("VANTA_ORIGIN_TOKEN")
            .or_else(|_| std::env::var("ORIGIN_TOKEN"))
            .ok(),
        ScmProviderKind::Gitlab => std::env::var("GITLAB_TOKEN")
            .or_else(|_| std::env::var("GL_TOKEN"))
            .ok(),
        ScmProviderKind::Custom => None,
    }
    .filter(|t| !t.trim().is_empty())
    .map(SecretValue::new);

    let os_token = env_token.or_else(|| read_from_git_credential_helper(&norm));

    ResolvedProviderAuth {
        connection: None,
        token: os_token,
        ssh_key_path: None,
    }
}

/// Report which credential source would be used for a host without exposing
/// any token material. Mirrors the resolution order in `resolve_auth_for_host`.
pub fn auth_status_for_host(provider: ScmProviderKind, host: &str) -> ScmAuthStatus {
    let norm = normalize_host(host);
    if let Ok(conn) = db_conn() {
        let row: Option<(Option<String>, String)> = conn
            .query_row(
                "SELECT account, secret_encrypted
                 FROM scm_provider_connections
                 WHERE provider = ?1 AND (host = ?2 OR ?2 = '')
                 ORDER BY CASE WHEN host = ?2 THEN 0 ELSE 1 END, updated_at_ms DESC
                 LIMIT 1",
                params![provider.as_str(), norm],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .ok()
            .flatten();
        if let Some((account, enc)) = row {
            let has_secret = !enc.is_empty()
                && crate::db::decrypt_content(&enc)
                    .ok()
                    .is_some_and(|s| !s.trim().is_empty());
            if has_secret {
                return ScmAuthStatus {
                    authenticated: true,
                    source: "connection".to_string(),
                    account,
                    host: norm,
                };
            }
        }
    }

    let env_token = match provider {
        ScmProviderKind::Github => std::env::var("GITHUB_TOKEN")
            .or_else(|_| std::env::var("GH_TOKEN"))
            .ok(),
        ScmProviderKind::Origin => std::env::var("VANTA_ORIGIN_TOKEN")
            .or_else(|_| std::env::var("ORIGIN_TOKEN"))
            .ok(),
        ScmProviderKind::Gitlab => std::env::var("GITLAB_TOKEN")
            .or_else(|_| std::env::var("GL_TOKEN"))
            .ok(),
        ScmProviderKind::Custom => None,
    }
    .filter(|t| !t.trim().is_empty());
    if env_token.is_some() {
        return ScmAuthStatus {
            authenticated: true,
            source: "environment".to_string(),
            account: None,
            host: norm,
        };
    }

    if read_from_git_credential_helper(&norm).is_some() {
        return ScmAuthStatus {
            authenticated: true,
            source: "git-credential".to_string(),
            account: None,
            host: norm,
        };
    }

    ScmAuthStatus {
        authenticated: false,
        source: "none".to_string(),
        account: None,
        host: norm,
    }
}

/// Inspect common local SSH keys in `~/.ssh` for Settings convenience (paths only, never key material).
pub fn detect_local_ssh_keys() -> Vec<String> {
    let Some(home) = dirs::home_dir() else {
        return vec![];
    };
    let ssh_dir = home.join(".ssh");
    if !ssh_dir.is_dir() {
        return vec![];
    }
    let candidates = ["id_ed25519", "id_ecdsa", "id_rsa", "id_ed25519_sk"];
    candidates
        .iter()
        .map(|name| ssh_dir.join(name))
        .filter(|p| p.is_file())
        .map(|p| p.to_string_lossy().to_string())
        .collect()
}

/// RAII guard for a transient `GIT_ASKPASS` helper script used during one Git
/// network invocation (`fetch` / `pull` / `push`), keeping tokens out of argv.
pub struct GitAskpassGuard {
    script_path: Option<PathBuf>,
}

impl Drop for GitAskpassGuard {
    fn drop(&mut self) {
        if let Some(ref p) = self.script_path {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// Prepare a `git` command for network operations with non-interactive prompts
/// and configured HTTPS token / SSH key injection.
pub fn configure_git_transport(
    dir: &str,
    provider_hint: Option<(ScmProviderKind, &str)>,
) -> (Command, GitAskpassGuard) {
    let mut cmd = crate::git::git_command(dir);
    cmd.env("GIT_TERMINAL_PROMPT", "0");
    cmd.env("GCM_INTERACTIVE", "never");

    let mut script_path: Option<PathBuf> = None;
    if let Some((provider, host)) = provider_hint {
        let resolved = resolve_auth_for_host(provider, host);
        if let Some(ssh_key) = resolved.ssh_key_path.as_deref().filter(|s| !s.is_empty()) {
            let escaped = ssh_key.replace('\\', "/").replace('"', "\\\"");
            cmd.env(
                "GIT_SSH_COMMAND",
                format!("ssh -i \"{escaped}\" -o IdentitiesOnly=yes -o BatchMode=yes"),
            );
        }
        if let Some(token) = resolved.token {
            if let Ok(path) = write_transient_askpass() {
                let user = resolved
                    .connection
                    .as_ref()
                    .and_then(|c| c.account.as_deref())
                    .unwrap_or("x-access-token");
                cmd.env("GIT_ASKPASS", &path);
                cmd.env("HARU_SCM_USER", user);
                cmd.env("HARU_SCM_PASS", token.expose());
                script_path = Some(path);
            }
        }
    }

    (cmd, GitAskpassGuard { script_path })
}

fn write_transient_askpass() -> Result<PathBuf, String> {
    let id = uuid::Uuid::new_v4();
    #[cfg(windows)]
    let (path, contents) = (
        std::env::temp_dir().join(format!("haru_askpass_{id}.cmd")),
        "@echo off\r\necho %* | findstr /i \"Username\" >nul\r\nif %errorlevel%==0 (\r\n  echo %HARU_SCM_USER%\r\n) else (\r\n  echo %HARU_SCM_PASS%\r\n)\r\n",
    );
    #[cfg(not(windows))]
    let (path, contents) = (
        std::env::temp_dir().join(format!("haru_askpass_{id}.sh")),
        "#!/bin/sh\ncase \"$1\" in\n  *Username*|*username*) printf '%s\\n' \"$HARU_SCM_USER\" ;;\n  *) printf '%s\\n' \"$HARU_SCM_PASS\" ;;\nesac\n",
    );

    std::fs::write(&path, contents).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700));
    }
    Ok(path)
}

fn store_in_git_credential_helper(host: &str, username: &str, secret: &str) -> Result<(), String> {
    use std::io::Write;
    let payload =
        format!("protocol=https\nhost={host}\nusername={username}\npassword={secret}\n\n");
    let mut child = crate::proc::hidden_cmd(&crate::git::git_binary())
        .args(["credential", "approve"])
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "never")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(payload.as_bytes());
    }
    let _ = child.wait();
    Ok(())
}

fn erase_from_git_credential_helper(host: &str, username: Option<&str>) -> Result<(), String> {
    use std::io::Write;
    let mut payload = format!("protocol=https\nhost={host}\n");
    if let Some(u) = username.filter(|s| !s.trim().is_empty()) {
        payload.push_str(&format!("username={u}\n"));
    }
    payload.push('\n');
    let mut child = crate::proc::hidden_cmd(&crate::git::git_binary())
        .args(["credential", "reject"])
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "never")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(payload.as_bytes());
    }
    let _ = child.wait();
    Ok(())
}

fn read_from_git_credential_helper(host: &str) -> Option<SecretValue> {
    use std::io::Write;
    if host.is_empty() {
        return None;
    }
    let payload = format!("protocol=https\nhost={host}\n\n");
    let mut child = crate::proc::hidden_cmd(&crate::git::git_binary())
        .args(["credential", "fill"])
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "never")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(payload.as_bytes());
    }
    let out = child.wait_with_output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    for line in text.lines() {
        if let Some(pass) = line.strip_prefix("password=") {
            let trimmed = pass.trim();
            if !trimmed.is_empty() {
                return Some(SecretValue::new(trimmed.to_string()));
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secret_value_debug_is_redacted() {
        let s = SecretValue::new("ghp_super_secret_token_12345".to_string());
        let formatted = format!("{s:?}");
        assert_eq!(formatted, "[REDACTED]");
        assert!(!formatted.contains("ghp_"));
        assert!(!formatted.contains("12345"));
    }

    #[test]
    fn normalize_host_handles_urls() {
        assert_eq!(normalize_host("https://github.com/org/repo"), "github.com");
        assert_eq!(normalize_host("http://127.0.0.1:8080/"), "127.0.0.1:8080");
        assert_eq!(normalize_host("ORIGIN.EXAMPLE.COM"), "origin.example.com");
    }

    #[test]
    fn mask_secret_truncates_safely() {
        assert_eq!(
            mask_secret("ghp_abcdefgh123456"),
            Some("ghp_…3456".to_string())
        );
        assert_eq!(mask_secret("short"), Some("••••••••".to_string()));
        assert_eq!(mask_secret("   "), None);
    }
}
