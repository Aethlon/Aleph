//! Spec-driven planning pipeline.
//!
//! Small changes keep the normal vibe-coding flow. When a task classifies as
//! Large (new feature or huge change), the pipeline writes spec artifacts to
//! the project's `.haru/` directory (requirements, system design, design
//! guide, task breakdown) and exposes a task queue the agent can start,
//! queue, and tick off.

use std::path::Path;
use tauri::AppHandle;
use tauri::Manager;

pub mod artifacts;
pub mod executor;

pub use executor::PlanflowExecutor;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TaskScale {
    Small,
    Large,
}

/// Heuristic scale classification. Large when the goal reads like a new
/// feature, a whole module/app/site, or touches many moving parts.
/// Everything else stays Small (vibe coding).
pub fn classify_task(goal: &str) -> TaskScale {
    let g = goal.to_lowercase();
    let feature_words = [
        "create",
        "build",
        "implement",
        "develop",
        "new feature",
        "from scratch",
        "add a",
        "add an",
        "entire",
        "whole",
        "full",
        "module",
        "feature",
        "website",
        "web app",
        "landing page",
        "design system",
        "cli",
        "api",
        "backend",
        "frontend",
        "database",
        "auth",
        "migration",
        "architecture",
        "rewrite",
        "scaffold",
        "setup project",
        "init",
        "component library",
        "dashboard",
        "marketplace",
        "portal",
    ];
    let hits = feature_words.iter().filter(|w| g.contains(*w)).count();
    if hits >= 2 {
        TaskScale::Large
    } else {
        TaskScale::Small
    }
}

#[tauri::command]
pub async fn planflow_classify(
    _app_handle: AppHandle,
    _dir: String,
    goal: String,
) -> Result<serde_json::Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let scale = classify_task(&goal);
        Ok(serde_json::json!({
            "scale": format!("{:?}", scale).to_lowercase(),
            "large": scale == TaskScale::Large,
        }))
    })
    .await
    .map_err(|e| format!("planflow_classify join failed: {}", e))?
}

#[tauri::command]
pub async fn planflow_generate(
    app_handle: AppHandle,
    dir: String,
    goal: String,
) -> Result<serde_json::Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        if classify_task(&goal) == TaskScale::Small {
            return Ok(serde_json::json!({ "scale": "small", "artifacts": [] }));
        }
        let paths = artifacts::generate_artifacts(&app_handle, &dir, &goal)?;
        let tasks = artifacts::list_tasks(&app_handle, &dir).unwrap_or_default();
        Ok(serde_json::json!({
            "scale": "large",
            "artifacts": paths,
            "tasks": tasks.len(),
        }))
    })
    .await
    .map_err(|e| format!("planflow_generate join failed: {}", e))?
}

#[tauri::command]
pub async fn planflow_list_tasks(
    app_handle: AppHandle,
    dir: String,
) -> Result<Vec<artifacts::TaskEntry>, String> {
    tauri::async_runtime::spawn_blocking(move || artifacts::list_tasks(&app_handle, &dir))
        .await
        .map_err(|e| format!("planflow_list_tasks join failed: {}", e))?
}

/// Save an edited/reordered plan back to task.md.
#[tauri::command]
pub async fn planflow_save_tasks(
    app_handle: AppHandle,
    dir: String,
    goal: String,
    tasks: Vec<artifacts::TaskEntry>,
) -> Result<Vec<artifacts::TaskEntry>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        artifacts::save_tasks(&app_handle, &dir, &goal, tasks)
    })
    .await
    .map_err(|e| format!("planflow_save_tasks join failed: {}", e))?
}

#[tauri::command]
pub async fn planflow_queue_task(
    app_handle: AppHandle,
    dir: String,
    title: String,
    requirements: String,
    depends: Option<String>,
) -> Result<Vec<artifacts::TaskEntry>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        artifacts::queue_task(&app_handle, &dir, &title, &requirements, &depends)
    })
    .await
    .map_err(|e| format!("planflow_queue_task join failed: {}", e))?
}

#[tauri::command]
pub async fn planflow_start_task(
    app_handle: AppHandle,
    dir: String,
    index: usize,
) -> Result<Vec<artifacts::TaskEntry>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        artifacts::set_task_status(&app_handle, &dir, index, "running")
    })
    .await
    .map_err(|e| format!("planflow_start_task join failed: {}", e))?
}

#[tauri::command]
pub async fn planflow_mark_task_done(
    app_handle: AppHandle,
    dir: String,
    index: usize,
) -> Result<Vec<artifacts::TaskEntry>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        artifacts::set_task_status(&app_handle, &dir, index, "done")
    })
    .await
    .map_err(|e| format!("planflow_mark_task_done join failed: {}", e))?
}

#[tauri::command]
pub async fn planflow_execute(
    app_handle: AppHandle,
    dir: String,
    plan_json: String,
    on_error: Option<String>,
) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        PlanflowExecutor::execute(&app_handle, &dir, &plan_json, on_error.as_deref())
    })
    .await
    .map_err(|e| format!("planflow_execute join failed: {}", e))?
}

/// Production artifacts dir - under the OS appdata dir, keyed by project
/// hash. Never writes into the project root.
pub(crate) fn haru_dir_for_app(
    app_handle: &AppHandle,
    dir: &str,
) -> Result<std::path::PathBuf, String> {
    let app_data = app_handle
        .path()
        .app_data_dir()
        .map_err(|e| e.to_string())?;
    let path = app_data
        .join("projects")
        .join(crate::db::hash_path(dir))
        .join("planflow");
    std::fs::create_dir_all(&path).map_err(|e| format!("create planflow dir failed: {}", e))?;
    Ok(path)
}

/// Local `.haru/` fallback used only by the verification binary (temp fixtures).
pub(crate) fn haru_dir_local(dir: &str) -> Result<std::path::PathBuf, String> {
    let path = Path::new(dir).join(".haru");
    std::fs::create_dir_all(&path).map_err(|e| format!("create .haru failed: {}", e))?;
    Ok(path)
}
