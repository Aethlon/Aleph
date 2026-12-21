//! Crew connection settings: the HARU server's base URL and bearer token.
//!
//! The base URL is ordinary configuration and is stored as text. The token is
//! a credential: it is encrypted with the app key (`crate::db::encrypt_content`,
//! the same at-rest protection provider keys get) and is NEVER returned to the
//! webview - [`CrewSettingsInfo`] only says whether one is stored. Only the
//! Rust side ever decrypts it, to build a `CrewClient`.
//!
//! Storage is two rows in the user-global database, so the settings follow the
//! person across projects and windows:
//!
//! | key                    | value                                  |
//! |------------------------|----------------------------------------|
//! | `crew.server.base_url` | plain text, trimmed of trailing `/`     |
//! | `crew.server.api_token`| AES-GCM ciphertext, hex-encoded          |

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use tauri::AppHandle;

/// Settings-table key for the server address.
pub const CREW_BASE_URL_KEY: &str = "crew.server.base_url";
/// Settings-table key for the encrypted bearer token.
pub const CREW_API_TOKEN_KEY: &str = "crew.server.api_token";

/// What the webview is allowed to know about the connection settings.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CrewSettingsInfo {
    pub base_url: String,
    /// True when a token is stored. The token itself never leaves Rust.
    pub has_token: bool,
    /// `base_url` is set - the Crew window can attempt a request.
    pub configured: bool,
}

/// Rust-side settings, token included. Never serialized.
#[derive(Clone, Default)]
pub struct CrewSettings {
    pub base_url: String,
    pub token: String,
}

impl std::fmt::Debug for CrewSettings {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("CrewSettings")
            .field("base_url", &self.base_url)
            .field(
                "token",
                &if self.token.is_empty() {
                    "<none>"
                } else {
                    "<set>"
                },
            )
            .finish()
    }
}

impl CrewSettings {
    pub fn info(&self) -> CrewSettingsInfo {
        CrewSettingsInfo {
            base_url: self.base_url.clone(),
            has_token: !self.token.is_empty(),
            configured: !self.base_url.trim().is_empty(),
        }
    }
}

/// Create the two-row settings table on an existing connection.
pub fn ensure_table(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS crew_settings (
           key TEXT PRIMARY KEY,
           value TEXT NOT NULL,
           updated_at_ms INTEGER NOT NULL
         );",
    )
}

fn read_value(conn: &Connection, key: &str) -> Result<Option<String>, String> {
    conn.query_row(
        "SELECT value FROM crew_settings WHERE key = ?1",
        params![key],
        |row| row.get::<_, String>(0),
    )
    .optional()
    .map_err(|error| error.to_string())
}

fn write_value(conn: &Connection, key: &str, value: &str) -> Result<(), String> {
    conn.execute(
        "INSERT INTO crew_settings (key, value, updated_at_ms) VALUES (?1, ?2, ?3)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at_ms = excluded.updated_at_ms",
        params![key, value, now_ms()],
    )
    .map(|_| ())
    .map_err(|error| error.to_string())
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn delete_value(conn: &Connection, key: &str) -> Result<(), String> {
    conn.execute("DELETE FROM crew_settings WHERE key = ?1", params![key])
        .map(|_| ())
        .map_err(|error| error.to_string())
}

/// Read settings from a connection. The token is decrypted here and only here.
pub fn read_from_conn(conn: &Connection) -> Result<CrewSettings, String> {
    ensure_table(conn).map_err(|error| error.to_string())?;
    let base_url = read_value(conn, CREW_BASE_URL_KEY)?.unwrap_or_default();
    let token = match read_value(conn, CREW_API_TOKEN_KEY)? {
        Some(sealed) if !sealed.is_empty() => {
            crate::db::decrypt_content(&sealed).unwrap_or_default()
        }
        _ => String::new(),
    };
    Ok(CrewSettings { base_url, token })
}

/// Save `base_url` and, when `token` is `Some`, the token.
///
/// `None` keeps the stored token (the common "I only changed the address"
/// case), `Some("")` clears it, and any other value replaces it. Returns the
/// public info, never the token.
pub fn save_to_conn(
    conn: &Connection,
    base_url: &str,
    token: Option<&str>,
) -> Result<CrewSettingsInfo, String> {
    ensure_table(conn).map_err(|error| error.to_string())?;
    let normalized = base_url.trim().trim_end_matches('/');
    write_value(conn, CREW_BASE_URL_KEY, normalized)?;
    if let Some(token) = token {
        let token = token.trim();
        if token.is_empty() {
            delete_value(conn, CREW_API_TOKEN_KEY)?;
        } else {
            let sealed = crate::db::encrypt_content(token);
            write_value(conn, CREW_API_TOKEN_KEY, &sealed)?;
        }
    }
    Ok(read_from_conn(conn)?.info())
}

/// Forget the bearer token, keeping the base URL.
pub fn clear_token_in_conn(conn: &Connection) -> Result<CrewSettingsInfo, String> {
    ensure_table(conn).map_err(|error| error.to_string())?;
    delete_value(conn, CREW_API_TOKEN_KEY)?;
    Ok(read_from_conn(conn)?.info())
}

fn global_conn(app: &AppHandle) -> Result<crate::db::DbPooledConn, String> {
    let conn = crate::db::get_global_db_connection(app)?;
    ensure_table(&conn).map_err(|error| error.to_string())?;
    Ok(conn)
}

/// Read the settings for this app instance.
pub fn read(app: &AppHandle) -> Result<CrewSettings, String> {
    let conn = global_conn(app)?;
    read_from_conn(&conn)
}

/// What Settings may display.
pub fn public_info(app: &AppHandle) -> Result<CrewSettingsInfo, String> {
    Ok(read(app)?.info())
}

/// Save from Settings. `token: None` keeps the stored token.
pub fn save(
    app: &AppHandle,
    base_url: &str,
    token: Option<&str>,
) -> Result<CrewSettingsInfo, String> {
    let conn = global_conn(app)?;
    save_to_conn(&conn, base_url, token)
}

/// Forget the stored token, keeping the base URL.
pub fn clear_token(app: &AppHandle) -> Result<CrewSettingsInfo, String> {
    let conn = global_conn(app)?;
    clear_token_in_conn(&conn)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn memory_db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        ensure_table(&conn).unwrap();
        conn
    }

    #[test]
    fn token_is_encrypted_at_rest_and_never_in_the_info() {
        let conn = memory_db();
        let info = save_to_conn(&conn, " http://127.0.0.1:8080/ ", Some("secret-token")).unwrap();
        assert_eq!(info.base_url, "http://127.0.0.1:8080");
        assert!(info.has_token);
        assert!(info.configured);

        let stored = read_value(&conn, CREW_API_TOKEN_KEY).unwrap().unwrap();
        assert_ne!(stored, "secret-token");
        assert!(!stored.contains("secret-token"));

        let settings = read_from_conn(&conn).unwrap();
        assert_eq!(settings.token, "secret-token");
        assert!(!format!("{settings:?}").contains("secret-token"));
    }

    #[test]
    fn saving_without_a_token_keeps_it_and_empty_clears_it() {
        let conn = memory_db();
        save_to_conn(&conn, "http://host:1", Some("keep-me")).unwrap();
        let info = save_to_conn(&conn, "http://host:2", None).unwrap();
        assert!(info.has_token);
        assert_eq!(read_from_conn(&conn).unwrap().token, "keep-me");

        let info = save_to_conn(&conn, "http://host:2", Some("   ")).unwrap();
        assert!(!info.has_token);
        assert_eq!(read_from_conn(&conn).unwrap().token, "");

        save_to_conn(&conn, "http://host:3", Some("again")).unwrap();
        let info = clear_token_in_conn(&conn).unwrap();
        assert!(!info.has_token);
        assert_eq!(info.base_url, "http://host:3");
    }

    #[test]
    fn empty_settings_are_unconfigured() {
        let conn = memory_db();
        let info = read_from_conn(&conn).unwrap().info();
        assert!(!info.configured);
        assert!(!info.has_token);
        assert_eq!(info.base_url, "");
    }
}
