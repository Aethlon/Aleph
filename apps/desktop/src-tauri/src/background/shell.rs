//! Guarded background shell transport.
//!
//! The agent's `run_command` tool may start a long job; the UI's terminal may
//! start one too. Both go through this module so every job has one identity,
//! one log, one timeout and one kill path:
//!
//! * a stable `job_id` (`sh_<uuid>`) returned immediately;
//! * the same classifier the rest of the app uses (`blocked` / `confirm` /
//!   `safe`), with a `confirm` job only starting when the caller already passed
//!   the permission gate;
//! * a bounded timeout (default 15 min, max 1 h) enforced by killing the whole
//!   process tree, not just the direct child;
//! * cancel by job id, which kills the tree and marks the job, while the reaper
//!   thread notices the status change and never overwrites it.

use lazy_static::lazy_static;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

pub const DEFAULT_TIMEOUT_SECS: u64 = 900;
pub const MAX_TIMEOUT_SECS: u64 = 3600;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ShellJobStatus {
    Running,
    Completed,
    Failed,
    TimedOut,
    Cancelled,
}

impl ShellJobStatus {
    pub fn is_running(self) -> bool {
        self == ShellJobStatus::Running
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShellJob {
    pub job_id: String,
    pub command: String,
    pub pid: u32,
    pub log_path: String,
    pub status: ShellJobStatus,
    /// `auto` for a safe command, `confirmed` when the permission gate allowed
    /// a `confirm`-class command. Never claims approval that did not happen.
    pub approval: String,
    pub timeout_secs: u64,
    pub started_at: i64,
    pub ended_at: Option<i64>,
    pub exit_code: Option<i32>,
    /// Harness session that owns the job. Sent to the UI so the work pill can
    /// scope background shells to the conversation that started them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    owner_session: Option<String>,
}

lazy_static! {
    static ref JOBS: Mutex<HashMap<String, ShellJob>> = Mutex::new(HashMap::new());
    static ref PIDS: Mutex<HashMap<String, u32>> = Mutex::new(HashMap::new());
    /// Jobs the caller is waiting on. Their completion is returned inline, so
    /// the owner must not also receive a "background command finished" notice.
    /// `promote` removes a job from this set when a steer turns a foreground
    /// wait into real background work.
    static ref QUIET: Mutex<HashSet<String>> = Mutex::new(HashSet::new());
}

/// A fresh job id. The prefix keeps logs and events obvious in a mixed stream.
pub fn new_job_id() -> String {
    format!("sh_{}", uuid::Uuid::new_v4())
}

/// Clamp a requested timeout to something a supervisor can actually enforce.
/// `None` means "the caller did not choose"; a background server gets 15 min.
pub fn clamp_timeout(requested: Option<u64>) -> u64 {
    requested
        .unwrap_or(DEFAULT_TIMEOUT_SECS)
        .clamp(1, MAX_TIMEOUT_SECS)
}

/// True when a command must be explicitly approved before it may start.
pub fn needs_approval(risk: crate::db::chat::CommandRisk) -> bool {
    matches!(risk, crate::db::chat::CommandRisk::Confirm)
}

/// Classify against the project root and return the label recorded on the job.
pub fn classify(command: &str, dir: &str) -> (crate::db::chat::CommandRisk, &'static str) {
    crate::db::chat::classify_agent_command_in_sandbox(command, dir)
}

fn approval_label(risk: crate::db::chat::CommandRisk) -> &'static str {
    match risk {
        crate::db::chat::CommandRisk::Safe => "auto",
        crate::db::chat::CommandRisk::Confirm => "confirmed",
        crate::db::chat::CommandRisk::Blocked => "blocked",
    }
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn short_command(command: &str) -> String {
    let mut text: String = command.chars().take(120).collect();
    if command.chars().count() > 120 {
        text.push('…');
    }
    text
}

fn emit(event: &str, job: &ShellJob) {
    crate::event_bus::publish(
        event,
        serde_json::json!({
            "job_id": job.job_id,
            "command": job.command,
            "pid": job.pid,
            "log": job.log_path,
            "status": job.status,
            "approval": job.approval,
            "timeout_secs": job.timeout_secs,
            "started_at": job.started_at,
            "ended_at": job.ended_at,
            "exit_code": job.exit_code,
            "owner_session": job.owner_session,
        }),
    );
}

fn finish(job_id: &str, status: ShellJobStatus, exit_code: Option<i32>) {
    let snapshot = {
        let mut jobs = JOBS.lock();
        let Some(job) = jobs.get_mut(job_id) else {
            return;
        };
        // Cancel/timeout may have already settled the job. The reaper must not
        // turn that into "completed" just because the killed process exited.
        if !job.status.is_running() {
            return;
        }
        job.status = status;
        job.ended_at = Some(now_ms());
        job.exit_code = exit_code;
        job.clone()
    };
    PIDS.lock().remove(job_id);
    let event = match status {
        ShellJobStatus::Completed => "background.shell.completed",
        ShellJobStatus::Failed => "background.shell.failed",
        ShellJobStatus::TimedOut => "background.shell.timed_out",
        ShellJobStatus::Cancelled => "background.shell.cancelled",
        ShellJobStatus::Running => "background.shell.running",
    };
    emit(event, &snapshot);
    // A foreground `run_command` is tracked here too, so it gets one log, one
    // timeout and one kill path. Its caller is still waiting for the inline
    // result, so only a promoted (or natively background) job notifies the
    // owner. `remove` doubles as the cleanup for the quiet set.
    if !QUIET.lock().remove(job_id) {
        notify_owner(&snapshot);
    }
    tracing::info!(job = %snapshot.job_id, pid = snapshot.pid, status = ?snapshot.status, "background shell finished");
}

fn notify_owner(job: &ShellJob) {
    let Some(session) = job.owner_session.as_deref() else {
        return;
    };
    let title = match job.status {
        ShellJobStatus::Completed => "Background command completed",
        ShellJobStatus::Failed => "Background command failed",
        ShellJobStatus::TimedOut => "Background command timed out",
        ShellJobStatus::Cancelled => "Background command cancelled",
        ShellJobStatus::Running => return,
    };
    let tail = crate::swarm::tools::read_log_tail(Path::new(&job.log_path), 1200);
    let outcome = crate::swarm::tools::background_done_message(
        &short_command(&job.command),
        job.pid,
        job.exit_code,
        &tail,
        title,
    );
    let detail = format!("Job {}. Log: {}\n{}", job.job_id, job.log_path, outcome);
    let was_running = crate::agent::harness::publish_system_notice(session, title, &detail);
    if !was_running {
        crate::agent::harness::continue_after_background(session, title, &detail);
    }
}

fn spawn_reaper(mut child: Child, job_id: String, pid: u32, timeout_secs: u64) {
    std::thread::spawn(move || {
        let started = Instant::now();
        loop {
            // Cancel or a sibling timeout path may have settled the job; the
            // process is already dying, so reap it and leave the status alone.
            let running = JOBS
                .lock()
                .get(&job_id)
                .map(|job| job.status.is_running())
                .unwrap_or(false);
            if !running {
                let _ = child.wait();
                PIDS.lock().remove(&job_id);
                return;
            }

            match child.try_wait() {
                Ok(Some(status)) => {
                    let code = status.code();
                    let final_status = if status.success() {
                        ShellJobStatus::Completed
                    } else {
                        ShellJobStatus::Failed
                    };
                    finish(&job_id, final_status, code);
                    return;
                }
                Ok(None) => {}
                Err(error) => {
                    finish(&job_id, ShellJobStatus::Failed, None);
                    tracing::warn!(job = %job_id, %error, "background shell wait failed");
                    return;
                }
            }

            if started.elapsed() >= Duration::from_secs(timeout_secs) {
                crate::background::jobs::kill_process_tree(pid);
                let _ = child.wait();
                finish(&job_id, ShellJobStatus::TimedOut, None);
                return;
            }

            std::thread::sleep(Duration::from_millis(200));
        }
    });
}

/// Start a guarded shell job that the agent does not wait for. Returns as soon
/// as the process is spawned; completion is delivered on the event bus and to
/// the agent session.
pub fn start(
    dir: &str,
    command: &str,
    requested_timeout: Option<u64>,
    approved: bool,
    envs: Vec<(String, String)>,
    session_id: Option<String>,
) -> Result<ShellJob, String> {
    start_inner(
        dir,
        command,
        requested_timeout,
        approved,
        envs,
        session_id,
        true,
    )
}

/// Start a guarded shell job whose caller *is* waiting for the result. It is
/// tracked exactly like a background job (log, PID, timeout, kill path), but
/// completion is not also delivered as a system notice. `promote` flips that
/// when a steer arrives and the caller stops waiting.
pub fn start_quiet(
    dir: &str,
    command: &str,
    requested_timeout: Option<u64>,
    approved: bool,
    envs: Vec<(String, String)>,
    session_id: Option<String>,
) -> Result<ShellJob, String> {
    start_inner(
        dir,
        command,
        requested_timeout,
        approved,
        envs,
        session_id,
        false,
    )
}

fn start_inner(
    dir: &str,
    command: &str,
    requested_timeout: Option<u64>,
    approved: bool,
    envs: Vec<(String, String)>,
    session_id: Option<String>,
    notify_owner_on_finish: bool,
) -> Result<ShellJob, String> {
    let (risk, reason) = classify(command, dir);
    if matches!(risk, crate::db::chat::CommandRisk::Blocked) {
        return Err(format!("Background command blocked: {reason}"));
    }
    if needs_approval(risk) && !approved {
        return Err(format!(
            "approval_required: {reason}. Approve the command, then start it again."
        ));
    }

    let timeout_secs = clamp_timeout(requested_timeout);
    let job_id = new_job_id();
    let root = Path::new(dir);
    let log_dir = root.join(".haru").join("command-logs");
    std::fs::create_dir_all(&log_dir)
        .map_err(|e| format!("Could not create the command log directory: {e}"))?;
    let log_path = log_dir.join(format!("{job_id}.log"));
    let mut log = std::fs::File::create(&log_path)
        .map_err(|e| format!("Could not create the command log: {e}"))?;
    let _ = writeln!(
        log,
        "# HARU background job {job_id}\n# command: {command}\n# timeout: {timeout_secs}s\n"
    );
    let log_err = log
        .try_clone()
        .map_err(|e| format!("Could not open the command log: {e}"))?;

    let mut process: Command = crate::proc::shell_command(command);
    process.current_dir(root);
    if !envs.is_empty() {
        process.envs(envs.iter().map(|(key, value)| (key, value)));
    }
    process
        .stdin(Stdio::null())
        .stdout(Stdio::from(log))
        .stderr(Stdio::from(log_err));
    let child = process
        .spawn()
        .map_err(|e| format!("Failed to spawn background command: {e}"))?;
    let pid = child.id();

    let job = ShellJob {
        job_id: job_id.clone(),
        command: command.to_string(),
        pid,
        log_path: log_path.to_string_lossy().to_string(),
        status: ShellJobStatus::Running,
        approval: approval_label(risk).to_string(),
        timeout_secs,
        started_at: now_ms(),
        ended_at: None,
        exit_code: None,
        owner_session: session_id,
    };
    JOBS.lock().insert(job_id.clone(), job.clone());
    PIDS.lock().insert(job_id.clone(), pid);
    if !notify_owner_on_finish {
        QUIET.lock().insert(job_id.clone());
    }
    emit("background.shell.started", &job);
    tracing::info!(job = %job.job_id, pid, timeout_secs, approval = %job.approval, "background shell started");

    spawn_reaper(child, job_id, pid, timeout_secs);
    Ok(job)
}

/// All jobs, newest first.
pub fn list() -> Vec<ShellJob> {
    let mut jobs: Vec<ShellJob> = JOBS.lock().values().cloned().collect();
    jobs.sort_by_key(|job| std::cmp::Reverse(job.started_at));
    jobs
}

pub fn status(job_id: &str) -> Option<ShellJob> {
    JOBS.lock().get(job_id).cloned()
}

/// Cancel a running job by id. The process tree is killed first; the reaper
/// then observes the non-running status and only reaps.
pub fn cancel(job_id: &str) -> Result<ShellJob, String> {
    let snapshot = {
        let mut jobs = JOBS.lock();
        let Some(job) = jobs.get_mut(job_id) else {
            return Err(format!("Background shell job not found: {job_id}"));
        };
        if !job.status.is_running() {
            return Err(format!(
                "Background shell job {job_id} is not running ({:?}).",
                job.status
            ));
        }
        job.status = ShellJobStatus::Cancelled;
        job.ended_at = Some(now_ms());
        job.clone()
    };
    if let Some(pid) = PIDS.lock().remove(job_id) {
        crate::background::jobs::kill_process_tree(pid);
    }
    emit("background.shell.cancelled", &snapshot);
    if !QUIET.lock().remove(job_id) {
        notify_owner(&snapshot);
    }
    tracing::info!(job = %snapshot.job_id, pid = snapshot.pid, "background shell cancelled");
    Ok(snapshot)
}

/// Turn a foreground job into a delivered background job. Called when a steer
/// arrives while `run_command` is waiting: the process keeps running, its log
/// keeps filling, and the normal completion notice is now the delivery path.
pub fn promote(job_id: &str) -> Result<ShellJob, String> {
    let job = JOBS
        .lock()
        .get(job_id)
        .cloned()
        .ok_or_else(|| format!("Background shell job not found: {job_id}"))?;
    QUIET.lock().remove(job_id);
    Ok(job)
}

// -- Tauri commands ----------------------------------------------------------

#[tauri::command]
pub fn shell_job_list() -> Vec<ShellJob> {
    list()
}

#[tauri::command]
pub fn shell_job_start(
    dir: String,
    command: String,
    timeout_secs: Option<u64>,
    approved: Option<bool>,
) -> Result<ShellJob, String> {
    start(
        &dir,
        &command,
        timeout_secs,
        approved.unwrap_or(false),
        Vec::new(),
        None,
    )
}

#[tauri::command]
pub fn shell_job_status(job_id: String) -> Option<ShellJob> {
    status(&job_id)
}

#[tauri::command]
pub fn shell_job_cancel(job_id: String) -> Result<ShellJob, String> {
    cancel(&job_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn job_ids_are_prefixed_and_unique() {
        let a = new_job_id();
        let b = new_job_id();
        assert!(a.starts_with("sh_"));
        assert!(a.len() > 10);
        assert_ne!(a, b);
    }

    #[test]
    fn timeout_is_bounded_and_defaults_to_fifteen_minutes() {
        assert_eq!(clamp_timeout(None), 900);
        assert_eq!(clamp_timeout(Some(0)), 1);
        assert_eq!(clamp_timeout(Some(1)), 1);
        assert_eq!(clamp_timeout(Some(60)), 60);
        assert_eq!(clamp_timeout(Some(99_999)), 3600);
    }

    #[test]
    fn confirm_commands_need_approval_and_blocked_commands_do_not_start() {
        assert!(needs_approval(crate::db::chat::CommandRisk::Confirm));
        assert!(!needs_approval(crate::db::chat::CommandRisk::Safe));
        let (risk, reason) = classify("git reset --hard HEAD", ".");
        assert!(matches!(risk, crate::db::chat::CommandRisk::Blocked));
        assert!(!reason.is_empty());
    }

    #[test]
    fn approval_labels_never_overstate() {
        assert_eq!(approval_label(crate::db::chat::CommandRisk::Safe), "auto");
        assert_eq!(
            approval_label(crate::db::chat::CommandRisk::Confirm),
            "confirmed"
        );
        assert_eq!(
            approval_label(crate::db::chat::CommandRisk::Blocked),
            "blocked"
        );
    }

    #[test]
    fn cancel_unknown_job_is_a_loud_error() {
        assert!(cancel("sh_missing").is_err());
    }

    #[test]
    fn cancelled_status_is_terminal_for_the_reaper() {
        let id = new_job_id();
        JOBS.lock().insert(
            id.clone(),
            ShellJob {
                job_id: id.clone(),
                command: "test".to_string(),
                pid: 0,
                log_path: String::new(),
                status: ShellJobStatus::Cancelled,
                approval: "auto".to_string(),
                timeout_secs: 1,
                started_at: 0,
                ended_at: Some(0),
                exit_code: None,
                owner_session: None,
            },
        );
        finish(&id, ShellJobStatus::Completed, Some(0));
        assert_eq!(status(&id).unwrap().status, ShellJobStatus::Cancelled);
        JOBS.lock().remove(&id);
    }
}
