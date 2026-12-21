//! Lightweight project task definitions — `.haru/tasks.json`.
//!
//! Tasks are PROJECT-scoped: they live at `<projectRoot>/.haru/tasks.json`
//! (mirroring the user-level `~/.haru/lsp.json` registry style from
//! `lsp/registry.rs`, but rooted in the workspace instead of home).
//!
//! Exposed Tauri commands:
//!   • `tasks_load` — read the project's task list (missing file → empty)
//!   • `tasks_save` — pretty-write the task list (creates `.haru/`)
//!   • `tasks_run`  — resolve a task by label and inject its command into a
//!                    PTY session, or spawn a managed headless session.
//!
//! Running reuses the exact write flow of `fs_ops::fs_run_file`: the command
//! line is typed into an interactive shell (`{}\r`) so env, history, and
//! Ctrl+C semantics are preserved. `session_id` may reference either PTY
//! registry - legacy sessions (`sessions::AppSessionState`, what
//! `fs_run_file` targets) or zed_terminal sessions
//! (`zed_terminal::TerminalManager`, what visible terminal tabs create via
//! `terminal_create`). No session id ? a fresh managed session is spawned
//! (30×120) with the reader started, mirroring the `create_session` +
//! `start_session_reader` pair the frontend uses for headless stacks.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use tauri::{AppHandle, Manager};

/// Rows for backend-managed headless task sessions.
const HEADLESS_ROWS: u16 = 30;
/// Columns for backend-managed headless task sessions.
const HEADLESS_COLS: u16 = 120;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskDef {
    pub label: String,
    pub command: String,
    /// Working directory relative to the project root (absolute overrides).
    #[serde(default)]
    pub cwd: Option<String>,
    /// Shell override (honored when spawning fresh terminals).
    #[serde(default)]
    pub shell: Option<String>,
    /// Loose grouping hint: "build" | "test" | "run".
    #[serde(default)]
    pub group: Option<String>,
}

/// `<projectRoot>/.haru/tasks.json`, validating that the root exists.
fn tasks_file(project_root: &str) -> Result<PathBuf, String> {
    let root = crate::shell::strip_unc_prefix(PathBuf::from(project_root));
    if !root.is_dir() {
        return Err(format!("Project root does not exist: {}", project_root));
    }
    Ok(root.join(".haru").join("tasks.json"))
}

fn load_tasks_blocking(project_root: &str) -> Result<Vec<TaskDef>, String> {
    let path = tasks_file(project_root)?;
    if !path.exists() {
        return Ok(Vec::new());
    }
    let text = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
    if text.trim().is_empty() {
        return Ok(Vec::new());
    }
    serde_json::from_str(&text).map_err(|e| format!("Invalid .haru/tasks.json: {}", e))
}

#[tauri::command]
pub async fn tasks_load(project_root: String) -> Result<Vec<TaskDef>, String> {
    tauri::async_runtime::spawn_blocking(move || load_tasks_blocking(&project_root))
        .await
        .map_err(|e| format!("tasks_load join failed: {}", e))?
}

#[tauri::command]
pub async fn tasks_save(project_root: String, tasks: Vec<TaskDef>) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let path = tasks_file(&project_root)?;
        let mut bytes = serde_json::to_vec_pretty(&tasks).map_err(|e| e.to_string())?;
        bytes.push(b'\n');
        // Atomic save shared with the editor: creates parent dirs, tmp+rename.
        crate::fs_ops::atomic_write_internal(&path, &bytes)
    })
    .await
    .map_err(|e| format!("tasks_save join failed: {}", e))?
}

/// Write a command line into a PTY session, trying both registries. This is
/// the same byte-loop `fs_ops::fs_run_file` uses against legacy sessions,
/// extended to also accept zed_terminal ids (what visible tabs hold).
fn write_line_into_session(app: &AppHandle, session_id: &str, line: &str) -> Result<(), String> {
    let bytes = line.as_bytes();

    // Registry 1: legacy sessions (sessions.rs) - fs_run_file's target.
    {
        let state = app.state::<crate::sessions::AppSessionState>();
        let mut sessions = state.sessions.lock();
        if let Some(session) = sessions.get_mut(session_id) {
            let mut written = 0;
            while written < bytes.len() {
                match session.writer.write(&bytes[written..]) {
                    Ok(0) => {
                        return Err(
                            "Write to PTY returned zero bytes - session may be closed".to_string()
                        )
                    }
                    Ok(n) => written += n,
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(e) => return Err(format!("Write to PTY failed: {}", e)),
                }
            }
            session
                .writer
                .flush()
                .map_err(|e| format!("PTY flush failed: {}", e))?;
            *session.last_input.lock() = std::time::Instant::now();
            return Ok(());
        }
    }

    // Registry 2: zed_terminal sessions (visible terminal tabs).
    let manager = app.state::<crate::zed_terminal::TerminalManager>();
    if manager.list_sessions().iter().any(|id| id == session_id) {
        return manager.write(session_id, bytes);
    }

    Err(format!("Session {} not found", session_id))
}

#[tauri::command]
pub async fn tasks_run(
    app: AppHandle,
    project_root: String,
    label: String,
    session_id: Option<String>,
) -> Result<String, String> {
    // Resolve the task on a blocking thread first (file IO).
    let label_for_lookup = label.clone();
    let resolved =
        tauri::async_runtime::spawn_blocking(move || -> Result<(String, String), String> {
            let tasks = load_tasks_blocking(&project_root)?;
            let task = tasks
                .iter()
                .find(|t| t.label == label_for_lookup)
                .ok_or_else(|| {
                    format!("No task labeled '{}' in .haru/tasks.json", label_for_lookup)
                })?;

            let root = crate::shell::strip_unc_prefix(PathBuf::from(&project_root));
            let effective_cwd = match task.cwd.as_deref() {
                Some(rel) if !rel.trim().is_empty() => join_cwd(&root, rel.trim()),
                _ => root,
            };
            Ok((
                task.command.clone(),
                effective_cwd.to_string_lossy().to_string(),
            ))
        })
        .await
        .map_err(|e| format!("tasks_run join failed: {}", e))?;

    let (command, effective_cwd) = resolved?;
    if command.trim().is_empty() {
        return Err(format!("Task '{}' has an empty command", label));
    }
    // Interactive-shell injection, identical to fs_run_file / chat-code.tsx:
    // type the full line + carriage return into whatever shell owns the PTY.
    // User-authored commands pass through verbatim (no extra quoting - the
    // quoting in fs_run_file applies only to runner-built file paths).
    let line = format!("{}\r", command);

    // Existing session ? inject (covers both PTY registries).
    if let Some(sid) = session_id.filter(|s| !s.trim().is_empty()) {
        let app2 = app.clone();
        let sid2 = sid.clone();
        tauri::async_runtime::spawn_blocking(move || write_line_into_session(&app2, &sid2, &line))
            .await
            .map_err(|e| format!("tasks_run join failed: {}", e))??;
        return Ok(sid);
    }

    // No session ? managed headless stack (create_session + reader), the same
    // pairing the frontend performs for detached terminals. create_session
    // internally applies resource limits and safe-cwd fallbacks.
    let state = app.state::<crate::sessions::AppSessionState>();
    let sid = crate::sessions::create_session(
        app.clone(),
        state,
        HEADLESS_ROWS,
        HEADLESS_COLS,
        Some(effective_cwd),
    )
    .await?;
    crate::sessions::start_session_reader(app.clone(), sid.clone()).await?;

    let app2 = app.clone();
    let sid2 = sid.clone();
    tauri::async_runtime::spawn_blocking(move || write_line_into_session(&app2, &sid2, &line))
        .await
        .map_err(|e| format!("tasks_run join failed: {}", e))??;

    tracing::info!(task = %label, session_id = %sid, "Task started in managed session");
    Ok(sid)
}

/// Join a task-relative cwd onto the root without touching the filesystem
/// (absolute paths win, matching `PathBuf::join` semantics).
fn join_cwd(root: &Path, rel: &str) -> PathBuf {
    root.join(rel)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_def_serializes_camel_case() {
        let task = TaskDef {
            label: "build".to_string(),
            command: "cargo build".to_string(),
            cwd: Some("backend".to_string()),
            shell: None,
            group: Some("build".to_string()),
        };
        let json = serde_json::to_string(&task).unwrap();
        assert!(json.contains("\"label\":\"build\""));
        assert!(json.contains("\"cwd\":\"backend\""));
        assert!(json.contains("\"group\":\"build\""));
        let back: TaskDef = serde_json::from_str(&json).unwrap();
        assert_eq!(back.label, "build");
        assert_eq!(back.command, "cargo build");
        assert_eq!(back.cwd.as_deref(), Some("backend"));
        assert_eq!(back.group.as_deref(), Some("build"));
    }

    #[test]
    fn task_def_defaults_missing_optional_fields() {
        let back: TaskDef = serde_json::from_str(r#"{"label":"t","command":"echo hi"}"#).unwrap();
        assert!(back.cwd.is_none());
        assert!(back.shell.is_none());
        assert!(back.group.is_none());
    }

    #[cfg(windows)]
    #[test]
    fn join_cwd_relative_and_absolute() {
        let root = Path::new("C:\\proj");
        assert_eq!(join_cwd(root, "src"), PathBuf::from("C:\\proj\\src"));
        assert_eq!(
            join_cwd(root, "D:\\elsewhere"),
            PathBuf::from("D:\\elsewhere")
        );
    }

    #[cfg(not(windows))]
    #[test]
    fn join_cwd_relative_and_absolute() {
        let root = Path::new("/proj");
        assert_eq!(join_cwd(root, "src"), PathBuf::from("/proj/src"));
        assert_eq!(join_cwd(root, "/elsewhere"), PathBuf::from("/elsewhere"));
    }

    #[test]
    fn load_tasks_missing_file_returns_empty() {
        let dir = std::env::temp_dir().join(format!("haru-tasks-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let tasks =
            load_tasks_blocking(dir.to_string_lossy().as_ref()).expect("load should not fail");
        assert!(tasks.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
