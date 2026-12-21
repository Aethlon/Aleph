// Database explorer backend.
//
// SQLite is opened directly from the path the user picks — never through the
// app's own pooled DB helpers, which create HARU tables and WAL state.
// PostgreSQL uses the blocking `postgres` client over native TLS.
//
// Profiles are metadata kept in `~/.haru/databases.json`. A PostgreSQL password
// is encrypted with the same AES-GCM key as provider credentials and never
// leaves Rust in plaintext; the frontend only sees `hasPassword`. Live
// connections stay in this process and are dropped by `db_close` or app exit.
mod postgres;

use rusqlite::{types::ValueRef, Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DatabaseProfile {
    pub id: String,
    pub name: String,
    /// `sqlite` or `postgres`.
    #[serde(default)]
    pub kind: String,
    /// SQLite file path. Empty for PostgreSQL.
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub read_only: bool,
    #[serde(default)]
    pub host: String,
    #[serde(default = "default_port")]
    pub port: u16,
    #[serde(default)]
    pub database: String,
    #[serde(default)]
    pub user: String,
    /// `disable`, `prefer` (default) or `require`.
    #[serde(default = "default_ssl_mode")]
    pub ssl_mode: String,
    /// Explicit opt-in for a self-signed / untrusted server certificate.
    /// Verification stays on unless the user ticks this.
    #[serde(default)]
    pub ssl_insecure: bool,
    /// Write-only: a non-empty value replaces the stored password. Blank keeps
    /// the existing one, which lets the UI edit a profile without the secret.
    #[serde(default)]
    pub password: Option<String>,
    /// Read-only: true when a password is stored for this profile.
    #[serde(default)]
    pub has_password: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredProfile {
    id: String,
    name: String,
    #[serde(default = "default_kind")]
    kind: String,
    #[serde(default)]
    path: String,
    #[serde(default)]
    read_only: bool,
    #[serde(default)]
    host: String,
    #[serde(default = "default_port")]
    port: u16,
    #[serde(default)]
    database: String,
    #[serde(default)]
    user: String,
    #[serde(default = "default_ssl_mode")]
    ssl_mode: String,
    #[serde(default)]
    ssl_insecure: bool,
    /// AES-GCM hex ciphertext. Empty for passwordless connections.
    #[serde(default)]
    password_enc: String,
}

impl StoredProfile {
    fn to_public(&self) -> DatabaseProfile {
        DatabaseProfile {
            id: self.id.clone(),
            name: self.name.clone(),
            kind: self.kind.clone(),
            path: self.path.clone(),
            read_only: self.read_only,
            host: self.host.clone(),
            port: self.port,
            database: self.database.clone(),
            user: self.user.clone(),
            ssl_mode: self.ssl_mode.clone(),
            ssl_insecure: self.ssl_insecure,
            password: None,
            has_password: !self.password_enc.is_empty(),
        }
    }

    fn is_postgres(&self) -> bool {
        self.kind == "postgres"
    }

    fn location(&self) -> String {
        if self.is_postgres() {
            format!("{}:{}/{}", self.host, self.port, self.database)
        } else {
            self.path.clone()
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DatabaseColumn {
    pub name: String,
    pub decl_type: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DatabaseForeignKey {
    pub table: String,
    pub from: String,
    pub to: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DatabaseTable {
    pub name: String,
    /// PostgreSQL schema. `None` for SQLite.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub schema: Option<String>,
    pub kind: String,
    pub columns: Vec<DatabaseColumn>,
    pub indexes: Vec<String>,
    pub foreign_keys: Vec<DatabaseForeignKey>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DatabaseSchema {
    pub profile_id: String,
    pub kind: String,
    /// SQLite file path, or `host:port/database` for PostgreSQL.
    pub location: String,
    pub read_only: bool,
    pub tables: Vec<DatabaseTable>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DatabaseQueryResult {
    pub columns: Vec<DatabaseColumn>,
    pub rows: Vec<Vec<serde_json::Value>>,
    pub rows_affected: u64,
    pub elapsed_ms: u64,
    pub truncated: bool,
}

enum LiveConnection {
    Sqlite(Connection),
    Postgres(::postgres::Client),
}

impl LiveConnection {
    fn is_closed(&self) -> bool {
        match self {
            LiveConnection::Sqlite(_) => false,
            LiveConnection::Postgres(client) => client.is_closed(),
        }
    }
}

static CONNECTIONS: OnceLock<Mutex<HashMap<String, LiveConnection>>> = OnceLock::new();

fn connections() -> &'static Mutex<HashMap<String, LiveConnection>> {
    CONNECTIONS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn default_kind() -> String {
    "sqlite".to_string()
}

fn default_port() -> u16 {
    5432
}

fn default_ssl_mode() -> String {
    "prefer".to_string()
}

fn profiles_file() -> PathBuf {
    let home = std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .unwrap_or_else(|_| ".".to_string());
    PathBuf::from(home).join(".haru").join("databases.json")
}

fn load_stored_profiles() -> Vec<StoredProfile> {
    let path = profiles_file();
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    serde_json::from_str(&text).unwrap_or_default()
}

fn save_stored_profiles(profiles: &[StoredProfile]) -> Result<(), String> {
    let path = profiles_file();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let text = serde_json::to_string_pretty(profiles).map_err(|e| e.to_string())?;
    std::fs::write(&path, text).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

fn public_profiles() -> Vec<DatabaseProfile> {
    load_stored_profiles()
        .iter()
        .map(StoredProfile::to_public)
        .collect()
}

fn get_stored_profile(id: &str) -> Result<StoredProfile, String> {
    load_stored_profiles()
        .into_iter()
        .find(|p| p.id == id)
        .ok_or_else(|| format!("Database profile '{}' not found", id))
}

fn new_id() -> String {
    format!("db_{}", uuid::Uuid::new_v4())
}

fn normalize_kind(value: &str) -> String {
    match value.trim().to_lowercase().as_str() {
        "postgres" | "postgresql" | "pg" => "postgres".to_string(),
        _ => "sqlite".to_string(),
    }
}

fn normalize_ssl_mode(value: &str) -> String {
    match value.trim().to_lowercase().as_str() {
        "disable" | "disabled" | "off" | "false" => "disable".to_string(),
        "require" | "required" | "on" | "true" => "require".to_string(),
        _ => "prefer".to_string(),
    }
}

fn quote_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn stored_password(profile: &StoredProfile) -> Option<String> {
    if profile.password_enc.is_empty() {
        return None;
    }
    crate::db::decrypt_content(&profile.password_enc)
        .ok()
        .filter(|p| !p.is_empty())
}

/// Validate a UI draft and turn it into the persisted shape. `existing` is used
/// to keep the stored password when the draft leaves it blank.
fn prepare_stored(
    input: DatabaseProfile,
    existing: Option<&StoredProfile>,
) -> Result<StoredProfile, String> {
    let kind = normalize_kind(&input.kind);
    let id = if input.id.trim().is_empty() {
        new_id()
    } else {
        input.id.trim().to_string()
    };
    let password_enc = if kind == "postgres" {
        match input.password.as_deref().filter(|p| !p.is_empty()) {
            Some(password) => crate::db::encrypt_content(password),
            None => existing
                .filter(|e| e.kind == kind)
                .map(|e| e.password_enc.clone())
                .unwrap_or_default(),
        }
    } else {
        String::new()
    };

    let (name, path, host, port, database, user, ssl_mode, ssl_insecure, read_only) =
        match kind.as_str() {
            "postgres" => {
                let host = input.host.trim().to_string();
                let database = input.database.trim().to_string();
                let user = input.user.trim().to_string();
                if host.is_empty() {
                    return Err("PostgreSQL host is required.".to_string());
                }
                if database.is_empty() {
                    return Err("PostgreSQL database name is required.".to_string());
                }
                if user.is_empty() {
                    return Err("PostgreSQL user is required.".to_string());
                }
                let port = if input.port == 0 {
                    default_port()
                } else {
                    input.port
                };
                let name = if input.name.trim().is_empty() {
                    format!("{}/{}", host, database)
                } else {
                    input.name.trim().to_string()
                };
                (
                    name,
                    String::new(),
                    host,
                    port,
                    database,
                    user,
                    normalize_ssl_mode(&input.ssl_mode),
                    input.ssl_insecure,
                    input.read_only,
                )
            }
            _ => {
                let path = input.path.trim().to_string();
                if path.is_empty() {
                    return Err("SQLite database file is required.".to_string());
                }
                if !Path::new(&path).is_file() {
                    return Err(format!("Database file not found: {}", path));
                }
                let name = if input.name.trim().is_empty() {
                    Path::new(&path)
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("SQLite database")
                        .to_string()
                } else {
                    input.name.trim().to_string()
                };
                (
                    name,
                    path,
                    String::new(),
                    default_port(),
                    String::new(),
                    String::new(),
                    default_ssl_mode(),
                    false,
                    input.read_only,
                )
            }
        };

    Ok(StoredProfile {
        id,
        name,
        kind,
        path,
        read_only,
        host,
        port,
        database,
        user,
        ssl_mode,
        ssl_insecure,
        password_enc,
    })
}

fn open_sqlite(profile: &StoredProfile) -> Result<Connection, String> {
    let path = Path::new(&profile.path);
    if !path.is_file() {
        return Err(format!("Database file not found: {}", profile.path));
    }
    let flags = if profile.read_only {
        OpenFlags::SQLITE_OPEN_READ_ONLY
    } else {
        OpenFlags::SQLITE_OPEN_READ_WRITE
    };
    let conn = Connection::open_with_flags(path, flags).map_err(|e| e.to_string())?;
    conn.busy_timeout(Duration::from_secs(5))
        .map_err(|e| e.to_string())?;
    Ok(conn)
}

fn open_live(profile: &StoredProfile) -> Result<LiveConnection, String> {
    if profile.is_postgres() {
        let password = stored_password(profile);
        let client = postgres::connect(postgres::PgParams {
            host: &profile.host,
            port: profile.port,
            database: &profile.database,
            user: &profile.user,
            password: password.as_deref(),
            ssl_mode: &profile.ssl_mode,
            ssl_insecure: profile.ssl_insecure,
            read_only: profile.read_only,
        })?;
        Ok(LiveConnection::Postgres(client))
    } else {
        Ok(LiveConnection::Sqlite(open_sqlite(profile)?))
    }
}

fn with_live_connection<T>(
    profile_id: &str,
    f: impl FnOnce(&StoredProfile, &mut LiveConnection) -> Result<T, String>,
) -> Result<T, String> {
    let profile = get_stored_profile(profile_id)?;
    let mut map = connections().lock().map_err(|e| e.to_string())?;
    if !map.contains_key(profile_id) {
        map.insert(profile_id.to_string(), open_live(&profile)?);
    }
    let conn = map
        .get_mut(profile_id)
        .ok_or_else(|| "Database connection disappeared".to_string())?;
    let result = f(&profile, conn);
    // A dropped server connection must not poison the profile: forget it so
    // the next open reconnects instead of returning "connection closed".
    if result.is_err() && conn.is_closed() {
        map.remove(profile_id);
    }
    result
}

fn value_to_json(value: ValueRef<'_>) -> serde_json::Value {
    match value {
        ValueRef::Null => serde_json::Value::Null,
        ValueRef::Integer(i) => serde_json::Value::Number(i.into()),
        ValueRef::Real(f) => serde_json::Number::from_f64(f)
            .map(serde_json::Value::Number)
            .unwrap_or(serde_json::Value::Null),
        ValueRef::Text(bytes) => {
            serde_json::Value::String(String::from_utf8_lossy(bytes).to_string())
        }
        ValueRef::Blob(bytes) => serde_json::Value::String(format!("<{} bytes>", bytes.len())),
    }
}

fn sqlite_schema(profile: &StoredProfile, conn: &Connection) -> Result<DatabaseSchema, String> {
    let mut stmt = conn
        .prepare(
            "SELECT name, type FROM sqlite_master \
             WHERE type IN ('table','view') AND name NOT LIKE 'sqlite_%' ORDER BY name",
        )
        .map_err(|e| e.to_string())?;
    let objects = stmt
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;

    let mut tables = Vec::new();
    for (name, kind) in objects {
        let mut column_stmt = conn
            .prepare(&format!("PRAGMA table_info({})", quote_ident(&name)))
            .map_err(|e| e.to_string())?;
        let columns = column_stmt
            .query_map([], |row| {
                Ok(DatabaseColumn {
                    name: row.get(1)?,
                    decl_type: row.get(2)?,
                })
            })
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;

        let mut index_stmt = conn
            .prepare(&format!("PRAGMA index_list({})", quote_ident(&name)))
            .map_err(|e| e.to_string())?;
        let indexes = index_stmt
            .query_map([], |row| row.get::<_, String>(1))
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;

        let mut fk_stmt = conn
            .prepare(&format!("PRAGMA foreign_key_list({})", quote_ident(&name)))
            .map_err(|e| e.to_string())?;
        let foreign_keys = fk_stmt
            .query_map([], |row| {
                Ok(DatabaseForeignKey {
                    table: row.get(2)?,
                    from: row.get(3)?,
                    to: row.get(4)?,
                })
            })
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;

        tables.push(DatabaseTable {
            name,
            schema: None,
            kind,
            columns,
            indexes,
            foreign_keys,
        });
    }

    Ok(DatabaseSchema {
        profile_id: profile.id.clone(),
        kind: profile.kind.clone(),
        location: profile.location(),
        read_only: profile.read_only,
        tables,
    })
}

fn read_schema(
    profile: &StoredProfile,
    conn: &mut LiveConnection,
) -> Result<DatabaseSchema, String> {
    match conn {
        LiveConnection::Sqlite(c) => sqlite_schema(profile, c),
        LiveConnection::Postgres(c) => Ok(postgres::schema(
            c,
            &profile.id,
            &profile.location(),
            profile.read_only,
        )?),
    }
}

fn sqlite_query(conn: &Connection, sql: &str, limit: usize) -> Result<DatabaseQueryResult, String> {
    let started = Instant::now();
    let mut stmt = conn.prepare(sql).map_err(|e| e.to_string())?;
    let columns: Vec<DatabaseColumn> = (0..stmt.column_count())
        .map(|i| DatabaseColumn {
            name: stmt.column_name(i).unwrap_or("?").to_string(),
            // rusqlite's `column_decltype` feature is not enabled; the schema
            // tree still has declared types from PRAGMA.
            decl_type: None,
        })
        .collect();

    if columns.is_empty() {
        // DDL / DML: no result set, report the changed-row count.
        let rows_affected = stmt.execute([]).map_err(|e| e.to_string())? as u64;
        return Ok(DatabaseQueryResult {
            columns,
            rows: Vec::new(),
            rows_affected,
            elapsed_ms: started.elapsed().as_millis() as u64,
            truncated: false,
        });
    }

    let mut rows_out = Vec::new();
    let mut truncated = false;
    let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
    while let Some(row) = rows.next().map_err(|e| e.to_string())? {
        if rows_out.len() >= limit {
            truncated = true;
            break;
        }
        let mut values = Vec::with_capacity(columns.len());
        for i in 0..columns.len() {
            values.push(value_to_json(row.get_ref(i).map_err(|e| e.to_string())?));
        }
        rows_out.push(values);
    }

    Ok(DatabaseQueryResult {
        columns,
        rows: rows_out,
        rows_affected: 0,
        elapsed_ms: started.elapsed().as_millis() as u64,
        truncated,
    })
}

#[tauri::command]
pub async fn db_list_profiles() -> Result<Vec<DatabaseProfile>, String> {
    tauri::async_runtime::spawn_blocking(|| Ok(public_profiles()))
        .await
        .map_err(|e| format!("db_list_profiles join failed: {}", e))?
}

#[tauri::command]
pub async fn db_save_profile(profile: DatabaseProfile) -> Result<Vec<DatabaseProfile>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let lookup = profile.id.trim().to_string();
        let existing = load_stored_profiles().into_iter().find(|p| p.id == lookup);
        let stored = prepare_stored(profile, existing.as_ref())?;
        let mut profiles = load_stored_profiles();
        if let Some(existing) = profiles.iter_mut().find(|p| p.id == stored.id) {
            *existing = stored.clone();
        } else {
            profiles.push(stored.clone());
        }
        save_stored_profiles(&profiles)?;
        // Any field may have changed (host, credentials, read-only mode), so
        // drop the live handle; the next open reconnects with the new setup.
        if let Ok(mut map) = connections().lock() {
            map.remove(&stored.id);
        }
        Ok(profiles.iter().map(StoredProfile::to_public).collect())
    })
    .await
    .map_err(|e| format!("db_save_profile join failed: {}", e))?
}

#[tauri::command]
pub async fn db_delete_profile(id: String) -> Result<Vec<DatabaseProfile>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        if let Ok(mut map) = connections().lock() {
            map.remove(&id);
        }
        let mut profiles = load_stored_profiles();
        profiles.retain(|p| p.id != id);
        save_stored_profiles(&profiles)?;
        Ok(profiles.iter().map(StoredProfile::to_public).collect())
    })
    .await
    .map_err(|e| format!("db_delete_profile join failed: {}", e))?
}

/// Connect with an unsaved draft and return a short server banner. Nothing is
/// stored, so the form can validate credentials before saving them.
#[tauri::command]
pub async fn db_test_profile(profile: DatabaseProfile) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let lookup = profile.id.trim().to_string();
        let existing = load_stored_profiles().into_iter().find(|p| p.id == lookup);
        let stored = prepare_stored(profile, existing.as_ref())?;
        if stored.is_postgres() {
            let password = stored_password(&stored);
            let mut client = postgres::connect(postgres::PgParams {
                host: &stored.host,
                port: stored.port,
                database: &stored.database,
                user: &stored.user,
                password: password.as_deref(),
                ssl_mode: &stored.ssl_mode,
                ssl_insecure: stored.ssl_insecure,
                read_only: true,
            })?;
            let version: String = client
                .query_one("SELECT version()", &[])
                .map_err(|e| postgres::friendly_error(e))?
                .get(0);
            Ok(version)
        } else {
            let conn = open_sqlite(&stored)?;
            let version: String = conn
                .query_row("SELECT sqlite_version()", [], |row| row.get(0))
                .map_err(|e| e.to_string())?;
            Ok(format!("SQLite {version}"))
        }
    })
    .await
    .map_err(|e| format!("db_test_profile join failed: {}", e))?
}

#[tauri::command]
pub async fn db_open(profile_id: String) -> Result<DatabaseSchema, String> {
    tauri::async_runtime::spawn_blocking(move || {
        with_live_connection(&profile_id, |profile, conn| read_schema(profile, conn))
    })
    .await
    .map_err(|e| format!("db_open join failed: {}", e))?
}

#[tauri::command]
pub async fn db_schema(profile_id: String) -> Result<DatabaseSchema, String> {
    db_open(profile_id).await
}

#[tauri::command]
pub async fn db_close(profile_id: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        if let Ok(mut map) = connections().lock() {
            map.remove(&profile_id);
        }
        Ok(())
    })
    .await
    .map_err(|e| format!("db_close join failed: {}", e))?
}

#[tauri::command]
pub async fn db_query(
    profile_id: String,
    sql: String,
    max_rows: Option<usize>,
) -> Result<DatabaseQueryResult, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let limit = max_rows.unwrap_or(500).clamp(1, 5000);
        let profile = get_stored_profile(&profile_id)?;
        with_live_connection(&profile_id, |_profile, conn| match conn {
            LiveConnection::Sqlite(c) => sqlite_query(c, &sql, limit),
            LiveConnection::Postgres(c) => postgres::query(c, &sql, limit, profile.read_only),
        })
    })
    .await
    .map_err(|e| format!("db_query join failed: {}", e))?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sqlite_profile() -> StoredProfile {
        StoredProfile {
            id: "test".to_string(),
            name: "test".to_string(),
            kind: "sqlite".to_string(),
            path: ":memory:".to_string(),
            read_only: false,
            host: String::new(),
            port: default_port(),
            database: String::new(),
            user: String::new(),
            ssl_mode: default_ssl_mode(),
            ssl_insecure: false,
            password_enc: String::new(),
        }
    }

    #[test]
    fn schema_reads_tables_columns_and_foreign_keys() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE teams (id INTEGER PRIMARY KEY, name TEXT NOT NULL);
             CREATE TABLE users (
                id INTEGER PRIMARY KEY,
                team_id INTEGER REFERENCES teams(id),
                email TEXT
             );
             CREATE INDEX idx_users_email ON users(email);",
        )
        .unwrap();
        let schema = sqlite_schema(&sqlite_profile(), &conn).unwrap();
        let users = schema.tables.iter().find(|t| t.name == "users").unwrap();
        assert_eq!(users.columns.len(), 3);
        assert_eq!(users.foreign_keys[0].table, "teams");
        assert_eq!(users.foreign_keys[0].from, "team_id");
        assert!(users.indexes.iter().any(|i| i == "idx_users_email"));
    }

    #[test]
    fn value_ref_null_text_and_integer_are_json() {
        assert_eq!(value_to_json(ValueRef::Null), serde_json::Value::Null);
        assert_eq!(
            value_to_json(ValueRef::Text(b"hello")),
            serde_json::Value::String("hello".to_string())
        );
        assert_eq!(value_to_json(ValueRef::Integer(7)), serde_json::json!(7));
        assert_eq!(
            value_to_json(ValueRef::Blob(&[1, 2, 3])),
            serde_json::Value::String("<3 bytes>".to_string())
        );
    }

    #[test]
    fn public_profiles_never_expose_the_ciphertext() {
        let stored = StoredProfile {
            password_enc: "deadbeef".to_string(),
            ..sqlite_profile()
        };
        let public = stored.to_public();
        assert!(public.password.is_none());
        assert!(public.has_password);
    }

    #[test]
    fn blank_password_keeps_the_existing_secret() {
        let existing = StoredProfile {
            kind: "postgres".to_string(),
            password_enc: "ciphertext".to_string(),
            ..sqlite_profile()
        };
        let draft = DatabaseProfile {
            id: existing.id.clone(),
            name: String::new(),
            kind: "postgres".to_string(),
            path: String::new(),
            read_only: false,
            host: "db.example.com".to_string(),
            port: 5432,
            database: "app".to_string(),
            user: "haru".to_string(),
            ssl_mode: "require".to_string(),
            ssl_insecure: false,
            password: None,
            has_password: true,
        };
        let prepared = prepare_stored(draft, Some(&existing)).unwrap();
        assert_eq!(prepared.password_enc, "ciphertext");
        assert_eq!(prepared.name, "db.example.com/app");
        assert_eq!(prepared.location(), "db.example.com:5432/app");
    }

    #[test]
    fn postgres_input_requires_host_database_and_user() {
        let draft = DatabaseProfile {
            id: String::new(),
            name: String::new(),
            kind: "postgres".to_string(),
            path: String::new(),
            read_only: false,
            host: String::new(),
            port: 0,
            database: "app".to_string(),
            user: "haru".to_string(),
            ssl_mode: "bogus".to_string(),
            ssl_insecure: false,
            password: None,
            has_password: false,
        };
        assert!(prepare_stored(draft, None).is_err());
    }

    #[test]
    fn ssl_mode_aliases_are_normalised() {
        assert_eq!(normalize_ssl_mode("OFF"), "disable");
        assert_eq!(normalize_ssl_mode("required"), "require");
        assert_eq!(normalize_ssl_mode("whatever"), "prefer");
    }

    #[test]
    fn postgres_password_is_encrypted_and_reused_on_blank_edit() {
        let draft = DatabaseProfile {
            id: String::new(),
            name: "secret test".to_string(),
            kind: "postgres".to_string(),
            path: String::new(),
            read_only: true,
            host: "localhost".to_string(),
            port: 5432,
            database: "app".to_string(),
            user: "postgres".to_string(),
            ssl_mode: "require".to_string(),
            ssl_insecure: false,
            password: Some("s3cret".to_string()),
            has_password: false,
        };
        let stored = prepare_stored(draft, None).unwrap();
        assert_ne!(stored.password_enc, "s3cret");
        assert_eq!(
            crate::db::decrypt_content(&stored.password_enc).unwrap(),
            "s3cret"
        );
        let public = stored.to_public();
        assert!(public.has_password);
        assert!(public.password.is_none());

        let blank_edit = DatabaseProfile {
            id: stored.id.clone(),
            name: stored.name.clone(),
            kind: "postgres".to_string(),
            path: String::new(),
            read_only: false,
            host: stored.host.clone(),
            port: stored.port,
            database: stored.database.clone(),
            user: stored.user.clone(),
            ssl_mode: stored.ssl_mode.clone(),
            ssl_insecure: false,
            password: None,
            has_password: true,
        };
        let reused = prepare_stored(blank_edit, Some(&stored)).unwrap();
        assert_eq!(reused.password_enc, stored.password_enc);
    }
}
