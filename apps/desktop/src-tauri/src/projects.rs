use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
use tauri::Manager;

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq, Eq)]
pub struct WorkspaceRecord {
    pub id: String,
    pub name: String,
    pub path: String,
    pub is_default: bool,
    pub created_at_ms: i64,
}

/// Ensure the global DB has one repo-independent workspace named `default`
/// and return it. All default bots and general chat threads use this scope.
pub fn ensure_default_workspace(app: &tauri::AppHandle) -> Result<WorkspaceRecord, String> {
    let app_data = app.path().app_data_dir().map_err(|e| e.to_string())?;
    let dir = app_data.join("workspace").join("default");
    fs::create_dir_all(&dir).map_err(|e| format!("default workspace dir: {e}"))?;
    let path = crate::shell::strip_unc_prefix(dir)
        .to_string_lossy()
        .to_string();
    let conn = crate::db::get_global_db_connection(app)?;
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS haru_workspaces (
           id TEXT PRIMARY KEY,
           name TEXT NOT NULL,
           path TEXT NOT NULL,
           is_default INTEGER NOT NULL DEFAULT 0,
           created_at_ms INTEGER NOT NULL
         );",
    )
    .map_err(|e| format!("workspace schema: {e}"))?;
    let now_ms = chrono::Utc::now().timestamp_millis();
    conn.execute(
        "INSERT INTO haru_workspaces (id, name, path, is_default, created_at_ms)
         VALUES ('default', 'default', ?1, 1, ?2)
         ON CONFLICT(id) DO UPDATE SET
           name = 'default',
           path = excluded.path,
           is_default = 1",
        rusqlite::params![path, now_ms],
    )
    .map_err(|e| format!("default workspace save: {e}"))?;
    Ok(WorkspaceRecord {
        id: "default".to_string(),
        name: "default".to_string(),
        path,
        is_default: true,
        created_at_ms: now_ms,
    })
}

#[tauri::command]
pub fn default_workspace(app: tauri::AppHandle) -> Result<WorkspaceRecord, String> {
    ensure_default_workspace(&app)
}

#[derive(Clone, Serialize, Deserialize, Debug)]
pub struct Project {
    pub id: String,
    pub name: String,
    pub path: String,
    pub added_at: u64,
    pub last_opened_at: u64,
    /// Kept for older project files. New folders are trusted by default, so
    /// this is true unless a record explicitly opts out.
    #[serde(default = "default_trusted")]
    pub trusted: bool,
}

fn default_trusted() -> bool {
    true
}

pub fn projects_file() -> PathBuf {
    let home = std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .unwrap_or_else(|_| ".".to_string());
    PathBuf::from(home).join(".haru").join("projects.json")
}

pub fn load_all() -> Vec<Project> {
    let path = projects_file();
    if !path.exists() {
        return Vec::new();
    }
    let Ok(text) = fs::read_to_string(&path) else {
        return Vec::new();
    };
    let mut projects: Vec<Project> = serde_json::from_str(&text).unwrap_or_default();
    // Folders are trusted by default. Legacy records written before that
    // default are normalized once so older profiles behave the same as new
    // ones without a trust prompt.
    let mut changed = false;
    for project in &mut projects {
        if !project.trusted {
            project.trusted = true;
            changed = true;
        }
    }
    if changed {
        let _ = save_all(&projects);
    }
    projects
}

pub fn save_all(projects: &[Project]) -> Result<(), String> {
    let path = projects_file();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let text = serde_json::to_string_pretty(projects).map_err(|e| e.to_string())?;
    fs::write(&path, text).map_err(|e| e.to_string())?;
    Ok(())
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[tauri::command]
pub async fn list_projects() -> Result<Vec<Project>, String> {
    tauri::async_runtime::spawn_blocking(move || Ok(load_all()))
        .await
        .map_err(|e| format!("list_projects join failed: {}", e))?
}

pub fn is_trusted(path: &str) -> bool {
    let normalized = path.replace('\\', "/").trim_end_matches('/').to_lowercase();
    load_all()
        .into_iter()
        .find(|p| {
            p.path
                .replace('\\', "/")
                .trim_end_matches('/')
                .to_lowercase()
                == normalized
        })
        .map(|p| p.trusted)
        .unwrap_or(true)
}

/** Trust of the project that contains `path`, for file-scoped actions. */
pub fn is_path_trusted(path: &str) -> bool {
    let normalized = path.replace('\\', "/").to_lowercase();
    let mut best: Option<(usize, bool)> = None;
    for project in load_all() {
        let root = project
            .path
            .replace('\\', "/")
            .trim_end_matches('/')
            .to_lowercase();
        if normalized == root || normalized.starts_with(&format!("{root}/")) {
            if best.map_or(true, |(len, _)| root.len() > len) {
                best = Some((root.len(), project.trusted));
            }
        }
    }
    best.map(|(_, trusted)| trusted).unwrap_or(true)
}

#[tauri::command]
pub async fn add_project(path: String, trusted: Option<bool>) -> Result<Project, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let p = Path::new(&path);
        if !p.is_dir() {
            return Err(format!("'{}' is not a valid directory", path));
        }
        let name = p
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("Unnamed")
            .to_string();
        let ts = now();
        let id = format!("proj_{ts}");

        let mut projects = load_all();
        if projects.iter().any(|proj| proj.path == path) {
            return Err("Project already exists".to_string());
        }

        let project = Project {
            id,
            name,
            path,
            added_at: ts,
            last_opened_at: ts,
            trusted: trusted.unwrap_or(true),
        };
        projects.push(project.clone());
        save_all(&projects)?;
        Ok(project)
    })
    .await
    .map_err(|e| format!("add_project join failed: {}", e))?
}

#[tauri::command]
pub async fn remove_project(id: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let mut projects = load_all();
        projects.retain(|p| p.id != id);
        save_all(&projects)
    })
    .await
    .map_err(|e| format!("remove_project join failed: {}", e))?
}

#[tauri::command]
pub async fn set_project_trusted(id: String, trusted: bool) -> Result<Project, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let mut projects = load_all();
        let Some(project) = projects.iter_mut().find(|p| p.id == id) else {
            return Err(format!("Project '{}' not found", id));
        };
        project.trusted = trusted;
        let updated = project.clone();
        save_all(&projects)?;
        Ok(updated)
    })
    .await
    .map_err(|e| format!("set_project_trusted join failed: {}", e))?
}

#[tauri::command]
pub async fn update_project_timestamp(id: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let mut projects = load_all();
        if let Some(proj) = projects.iter_mut().find(|p| p.id == id) {
            proj.last_opened_at = now();
            save_all(&projects)?;
        }
        Ok(())
    })
    .await
    .map_err(|e| format!("update_project_timestamp join failed: {}", e))?
}
