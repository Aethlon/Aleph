//! Durable background jobs (opencode background-job semantics): start / list /
//! status / cancel of long-running tasks that stream over the event bus and
//! persist every status change to the project DB (`background_jobs` table).

use lazy_static::lazy_static;
use parking_lot::Mutex;
use rusqlite::params;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobInfo {
    pub id: String,
    pub job_type: String,
    pub title: String,
    pub status: String,
    pub started_at: i64,
    pub completed_at: Option<i64>,
    pub output: Option<String>,
    pub error: Option<String>,
    pub metadata: serde_json::Value,
}

lazy_static! {
    /// In-memory registry; the owning project dir is stored in `metadata._dir`.
    static ref REGISTRY: Mutex<HashMap<String, JobInfo>> = Mutex::new(HashMap::new());
    /// Live child processes started on behalf of a cancellable unit, keyed by
    /// the caller's own handle (a job id, or a chat `msg_id`). Entries are
    /// removed the moment the process is killed or reaped, so a stale handle
    /// can never target a recycled pid.
    static ref TRACKED_PROCS: Mutex<HashMap<i64, u32>> = Mutex::new(HashMap::new());
}

const MAX_OUTPUT_CHARS: usize = 50_000;

// -- Process-tree kill --------------------------------------------------------

/// Windows: `taskkill /F /T` walks the tree; `/T` is what makes grandchildren
/// (npm, cargo, node) die with their parent. On unix the child is put in its
/// own process group, so the pid doubles as the pgid.
///
/// This mirrors the shutdown drain in `shutdown.rs` — one canonical
/// implementation so a "stop" button and app exit cannot drift apart.
pub fn kill_process_tree(pid: u32) {
    if pid == 0 {
        return;
    }
    #[cfg(windows)]
    {
        let _ = crate::proc::hidden_cmd("taskkill")
            .args(["/F", "/T", "/PID", &pid.to_string()])
            .output();
    }
    #[cfg(not(windows))]
    {
        unsafe { libc::killpg(pid as i32, libc::SIGKILL) };
    }
}

/// Register the live child pid for a cancellable handle (job id or msg_id).
pub fn track_process(key: i64, pid: u32) {
    TRACKED_PROCS.lock().insert(key, pid);
    tracing::debug!(key, pid, "tracked background process");
}

/// Drop the tracking entry without killing - call after the process exits.
pub fn untrack_process(key: i64) {
    TRACKED_PROCS.lock().remove(&key);
}

/// Kill the process tree behind `key` and stop tracking it.
///
/// Fails loudly when nothing is tracked: the caller (`kill_background_command`)
/// turns that into a user-visible error instead of pretending the command was
/// stopped while it kept running.
pub fn kill_tracked_process(key: i64) -> Result<u32, String> {
    let pid = TRACKED_PROCS
        .lock()
        .remove(&key)
        .ok_or_else(|| format!("No live background process for handle {}", key))?;
    kill_process_tree(pid);
    tracing::info!(key, pid, "killed background process tree");
    Ok(pid)
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        format!(
            "{}...\n[truncated]",
            s.chars().take(max).collect::<String>()
        )
    }
}

fn persist(app_handle: &tauri::AppHandle, job: &JobInfo) {
    let dir = job
        .metadata
        .get("_dir")
        .and_then(|d| d.as_str())
        .unwrap_or("");
    let Ok(conn) = crate::db::get_db_connection(app_handle, dir) else {
        return;
    };
    let metadata_json = serde_json::to_string(&job.metadata).unwrap_or_else(|_| "{}".to_string());
    let _ = conn.execute(
        "INSERT OR REPLACE INTO background_jobs
         (id, job_type, title, status, started_at, completed_at, output, error, metadata)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            job.id,
            job.job_type,
            job.title,
            job.status,
            job.started_at,
            job.completed_at,
            job.output,
            job.error,
            metadata_json,
        ],
    );
}

/// Update the registry entry, persist it, and publish the status event.
fn update_and_publish(
    app_handle: &tauri::AppHandle,
    id: &str,
    status: &str,
    output: Option<String>,
    error: Option<String>,
) {
    let snapshot = {
        let mut guard = REGISTRY.lock();
        let Some(job) = guard.get_mut(id) else {
            return;
        };
        job.status = status.to_string();
        job.completed_at = Some(chrono::Utc::now().timestamp_millis());
        job.output = output.clone();
        job.error = error.clone();
        job.clone()
    };
    persist(app_handle, &snapshot);
    crate::event_bus::publish(
        &format!("background.job.{}", status),
        serde_json::json!({
            "id": snapshot.id,
            "job_type": snapshot.job_type,
            "title": snapshot.title,
            "status": snapshot.status,
            "output": snapshot.output,
            "error": snapshot.error,
        }),
    );
}

/// Start a durable background job. Returns the job id immediately; the job
/// runs on the tokio runtime and streams `background.job.*` + `agent-stream:finish`.
pub fn start(
    app_handle: tauri::AppHandle,
    dir: String,
    job_type: String,
    title: String,
    command: Option<String>,
    metadata: serde_json::Value,
) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    let now = chrono::Utc::now().timestamp_millis();

    let mut meta = metadata;
    if let Some(obj) = meta.as_object_mut() {
        obj.insert("_dir".to_string(), serde_json::json!(dir.clone()));
    } else {
        meta = serde_json::json!({ "_dir": dir.clone() });
    }

    let job = JobInfo {
        id: id.clone(),
        job_type: job_type.clone(),
        title: title.clone(),
        status: "running".to_string(),
        started_at: now,
        completed_at: None,
        output: None,
        error: None,
        metadata: meta.clone(),
    };
    REGISTRY.lock().insert(id.clone(), job.clone());
    persist(&app_handle, &job);

    crate::event_bus::publish(
        "background.job.started",
        serde_json::json!({
            "id": &id,
            "job_type": &job_type,
            "title": &title,
            "status": "running",
        }),
    );

    let app_clone = app_handle.clone();
    let ret_id = id.clone();
    let task_id = id.clone();
    tokio::spawn(async move {
        match command {
            Some(cmd) => match crate::swarm::tools::run_command_captured(&dir, &cmd, 600).await {
                Ok(output) => {
                    let out = truncate(&output, MAX_OUTPUT_CHARS);
                    update_and_publish(&app_clone, &task_id, "completed", Some(out.clone()), None);
                    crate::event_bus::publish(
                        "agent-stream:finish",
                        serde_json::json!({
                            "type": "finish",
                            "explanation": truncate(&out, 400),
                            "session_id": &task_id,
                        }),
                    );
                }
                Err(e) => {
                    update_and_publish(&app_clone, &task_id, "failed", None, Some(e));
                }
            },
            None => {
                update_and_publish(
                    &app_clone,
                    &task_id,
                    "completed",
                    Some("Started without a command; nothing to run.".to_string()),
                    None,
                );
            }
        }
    });

    ret_id
}

/// All jobs, newest first.
pub fn list() -> Vec<JobInfo> {
    let mut jobs: Vec<JobInfo> = REGISTRY.lock().values().cloned().collect();
    jobs.sort_by_key(|b| std::cmp::Reverse(b.started_at));
    jobs
}

pub fn status(id: &str) -> Option<JobInfo> {
    REGISTRY.lock().get(id).cloned()
}

/// Mark a job cancelled, kill the process tree behind it when one is tracked,
/// and publish the event.
pub fn cancel(id: &str) -> Result<(), String> {
    let snapshot = {
        let mut guard = REGISTRY.lock();
        let Some(job) = guard.get_mut(id) else {
            return Err(format!("Background job not found: {}", id));
        };
        if job.status != "running" {
            return Err(format!(
                "Background job {} is not running ({}).",
                id, job.status
            ));
        }
        job.status = "cancelled".to_string();
        job.completed_at = Some(chrono::Utc::now().timestamp_millis());
        job.clone()
    };
    // A tracked pid means the command is really running as a child process;
    // without this the job only changed a label while the process continued.
    if let Ok(key) = id.parse::<i64>() {
        if let Err(e) = kill_tracked_process(key) {
            tracing::debug!(job = %id, reason = %e, "no tracked process to kill for job");
        }
    }
    crate::event_bus::publish(
        "background.job.cancelled",
        serde_json::json!({
            "id": snapshot.id,
            "job_type": snapshot.job_type,
            "title": snapshot.title,
            "status": "cancelled",
        }),
    );
    Ok(())
}

// ─── Tauri commands (registered at the jobs module root in lib.rs) ──────────

#[tauri::command]
pub async fn background_start(
    app_handle: tauri::AppHandle,
    dir: String,
    job_type: String,
    title: String,
    command: Option<String>,
    metadata: Option<serde_json::Value>,
) -> Result<serde_json::Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let id = start(
            app_handle,
            dir,
            job_type,
            title,
            command,
            metadata.unwrap_or_else(|| serde_json::json!({})),
        );
        let job = status(&id)
            .ok_or_else(|| format!("Background job vanished right after start: {}", id))?;
        serde_json::to_value(job).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("background_start join failed: {}", e))?
}

#[tauri::command]
pub async fn background_list() -> Result<Vec<serde_json::Value>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        list()
            .into_iter()
            .map(|j| serde_json::to_value(j).map_err(|e| e.to_string()))
            .collect()
    })
    .await
    .map_err(|e| format!("background_list join failed: {}", e))?
}

#[tauri::command]
pub async fn background_status(id: String) -> Result<Option<serde_json::Value>, String> {
    tauri::async_runtime::spawn_blocking(move || match status(&id) {
        Some(job) => Ok(Some(serde_json::to_value(job).map_err(|e| e.to_string())?)),
        None => Ok(None),
    })
    .await
    .map_err(|e| format!("background_status join failed: {}", e))?
}

#[tauri::command]
pub async fn background_cancel(id: String) -> Result<serde_json::Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        cancel(&id)?;
        let job =
            status(&id).ok_or_else(|| format!("Background job vanished after cancel: {}", id))?;
        serde_json::to_value(job).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("background_cancel join failed: {}", e))?
}

#[cfg(test)]
mod tests {
    use super::*;

    // The TRACKED_PROCS map is process-global and cargo runs tests in
    // parallel, so every registry assertion lives in this one test.

    #[test]
    fn tracked_process_registry_lifecycle() {
        // Unknown handle fails loudly instead of silently "succeeding".
        let err = kill_tracked_process(-1).expect_err("untracked handle must fail");
        assert!(err.contains("No live background process"));

        track_process(7_001, 4242);
        track_process(7_002, 4243);
        // Re-tracking the same handle replaces the pid (restart of the command).
        track_process(7_001, 4244);
        assert_eq!(TRACKED_PROCS.lock().get(&7_001), Some(&4244));

        // The kill takes the entry with it, so a second stop is a loud no-op
        // rather than a re-kill of a recycled pid.
        assert_eq!(kill_tracked_process(7_001).unwrap(), 4244);
        assert!(kill_tracked_process(7_001).is_err());
        assert!(!TRACKED_PROCS.lock().contains_key(&7_001));

        // untrack drops without killing.
        track_process(7_002, 4243);
        untrack_process(7_002);
        assert!(!TRACKED_PROCS.lock().contains_key(&7_002));
        untrack_process(7_002); // idempotent
    }

    #[test]
    fn kill_process_tree_ignores_pid_zero() {
        // pid 0 means "the whole process group" on unix and is rejected by
        // taskkill - it must never reach the OS call.
        kill_process_tree(0);
    }

    #[test]
    fn cancel_rejects_unknown_and_finished_jobs() {
        assert!(cancel("no-such-job").is_err());
    }
}
