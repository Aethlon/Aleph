// Task manager backend - one flat list of everything HARU is running.
//
// A "task" is any of three things, and the task manager has to show all three
// with the same columns (label, command, directory, status):
//
//   terminal ? a live `zed_terminal` PTY. This is the user's own interactive
//              shell, so it is read (never spawned, never killed) from the
//              manager that owns it.
//   job      ? a durable `background::jobs` entry, the opencode-style long
//              running job.
//   command  ? a chat background command from `db::chat::run_command_background`.
//              These are keyed by `msg_id`, which is exactly the handle
//              `kill_background_command` takes - so the task manager reuses it
//              rather than adding a second kill path.
//
// Nothing here spawns a process. The only kill paths are the commands that
// already exist (`terminal_kill`, `background_cancel`, `kill_background_command`).

use serde::Serialize;
use std::time::Instant;
use tauri::Manager;

#[derive(Clone, Debug, Serialize)]
pub struct TaskInfo {
    /// Backend handle: PTY id, job id, or the chat `msg_id` as a string.
    pub id: String,
    /// `terminal` | `job` | `command`
    pub kind: String,
    pub title: String,
    /// The shell executable for a terminal, the command line otherwise.
    pub command: String,
    pub cwd: String,
    pub status: String,
    pub pid: Option<u32>,
    /// `msg_id` for chat background commands - the key `kill_background_command` takes.
    pub handle: Option<i64>,
    pub started_at: i64,
    pub elapsed_ms: i64,
    /// Whether the frontend has a kill path that can actually stop this.
    pub killable: bool,
    pub detail: Option<String>,
}

fn now_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn short_name(shell: &str) -> String {
    shell
        .trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or(shell)
        .to_string()
}

/// Live PTYs, with enough detail for the list to be useful. The frontend maps
/// the `id` back to the terminal tab that owns the PTY so "focus" can work.
fn collect_terminal_tasks(app: &tauri::AppHandle) -> Vec<TaskInfo> {
    let manager = app.state::<crate::zed_terminal::TerminalManager>();
    let sessions = manager.sessions.lock();
    sessions
        .iter()
        .map(|(id, session)| {
            let alive = session.is_alive.load(std::sync::atomic::Ordering::Relaxed);
            let pid = session.child.lock().process_id();
            let started =
                now_millis().saturating_sub(session.created_at.elapsed().as_millis() as i64);
            TaskInfo {
                id: id.clone(),
                kind: "terminal".to_string(),
                title: short_name(&session.shell),
                command: session.shell.clone(),
                cwd: session.cwd.clone(),
                status: if alive { "running" } else { "exited" }.to_string(),
                pid,
                handle: None,
                started_at: started,
                elapsed_ms: session.created_at.elapsed().as_millis() as i64,
                // A dead PTY is already gone; offering a kill would lie.
                killable: alive,
                detail: None,
            }
        })
        .collect()
}

/// Durable background jobs from the in-memory registry.
fn collect_job_tasks() -> Vec<TaskInfo> {
    crate::background::jobs::list()
        .into_iter()
        .map(|job| {
            let running = job.status == "running";
            let completed = job.completed_at.unwrap_or(0);
            let started = if completed > 0 && completed >= job.started_at {
                completed - job.started_at
            } else {
                now_millis().saturating_sub(job.started_at)
            };
            TaskInfo {
                id: job.id.clone(),
                kind: "job".to_string(),
                title: job.title.clone(),
                command: job
                    .metadata
                    .get("command")
                    .and_then(|c| c.as_str())
                    .unwrap_or_default()
                    .to_string(),
                cwd: job
                    .metadata
                    .get("_dir")
                    .and_then(|d| d.as_str())
                    .unwrap_or_default()
                    .to_string(),
                status: job.status.clone(),
                pid: None,
                handle: None,
                started_at: job.started_at,
                elapsed_ms: started,
                killable: running,
                detail: job.error.clone(),
            }
        })
        .collect()
}

/// Chat background commands still marked `running` in the project database.
///
/// The registry that tracks their pids (`background::jobs::TRACKED_PROCS`) is
/// private to that module, and the row is the durable record the chat UI
/// already renders - so this reads the same rows rather than reaching past the
/// module boundary. A row can be `running` while nothing is live (the runner
/// died without updating it); `kill_background_command` fails loudly in that
/// case, which is the correct behaviour for a Stop button.
fn collect_command_tasks(app: &tauri::AppHandle, project_dir: &str) -> Vec<TaskInfo> {
    if project_dir.trim().is_empty() {
        return Vec::new();
    }
    let Ok(conn) = crate::indexer::db::get_db_connection(app, project_dir) else {
        return Vec::new();
    };
    let Ok(mut stmt) = conn.prepare(
        "SELECT id, command, timestamp FROM chat_history
         WHERE status = 'running' AND command IS NOT NULL AND command <> '' ORDER BY id ASC",
    ) else {
        return Vec::new();
    };
    let now = now_millis();
    let rows = stmt.query_map(rusqlite::params![], |row| {
        Ok((
            row.get::<_, i64>(0)?,
            row.get::<_, Option<String>>(1)?,
            row.get::<_, i64>(2)?,
        ))
    });
    let Ok(rows) = rows else {
        return Vec::new();
    };
    rows.flatten()
        .map(|(id, command, timestamp)| {
            command_task_from_row(id, command.unwrap_or_default(), timestamp, project_dir, now)
        })
        .collect()
}

/// Row ? task, extracted so the mapping (in particular the `handle` that
/// `kill_background_command` keys on) is testable without a live database.
fn command_task_from_row(
    id: i64,
    command: String,
    timestamp: i64,
    project_dir: &str,
    now: i64,
) -> TaskInfo {
    TaskInfo {
        id: id.to_string(),
        kind: "command".to_string(),
        title: command.clone(),
        command,
        cwd: project_dir.to_string(),
        status: "running".to_string(),
        pid: None,
        handle: Some(id),
        started_at: timestamp,
        elapsed_ms: now.saturating_sub(timestamp).max(0),
        killable: true,
        detail: None,
    }
}

/// Everything that is running right now: terminals, background jobs and chat
/// background commands, in one array.
#[tauri::command]
pub async fn haru_task_list(
    app: tauri::AppHandle,
    dir: Option<String>,
) -> Result<Vec<TaskInfo>, String> {
    let started = Instant::now();
    let mut tasks = collect_terminal_tasks(&app);
    tasks.extend(collect_job_tasks());
    if let Some(dir) = dir {
        tasks.extend(collect_command_tasks(&app, &dir));
    }
    tracing::debug!(
        count = tasks.len(),
        elapsed_ms = started.elapsed().as_millis() as u64,
        "haru_task_list"
    );
    Ok(tasks)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_name_strips_directories() {
        assert_eq!(
            short_name("C:\\Windows\\System32\\WindowsPowerShell\\v1.0\\powershell.exe"),
            "powershell.exe"
        );
        assert_eq!(short_name("/bin/zsh"), "zsh");
        assert_eq!(short_name("cmd"), "cmd");
    }

    #[test]
    fn short_name_survives_trailing_separator() {
        assert_eq!(short_name("/usr/bin/"), "bin");
        assert_eq!(short_name(""), "");
    }

    #[test]
    fn task_info_serialises_with_the_field_names_the_frontend_expects() {
        let task = TaskInfo {
            id: "pty-1".to_string(),
            kind: "terminal".to_string(),
            title: "powershell.exe".to_string(),
            command: "powershell.exe".to_string(),
            cwd: "C:/dev".to_string(),
            status: "running".to_string(),
            pid: Some(4242),
            handle: None,
            started_at: 1,
            elapsed_ms: 2,
            killable: true,
            detail: None,
        };
        let json = serde_json::to_value(&task).unwrap();
        for field in [
            "id",
            "kind",
            "title",
            "command",
            "cwd",
            "status",
            "pid",
            "handle",
            "started_at",
            "elapsed_ms",
            "killable",
            "detail",
        ] {
            assert!(json.get(field).is_some(), "missing field {field}");
        }
        // The frontend reads these as camel-free snake_case.
        assert_eq!(json["elapsed_ms"], 2);
    }

    #[test]
    fn command_rows_carry_the_msg_id_kill_background_command_needs() {
        // The task manager's Stop button calls `kill_background_command(msg_id)`;
        // if `handle` ever stopped being the msg_id the button would be a no-op
        // that still reported success.
        let task = command_task_from_row(91, "npm run dev".to_string(), 1_000, "/p", 6_000);
        assert_eq!(task.handle, Some(91));
        assert_eq!(task.id, "91");
        assert_eq!(task.kind, "command");
        assert!(task.killable);
        assert_eq!(task.cwd, "/p");
        assert_eq!(task.elapsed_ms, 5_000);
        assert_eq!(task.started_at, 1_000);
    }

    #[test]
    fn command_elapsed_never_goes_negative_on_a_clock_skew() {
        let task = command_task_from_row(1, "x".to_string(), 10_000, "/p", 1_000);
        assert_eq!(task.elapsed_ms, 0);
    }
}
