//! User-granted workspace roots for agents and bots.
//!
//! The harness confines every tool path to one sandbox root by default. A
//! person can widen that authority explicitly: add a folder with `read`,
//! `write` or `exec` access, or turn on full filesystem access for a
//! deliberate "any directory" mode. Grants live in the user-global DB and are
//! cached in memory, so the hot path ([`access_at`]) never touches SQLite.
//!
//! This is authority, not a sandbox: the OS-level process isolation is a
//! separate layer, and the shell classifier's hard-blocked needles (system
//! paths, credential stores) still apply to commands.

use haru_host::{RootAccess, RootGrant, WorkspaceScope};
use rusqlite::{params, Connection, OptionalExtension};
use std::path::{Path, PathBuf};
use std::sync::{OnceLock, RwLock};
use tauri::AppHandle;

const ROOTS_TABLE: &str = "haru_workspace_roots";
const SETTINGS_TABLE: &str = "haru_workspace_settings";
const FULL_ACCESS_KEY: &str = "full_access";

#[derive(Debug, Clone)]
struct StoredGrant {
    id: String,
    path: String,
    access: RootAccess,
    created_at_ms: i64,
}

#[derive(Debug, Clone, Default)]
struct Snapshot {
    grants: Vec<StoredGrant>,
    full_access: bool,
}

static SNAPSHOT: OnceLock<RwLock<Snapshot>> = OnceLock::new();

fn snapshot() -> &'static RwLock<Snapshot> {
    SNAPSHOT.get_or_init(|| RwLock::new(Snapshot::default()))
}

fn db(app: &AppHandle) -> Result<crate::db::DbPooledConn, String> {
    crate::db::get_global_db_connection(app)
}

fn ensure_schema(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(&format!(
        "CREATE TABLE IF NOT EXISTS {ROOTS_TABLE} (
            id TEXT PRIMARY KEY,
            path TEXT NOT NULL UNIQUE,
            access TEXT NOT NULL,
            created_at_ms INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS {SETTINGS_TABLE} (
            key TEXT PRIMARY KEY,
            value TEXT NOT NULL
         );"
    ))
    .map_err(|e| format!("workspace roots schema: {e}"))
}

/// Read the persisted grants into the in-memory snapshot. Call once at setup
/// and after every mutation.
pub fn load(app: &AppHandle) -> Result<(), String> {
    let conn = db(app)?;
    ensure_schema(&conn)?;
    let mut stmt = conn
        .prepare(&format!(
            "SELECT id, path, access, created_at_ms FROM {ROOTS_TABLE} ORDER BY created_at_ms ASC"
        ))
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?,
            ))
        })
        .map_err(|e| e.to_string())?;
    let grants = rows
        .filter_map(Result::ok)
        .filter_map(|(id, path, access, created_at_ms)| {
            RootAccess::parse(&access).map(|access| StoredGrant {
                id,
                path,
                access,
                created_at_ms,
            })
        })
        .collect();
    let full_access = conn
        .query_row(
            &format!("SELECT value FROM {SETTINGS_TABLE} WHERE key = ?1"),
            params![FULL_ACCESS_KEY],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .map_err(|e| e.to_string())?
        .map(|value| value == "1")
        .unwrap_or(false);
    *snapshot().write().unwrap() = Snapshot {
        grants,
        full_access,
    };
    Ok(())
}

fn scope_from(snapshot: &Snapshot, primary: &str) -> WorkspaceScope {
    WorkspaceScope::new(primary)
        .with_grants(snapshot.grants.iter().map(|grant| {
            RootGrant::new(grant.id.clone(), PathBuf::from(&grant.path), grant.access)
        }))
        .with_full_access(snapshot.full_access)
}

/// The scope for one primary root, built from the cached grants.
pub fn scope_for(primary: &str) -> WorkspaceScope {
    scope_from(&snapshot().read().unwrap(), primary)
}

/// Strongest granted access at `path`, if any.
pub fn access_at(path: &Path, primary: &str) -> Option<RootAccess> {
    scope_for(primary).access_at(path)
}

/// Require `need` access at `path`.
pub fn check(path: &Path, primary: &str, need: RootAccess) -> Result<(), String> {
    scope_for(primary)
        .check(path, need)
        .map_err(|error| error.to_string())
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct WorkspaceRootRow {
    pub id: String,
    pub path: String,
    pub access: String,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct WorkspaceRootsSnapshot {
    pub roots: Vec<WorkspaceRootRow>,
    pub full_access: bool,
}

fn read_snapshot() -> WorkspaceRootsSnapshot {
    let snapshot = snapshot().read().unwrap();
    WorkspaceRootsSnapshot {
        roots: snapshot
            .grants
            .iter()
            .map(|grant| WorkspaceRootRow {
                id: grant.id.clone(),
                path: grant.path.clone(),
                access: grant.access.as_str().to_string(),
                created_at_ms: grant.created_at_ms,
            })
            .collect(),
        full_access: snapshot.full_access,
    }
}

#[tauri::command]
pub async fn workspace_roots_snapshot(
    app_handle: AppHandle,
) -> Result<WorkspaceRootsSnapshot, String> {
    load(&app_handle)?;
    Ok(read_snapshot())
}

#[tauri::command]
pub async fn workspace_root_add(
    app_handle: AppHandle,
    path: String,
    access: String,
) -> Result<WorkspaceRootsSnapshot, String> {
    let access = RootAccess::parse(&access)
        .ok_or_else(|| "access must be read, write or exec".to_string())?;
    let raw = path.trim();
    if raw.is_empty() {
        return Err("Choose a folder first.".to_string());
    }
    let canonical = std::fs::canonicalize(raw).map_err(|e| format!("Cannot open '{raw}': {e}"))?;
    let canonical = crate::shell::strip_unc_prefix(canonical);
    if !canonical.is_dir() {
        return Err(format!("'{}' is not a folder.", canonical.display()));
    }
    let text = canonical.to_string_lossy().to_string();
    let conn = db(&app_handle)?;
    ensure_schema(&conn)?;
    let now_ms = chrono::Utc::now().timestamp_millis();
    let id = format!("root-{}", uuid::Uuid::new_v4());
    conn.execute(
        &format!(
            "INSERT INTO {ROOTS_TABLE} (id, path, access, created_at_ms)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(path) DO UPDATE SET access = excluded.access"
        ),
        params![id, text, access.as_str(), now_ms],
    )
    .map_err(|e| e.to_string())?;
    drop(conn);
    load(&app_handle)?;
    Ok(read_snapshot())
}

#[tauri::command]
pub async fn workspace_root_remove(
    app_handle: AppHandle,
    id: String,
) -> Result<WorkspaceRootsSnapshot, String> {
    let conn = db(&app_handle)?;
    ensure_schema(&conn)?;
    conn.execute(
        &format!("DELETE FROM {ROOTS_TABLE} WHERE id = ?1"),
        params![id],
    )
    .map_err(|e| e.to_string())?;
    drop(conn);
    load(&app_handle)?;
    Ok(read_snapshot())
}

#[tauri::command]
pub async fn workspace_full_access_set(
    app_handle: AppHandle,
    enabled: bool,
) -> Result<WorkspaceRootsSnapshot, String> {
    let conn = db(&app_handle)?;
    ensure_schema(&conn)?;
    conn.execute(
        &format!(
            "INSERT INTO {SETTINGS_TABLE} (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value"
        ),
        params![FULL_ACCESS_KEY, if enabled { "1" } else { "0" }],
    )
    .map_err(|e| e.to_string())?;
    drop(conn);
    load(&app_handle)?;
    Ok(read_snapshot())
}

/// Scope checker for the router's command classifier: a granted root is as
/// good as the project root, with its own access level.
pub struct WorkspaceScopeChecker;

impl crate::router::ScopeChecker for WorkspaceScopeChecker {
    fn check(&self, path: &str, sandbox_root: &str) -> Result<(), String> {
        check(Path::new(path), sandbox_root, RootAccess::Write)
    }

    fn allows(&self, path: &str, sandbox_root: &str, need: crate::router::PathNeed) -> bool {
        let need = match need {
            crate::router::PathNeed::Read => RootAccess::Read,
            crate::router::PathNeed::Write => RootAccess::Write,
        };
        access_at(Path::new(path), sandbox_root).is_some_and(|access| access.allows(need))
    }
}
