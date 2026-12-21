//! Connector secrets live in the existing encrypted `app_secrets` table (the
//! same store `crate::secrets_store` uses), keyed `connector:<id>:<field>` with
//! global scope. Values are encrypted with the app key and are never returned
//! from list/summary APIs.

use rusqlite::{params, Connection, OptionalExtension};
use std::collections::BTreeMap;

pub const SECRET_KEY_PREFIX: &str = "connector:";

pub fn ensure_secret_schema(conn: &Connection) -> Result<(), String> {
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
    .map_err(|e| format!("Could not prepare connector secret store: {e}"))
}

pub fn secret_key(connector_id: &str, field: &str) -> String {
    format!("{SECRET_KEY_PREFIX}{connector_id}:{field}")
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// Insert or replace one connector secret. The value is trimmed and encrypted;
/// callers validate that the field is allowed for the connector kind.
pub fn set_secret(
    conn: &Connection,
    connector_id: &str,
    field: &str,
    value: &str,
) -> Result<(), String> {
    let value = value.trim();
    if value.is_empty() {
        return Err("A connector secret cannot be empty.".to_string());
    }
    let key = secret_key(connector_id, field);
    let encrypted = crate::db::encrypt_content(value);
    let now = now_ms();
    let existing: Option<String> = conn
        .query_row(
            "SELECT id FROM app_secrets
             WHERE scope = 'global' AND project_dir IS NULL AND key = ?1",
            params![key],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| format!("Could not read connector secret store: {e}"))?;
    let id = existing.unwrap_or_else(|| format!("sec-{}", uuid::Uuid::new_v4()));
    conn.execute(
        "INSERT INTO app_secrets (id, key, value_encrypted, scope, project_dir, updated_at_ms)
         VALUES (?1, ?2, ?3, 'global', NULL, ?4)
         ON CONFLICT(id) DO UPDATE SET
           key = excluded.key,
           value_encrypted = excluded.value_encrypted,
           scope = excluded.scope,
           project_dir = excluded.project_dir,
           updated_at_ms = excluded.updated_at_ms",
        params![id, key, encrypted, now],
    )
    .map_err(|e| format!("Could not save connector secret: {e}"))?;
    Ok(())
}

fn escape_like(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        if matches!(ch, '%' | '_' | '\\') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

/// Remove one connector secret field, if present.
pub fn delete_secret_field(
    conn: &Connection,
    connector_id: &str,
    field: &str,
) -> Result<(), String> {
    let key = secret_key(connector_id, field);
    conn.execute(
        "DELETE FROM app_secrets
         WHERE scope = 'global' AND project_dir IS NULL AND key = ?1",
        params![key],
    )
    .map_err(|e| format!("Could not delete connector secret: {e}"))?;
    Ok(())
}

/// Remove every `connector:<id>:<field>` secret for a deleted connector.
pub fn delete_all_secrets(conn: &Connection, connector_id: &str) -> Result<usize, String> {
    let prefix = format!("{SECRET_KEY_PREFIX}{connector_id}:");
    let pattern = format!("{}%", escape_like(&prefix));
    let mut stmt = conn
        .prepare(
            "SELECT id FROM app_secrets
             WHERE scope = 'global' AND project_dir IS NULL AND key LIKE ?1 ESCAPE '\\'",
        )
        .map_err(|e| format!("Could not read connector secret store: {e}"))?;
    let ids: Vec<String> = stmt
        .query_map(params![pattern], |row| row.get::<_, String>(0))
        .map_err(|e| format!("Could not read connector secret store: {e}"))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("Could not read connector secret store: {e}"))?;
    drop(stmt);
    let mut removed = 0usize;
    for id in ids {
        removed += conn
            .execute("DELETE FROM app_secrets WHERE id = ?1", params![id])
            .map_err(|e| format!("Could not delete connector secret: {e}"))?;
    }
    Ok(removed)
}

/// Secret fields that have a stored, decryptable, non-empty value. Returns
/// field names only — never values.
pub fn configured_secret_fields(
    conn: &Connection,
    connector_id: &str,
    fields: &[String],
) -> Result<Vec<String>, String> {
    let mut configured = Vec::new();
    for field in fields {
        let key = secret_key(connector_id, field);
        let encrypted: Option<String> = conn
            .query_row(
                "SELECT value_encrypted FROM app_secrets
                 WHERE scope = 'global' AND project_dir IS NULL AND key = ?1",
                params![key],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| format!("Could not read connector secret store: {e}"))?;
        let Some(encrypted) = encrypted else {
            continue;
        };
        if let Ok(value) = crate::db::decrypt_content(&encrypted) {
            if !value.trim().is_empty() {
                configured.push(field.clone());
            }
        }
    }
    Ok(configured)
}

/// Decrypt the stored secrets for a connector call. The map stays in memory for
/// the duration of the request and is never logged or returned to a caller.
pub fn load_secret_values(
    conn: &Connection,
    connector_id: &str,
    fields: &[String],
) -> Result<BTreeMap<String, String>, String> {
    let mut values = BTreeMap::new();
    for field in fields {
        let key = secret_key(connector_id, field);
        let encrypted: Option<String> = conn
            .query_row(
                "SELECT value_encrypted FROM app_secrets
                 WHERE scope = 'global' AND project_dir IS NULL AND key = ?1",
                params![key],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| format!("Could not read connector secret store: {e}"))?;
        let Some(encrypted) = encrypted else {
            continue;
        };
        let value = crate::db::decrypt_content(&encrypted)
            .map_err(|_| format!("Stored secret '{field}' could not be decrypted."))?;
        if !value.trim().is_empty() {
            values.insert(field.clone(), value);
        }
    }
    Ok(values)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mem() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        ensure_secret_schema(&conn).unwrap();
        conn
    }

    #[test]
    fn secrets_are_stored_encrypted_under_connector_keys() {
        let conn = mem();
        let id = "conn-abc";
        set_secret(&conn, id, "token", "ghp_supersecret_123").unwrap();

        let key = secret_key(id, "token");
        assert_eq!(key, "connector:conn-abc:token");
        let stored: String = conn
            .query_row(
                "SELECT value_encrypted FROM app_secrets WHERE key = ?1",
                params![key],
                |row| row.get(0),
            )
            .unwrap();
        assert_ne_plaintext(&stored, "ghp_supersecret_123");

        let fields = vec!["token".to_string(), "other".to_string()];
        let configured = configured_secret_fields(&conn, id, &fields).unwrap();
        assert_eq!(configured, vec!["token".to_string()]);
        let loaded = load_secret_values(&conn, id, &fields).unwrap();
        assert_eq!(
            loaded.get("token").map(String::as_str),
            Some("ghp_supersecret_123")
        );
        assert!(!loaded.contains_key("other"));
    }

    fn assert_ne_plaintext(stored: &str, plaintext: &str) {
        assert_ne!(stored, plaintext);
        assert!(!stored.contains(plaintext));
    }

    #[test]
    fn replacing_a_secret_keeps_one_row_and_delete_all_cleans_up() {
        let conn = mem();
        let id = "conn-replace";
        set_secret(&conn, id, "api_key", "first-secret").unwrap();
        set_secret(&conn, id, "api_key", "second-secret").unwrap();
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM app_secrets WHERE key = ?1",
                params![secret_key(id, "api_key")],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 1);
        let loaded = load_secret_values(&conn, id, &["api_key".to_string()]).unwrap();
        assert_eq!(
            loaded.get("api_key").map(String::as_str),
            Some("second-secret")
        );

        // Another connector's secrets are untouched by delete_all_secrets.
        set_secret(&conn, "conn-other", "token", "other-secret").unwrap();
        let removed = delete_all_secrets(&conn, id).unwrap();
        assert_eq!(removed, 1);
        assert!(
            configured_secret_fields(&conn, id, &["api_key".to_string()])
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            configured_secret_fields(&conn, "conn-other", &["token".to_string()]).unwrap(),
            vec!["token".to_string()]
        );
    }

    #[test]
    fn empty_secret_is_rejected() {
        let conn = mem();
        assert!(set_secret(&conn, "conn-empty", "token", "   ").is_err());
    }
}
