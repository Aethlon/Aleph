//! Resource Limiter Module
//! Tracks per-session resource usage, enforces configurable limits,
//! and emits resource alerts to the frontend.
//!
//! Key improvements over v1.0:
//!   * Cached `System` instance shared across polls (no per-call instantiation)
//!   * Two-sample CPU measurement for accurate per-process CPU%
//!   * Full process tree memory tracking via enumerated child PIDs
//!   * Proactive resource alerts via Tauri events
//!   * Idle session detection with configurable threshold
//!   * Lightweight `get_resource_summary` for fast polling

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::sync::{Arc, OnceLock};
use std::time::Instant;
use tauri::Emitter;
use tauri::Manager;

/// Per-session resource snapshot
#[derive(Clone, Debug, Serialize)]
pub struct SessionResources {
    pub session_id: String,
    pub memory_bytes: u64,
    pub cpu_percent: f32,
    pub pid: Option<u32>,
    pub uptime_seconds: u64,
    /// Whether the session has received no input recently
    pub idle: bool,
}

/// Global resource limits configuration
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ResourceLimits {
    pub max_sessions: usize,
    pub max_memory_mb_per_session: u64,
    pub max_total_memory_mb: u64,
    pub warn_memory_threshold_pct: f32,
}

impl Default for ResourceLimits {
    fn default() -> Self {
        Self {
            max_sessions: 99999,
            max_memory_mb_per_session: 512,
            max_total_memory_mb: 2048,
            warn_memory_threshold_pct: 80.0,
        }
    }
}

/// Aggregated resource report
#[derive(Clone, Debug, Serialize)]
pub struct ResourceReport {
    pub sessions: Vec<SessionResources>,
    pub total_sessions: usize,
    pub total_memory_mb: u64,
    pub system_memory_used_mb: u64,
    pub system_memory_total_mb: u64,
    pub system_cpu_percent: f32,
    pub limits: ResourceLimits,
    pub warnings: Vec<String>,
}

/// Lightweight summary suitable for high-frequency polling
#[derive(Clone, Debug, Serialize)]
pub struct ResourceSummary {
    pub total_sessions: usize,
    pub total_memory_mb: u64,
    pub session_count_warn: bool,
    pub memory_warn: bool,
    pub idle_sessions: Vec<String>,
}

static LIMITS: OnceLock<Arc<Mutex<ResourceLimits>>> = OnceLock::new();

fn get_limits() -> &'static Arc<Mutex<ResourceLimits>> {
    LIMITS.get_or_init(|| Arc::new(Mutex::new(ResourceLimits::default())))
}

/// Cached `System` instance — created once, refreshed per poll.
static SYSTEM: OnceLock<Mutex<sysinfo::System>> = OnceLock::new();

fn get_system() -> &'static Mutex<sysinfo::System> {
    SYSTEM.get_or_init(|| Mutex::new(sysinfo::System::new_all()))
}

/// Duration after which a session with no user input is considered idle.
const IDLE_THRESHOLD_S: u64 = 300; // 5 minutes
/// Free RAM threshold (MB) before emitting a memory pressure alert.
const MEMORY_PRESSURE_MB: u64 = 256;

/// Cap on simultaneous user-facing zed_terminal PTYs (the visible terminals).
/// Deliberately small: each PTY spawns a shell process + reader thread.
/// Configurable later via settings; enforced in the `terminal_create` path.
pub const MAX_USER_PTYS: usize = 12;

static USER_PTY_COUNT: OnceLock<Mutex<usize>> = OnceLock::new();

fn get_user_pty_count() -> &'static Mutex<usize> {
    USER_PTY_COUNT.get_or_init(|| Mutex::new(0))
}

/// Register a user-facing PTY before spawning it. Errors when the cap is
/// reached - the caller must NOT spawn in that case.
pub fn register_user_pty() -> Result<(), String> {
    let mut count = get_user_pty_count().lock();
    if *count >= MAX_USER_PTYS {
        return Err(format!(
            "Too many open terminals ({}). Close some and retry.",
            MAX_USER_PTYS
        ));
    }
    *count += 1;
    Ok(())
}

/// Release a previously registered user PTY. Saturates at zero so stray
/// double-releases can never wrap the counter upward or panic.
pub fn unregister_user_pty() {
    let mut count = get_user_pty_count().lock();
    *count = count.saturating_sub(1);
}

/// Current number of registered user PTYs (diagnostics/tests).
pub fn user_pty_count() -> usize {
    *get_user_pty_count().lock()
}

// ── Commands ──────────────────────────────────────────────────────────────────

/// Get a full resource report with per-session breakdown.
/// Heavier than `get_resource_summary` (walks process trees).
#[tauri::command]
pub async fn get_resource_report(app_handle: tauri::AppHandle) -> Result<ResourceReport, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app_handle.state::<crate::sessions::AppSessionState>();
        let mut sys = get_system().lock();
        sys.refresh_all();

        let limits = get_limits().lock().clone();

        let sessions_lock = state.sessions.lock();
        let total_sessions = sessions_lock.len();

        let mut session_resources = Vec::new();
        let mut total_session_memory: u64 = 0;

        for (id, session) in sessions_lock.iter() {
            let mut mem_bytes: u64 = 0;
            let mut cpu_pct: f32 = 0.0;

            // Walk the tracked process tree to sum memory
            let pids = session.child_pids.lock();
            for pid_val in pids.iter() {
                let spid = sysinfo::Pid::from(*pid_val as usize);
                if let Some(proc) = sys.process(spid) {
                    mem_bytes += proc.memory();
                    cpu_pct += proc.cpu_usage();
                }
            }

            // Fallback to immediate child if no tree pids are tracked
            if mem_bytes == 0 {
                if let Some(pid_val) = session.process.process_id() {
                    let spid = sysinfo::Pid::from(pid_val as usize);
                    if let Some(proc) = sys.process(spid) {
                        mem_bytes = proc.memory();
                        cpu_pct = proc.cpu_usage();
                    }
                }
            }

            total_session_memory += mem_bytes / 1024 / 1024;

            let uptime = session.created_at.elapsed().as_secs();
            let idle = session.last_input.lock().elapsed().as_secs() >= IDLE_THRESHOLD_S;

            session_resources.push(SessionResources {
                session_id: id.clone(),
                memory_bytes: mem_bytes,
                cpu_percent: cpu_pct,
                pid: session.process.process_id(),
                uptime_seconds: uptime,
                idle,
            });
        }

        drop(sessions_lock);

        let mut warnings = Vec::new();

        if total_sessions >= limits.max_sessions {
            warnings.push(format!(
                "Maximum session limit reached ({}/{})",
                total_sessions, limits.max_sessions
            ));
        }

        if total_session_memory > limits.max_total_memory_mb {
            warnings.push(format!(
                "Total session memory ({} MB) exceeds limit ({} MB)",
                total_session_memory, limits.max_total_memory_mb
            ));
        }

        let sys_mem_used = sys.used_memory() / 1024 / 1024;
        let sys_mem_total = sys.total_memory() / 1024 / 1024;
        let mem_pct = (sys_mem_used as f32 / sys_mem_total as f32) * 100.0;

        if mem_pct > limits.warn_memory_threshold_pct {
            warnings.push(format!(
                "System memory usage at {:.0}% ({} MB / {} MB)",
                mem_pct, sys_mem_used, sys_mem_total
            ));
        }

        for sr in &session_resources {
            let session_mem_mb = sr.memory_bytes / 1024 / 1024;
            if session_mem_mb > limits.max_memory_mb_per_session {
                warnings.push(format!(
                    "Session {} using {} MB (limit: {} MB)",
                    &sr.session_id[..6],
                    session_mem_mb,
                    limits.max_memory_mb_per_session
                ));
            }
        }

        let sys_cpu = sys.global_cpu_info().cpu_usage();

        Ok(ResourceReport {
            sessions: session_resources,
            total_sessions,
            total_memory_mb: total_session_memory,
            system_memory_used_mb: sys_mem_used,
            system_memory_total_mb: sys_mem_total,
            system_cpu_percent: sys_cpu,
            limits,
            warnings,
        })
    })
    .await
    .map_err(|e| format!("get_resource_report join failed: {}", e))?
}

/// Lightweight resource summary — fast, no process tree walking.
/// Suitable for high-frequency polling.
#[tauri::command]
pub async fn get_resource_summary(app_handle: tauri::AppHandle) -> Result<ResourceSummary, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app_handle.state::<crate::sessions::AppSessionState>();
        let mut sys = get_system().lock();
        sys.refresh_memory();

        let sessions = state.sessions.lock();
        let total_sessions = sessions.len();
        let mut total_memory: u64 = 0;
        let mut idle_sessions = Vec::new();

        for (id, session) in sessions.iter() {
            if let Some(pid) = session.process.process_id() {
                let spid = sysinfo::Pid::from(pid as usize);
                if let Some(proc) = sys.process(spid) {
                    total_memory += proc.memory() / 1024 / 1024;
                }
            }
            if session.last_input.lock().elapsed().as_secs() >= IDLE_THRESHOLD_S {
                idle_sessions.push(id.clone());
            }
        }
        drop(sessions);

        let limits = get_limits().lock();
        let session_count_warn = total_sessions >= limits.max_sessions;
        let memory_warn = total_memory > limits.max_total_memory_mb;
        drop(limits);

        Ok(ResourceSummary {
            total_sessions,
            total_memory_mb: total_memory,
            session_count_warn,
            memory_warn,
            idle_sessions,
        })
    })
    .await
    .map_err(|e| format!("get_resource_summary join failed: {}", e))?
}

/// Update resource limits
#[tauri::command]
pub async fn set_resource_limits(
    max_sessions: Option<usize>,
    max_memory_mb_per_session: Option<u64>,
    max_total_memory_mb: Option<u64>,
    warn_memory_threshold_pct: Option<f32>,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let mut limits = get_limits().lock();

        if let Some(v) = max_sessions {
            limits.max_sessions = v;
        }
        if let Some(v) = max_memory_mb_per_session {
            limits.max_memory_mb_per_session = v;
        }
        if let Some(v) = max_total_memory_mb {
            limits.max_total_memory_mb = v;
        }
        if let Some(v) = warn_memory_threshold_pct {
            limits.warn_memory_threshold_pct = v;
        }

        Ok(())
    })
    .await
    .map_err(|e| format!("set_resource_limits join failed: {}", e))?
}

/// Check if a new session can be created — considers both session count and
/// system memory pressure.
pub fn can_create_session(sessions_len: usize) -> Result<(), String> {
    let limits = get_limits().lock();

    if sessions_len >= limits.max_sessions {
        return Err(format!(
            "Maximum session limit reached ({}/{}) — close a terminal tab before opening a new one",
            sessions_len, limits.max_sessions
        ));
    }

    // Check system memory pressure
    let sys = get_system().lock();
    let free_mb = (sys.total_memory() - sys.used_memory()) / 1024 / 1024;
    if free_mb < MEMORY_PRESSURE_MB {
        return Err(format!(
            "System is low on memory ({} MB free). Close unused tabs before opening a new one.",
            free_mb
        ));
    }

    Ok(())
}

// ── Resource Alerts Background Thread ──────────────────────────────────────────

/// Start a background thread that periodically checks resource usage and
/// emits `resource-alert` events to the frontend when thresholds are crossed.
/// Returns a cancellation token that stops the thread when dropped.
pub fn start_resource_monitor(app: tauri::AppHandle) -> Arc<std::sync::atomic::AtomicBool> {
    let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let cancel_clone = cancel.clone();

    std::thread::spawn(move || {
        use std::sync::atomic::Ordering;
        let mut last_alert_time = Instant::now();
        let alert_cooldown = std::time::Duration::from_secs(30);

        while !cancel_clone.load(Ordering::Relaxed) {
            std::thread::sleep(std::time::Duration::from_secs(10));

            if crate::shutdown::is_shutting_down() {
                break;
            }

            let mut sys = get_system().lock();
            sys.refresh_memory();
            let free_mb = (sys.total_memory() - sys.used_memory()) / 1024 / 1024;
            let mem_pct = (sys.used_memory() as f32 / sys.total_memory() as f32) * 100.0;
            drop(sys);

            // Only alert every 30s to avoid notification spam
            if last_alert_time.elapsed() >= alert_cooldown {
                if free_mb < MEMORY_PRESSURE_MB {
                    let _ = app.emit("resource-alert", serde_json::json!({
                        "level": "warning",
                        "message": format!("Low memory: {} MB free ({}% used)", free_mb, mem_pct as u32),
                        "free_memory_mb": free_mb,
                        "memory_usage_pct": mem_pct,
                    }));
                    last_alert_time = Instant::now();
                    tracing::warn!(
                        free_mb = free_mb,
                        mem_pct = mem_pct,
                        "Memory pressure alert"
                    );
                }

                if mem_pct > 90.0 {
                    let _ = app.emit("resource-alert", serde_json::json!({
                        "level": "critical",
                        "message": format!("Critical memory usage: {}% — consider closing tabs", mem_pct as u32),
                        "free_memory_mb": free_mb,
                        "memory_usage_pct": mem_pct,
                    }));
                    last_alert_time = Instant::now();
                }
            }
        }
        tracing::info!("Resource monitor thread stopped");
    });

    cancel
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resource_limits_default_values() {
        let limits = ResourceLimits::default();
        assert_eq!(limits.max_sessions, 99999);
        assert_eq!(limits.max_memory_mb_per_session, 512);
        assert_eq!(limits.max_total_memory_mb, 2048);
        assert_eq!(limits.warn_memory_threshold_pct, 80.0);
    }

    #[test]
    fn resource_limits_serialization() {
        let limits = ResourceLimits {
            max_sessions: 10,
            max_memory_mb_per_session: 256,
            max_total_memory_mb: 1024,
            warn_memory_threshold_pct: 75.0,
        };
        let json = serde_json::to_string(&limits).unwrap();
        assert!(json.contains("max_sessions"));
        assert!(json.contains("10"));
        assert!(json.contains("256"));
        assert!(json.contains("1024"));
        assert!(json.contains("75.0"));
        // Verify JSON can be parsed as generic Value
        let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed["max_sessions"], 10);
        assert_eq!(parsed["max_memory_mb_per_session"], 256);
    }

    // Each test owns the process-wide limits across setup, update and assertion.
    static LIMITS_TEST: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    #[tokio::test]
    async fn set_resource_limits_updates_single_field() {
        let _guard = LIMITS_TEST.lock().await;
        // Reset the global limits to defaults first
        {
            let mut limits = get_limits().lock();
            *limits = ResourceLimits::default();
        }
        let result = set_resource_limits(Some(50), None, None, None).await;
        assert!(result.is_ok());
        let limits = get_limits().lock();
        assert_eq!(limits.max_sessions, 50);
        assert_eq!(limits.max_memory_mb_per_session, 512); // unchanged
    }

    #[tokio::test]
    async fn set_resource_limits_updates_multiple_fields() {
        let _guard = LIMITS_TEST.lock().await;
        {
            let mut limits = get_limits().lock();
            *limits = ResourceLimits::default();
        }
        let result = set_resource_limits(Some(20), Some(128), Some(512), Some(90.0)).await;
        assert!(result.is_ok());
        let limits = get_limits().lock();
        assert_eq!(limits.max_sessions, 20);
        assert_eq!(limits.max_memory_mb_per_session, 128);
        assert_eq!(limits.max_total_memory_mb, 512);
        assert_eq!(limits.warn_memory_threshold_pct, 90.0);
    }

    #[tokio::test]
    async fn set_resource_limits_preserves_unset_fields() {
        let _guard = LIMITS_TEST.lock().await;
        {
            let mut limits = get_limits().lock();
            *limits = ResourceLimits::default();
            limits.max_total_memory_mb = 4096;
            limits.warn_memory_threshold_pct = 60.0;
        }
        let result = set_resource_limits(Some(100), None, None, None).await;
        assert!(result.is_ok());
        let limits = get_limits().lock();
        assert_eq!(limits.max_sessions, 100);
        assert_eq!(limits.max_total_memory_mb, 4096); // preserved
        assert_eq!(limits.warn_memory_threshold_pct, 60.0); // preserved
    }

    #[test]
    fn can_create_session_allows_within_limits() {
        let _guard = LIMITS_TEST.blocking_lock();
        {
            let mut limits = get_limits().lock();
            limits.max_sessions = 10;
        }
        let result = can_create_session(5);
        assert!(result.is_ok());
    }

    #[test]
    fn can_create_session_rejects_at_limit() {
        let _guard = LIMITS_TEST.blocking_lock();
        {
            let mut limits = get_limits().lock();
            limits.max_sessions = 5;
        }
        let result = can_create_session(5);
        assert!(result.is_err());
        assert!(result.unwrap_err().contains("Maximum session limit"));
    }

    #[test]
    fn can_create_session_rejects_above_limit() {
        let _guard = LIMITS_TEST.blocking_lock();
        {
            let mut limits = get_limits().lock();
            limits.max_sessions = 3;
        }
        let result = can_create_session(10);
        assert!(result.is_err());
    }

    #[test]
    fn default_max_sessions_is_high_enough() {
        let limits = ResourceLimits::default();
        assert!(limits.max_sessions > 100);
    }

    #[test]
    fn memory_thresholds_are_reasonable() {
        let limits = ResourceLimits::default();
        assert!(limits.max_memory_mb_per_session > 0);
        assert!(limits.max_memory_mb_per_session <= 1024 * 1024); // not insane
        assert!(limits.max_total_memory_mb > 0);
        assert!(limits.warn_memory_threshold_pct > 0.0);
        assert!(limits.warn_memory_threshold_pct <= 100.0);
    }

    #[test]
    fn session_resources_serialization() {
        let sr = SessionResources {
            session_id: "abc123".to_string(),
            memory_bytes: 100 * 1024 * 1024,
            cpu_percent: 25.5,
            pid: Some(12345),
            uptime_seconds: 3600,
            idle: false,
        };
        let json = serde_json::to_string(&sr).unwrap();
        assert!(json.contains("\"session_id\""));
        assert!(json.contains("\"memory_bytes\""));
        let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed["session_id"], "abc123");
        assert_eq!(parsed["memory_bytes"], 100 * 1024 * 1024);
        assert_eq!(parsed["cpu_percent"], 25.5);
        assert_eq!(parsed["pid"], 12345);
        assert!(!parsed["idle"].as_bool().unwrap());
    }

    #[test]
    fn session_resources_idle_true() {
        let sr = SessionResources {
            session_id: "idle-session".to_string(),
            memory_bytes: 0,
            cpu_percent: 0.0,
            pid: None,
            uptime_seconds: 600,
            idle: true,
        };
        assert!(sr.idle);
    }

    #[test]
    fn resource_report_serialization() {
        let rr = ResourceReport {
            sessions: vec![],
            total_sessions: 3,
            total_memory_mb: 1024,
            system_memory_used_mb: 4096,
            system_memory_total_mb: 8192,
            system_cpu_percent: 45.0,
            limits: ResourceLimits::default(),
            warnings: vec!["test warning".to_string()],
        };
        let json = serde_json::to_string(&rr).unwrap();
        assert!(json.contains("\"total_sessions\""));
        assert!(json.contains("\"warnings\""));
        assert!(json.contains("test warning"));
    }

    #[test]
    fn resource_report_with_warnings() {
        let rr = ResourceReport {
            sessions: vec![],
            total_sessions: 0,
            total_memory_mb: 0,
            system_memory_used_mb: 0,
            system_memory_total_mb: 0,
            system_cpu_percent: 0.0,
            limits: ResourceLimits::default(),
            warnings: vec![],
        };
        assert!(rr.warnings.is_empty());
    }

    #[test]
    fn resource_summary_serialization() {
        let rs = ResourceSummary {
            total_sessions: 4,
            total_memory_mb: 512,
            session_count_warn: false,
            memory_warn: true,
            idle_sessions: vec!["session-1".to_string()],
        };
        let json = serde_json::to_string(&rs).unwrap();
        assert!(json.contains("\"total_sessions\""));
    }

    #[test]
    fn warn_threshold_is_valid_percentage() {
        let limits = ResourceLimits::default();
        assert!(
            limits.warn_memory_threshold_pct >= 0.0 && limits.warn_memory_threshold_pct <= 100.0,
            "warn threshold should be between 0 and 100, got {}",
            limits.warn_memory_threshold_pct
        );
    }

    #[tokio::test]
    async fn set_resource_limits_none_preserves_all() {
        let _guard = LIMITS_TEST.lock().await;
        {
            let mut limits = get_limits().lock();
            *limits = ResourceLimits {
                max_sessions: 42,
                max_memory_mb_per_session: 300,
                max_total_memory_mb: 1500,
                warn_memory_threshold_pct: 70.0,
            };
        }
        let result = set_resource_limits(None, None, None, None).await;
        assert!(result.is_ok());
        let limits = get_limits().lock();
        assert_eq!(limits.max_sessions, 42);
        assert_eq!(limits.max_memory_mb_per_session, 300);
        assert_eq!(limits.max_total_memory_mb, 1500);
        assert_eq!(limits.warn_memory_threshold_pct, 70.0);
    }

    #[test]
    fn resource_limits_clone_is_independent() {
        let limits1 = ResourceLimits {
            max_sessions: 10,
            max_memory_mb_per_session: 100,
            max_total_memory_mb: 500,
            warn_memory_threshold_pct: 50.0,
        };
        let limits2 = limits1.clone();
        assert_eq!(limits2.max_sessions, 10);
        assert_eq!(limits2.max_memory_mb_per_session, 100);
    }

    // -- User PTY counter -----------------------------------------------------
    // NOTE: single serialized test - the counter is process-global and cargo
    // runs test fns in parallel, so all wraparound assertions live here.

    #[test]
    fn user_pty_counter_register_unregister_and_wraparound() {
        let start = user_pty_count();

        // Register/unregister pairs return to the starting count.
        for _ in 0..3 {
            assert!(register_user_pty().is_ok());
        }
        assert_eq!(user_pty_count(), start + 3);
        for _ in 0..3 {
            unregister_user_pty();
        }
        assert_eq!(user_pty_count(), start);

        // Unregistering below zero saturates - never wraps.
        for _ in 0..25 {
            unregister_user_pty();
        }
        assert_eq!(user_pty_count(), 0);

        // Filling to the cap works; one past the cap is rejected and leaves
        // the count unchanged (no off-by-one leak on the rejected slot).
        while register_user_pty().is_ok() {}
        let full = user_pty_count();
        assert_eq!(full, MAX_USER_PTYS);
        assert!(register_user_pty().is_err());
        assert_eq!(user_pty_count(), full);

        // Long run of cycles never drifts or wraps: every successful register
        // is paired with exactly one unregister, whatever the starting count.
        for _ in 0..1000 {
            let before = user_pty_count();
            if register_user_pty().is_ok() {
                assert_eq!(user_pty_count(), before + 1);
                unregister_user_pty();
            }
            assert_eq!(user_pty_count(), before);
        }
        assert_eq!(user_pty_count(), full);

        // Drain back down for other tests.
        for _ in 0..full {
            unregister_user_pty();
        }
        assert_eq!(user_pty_count(), 0);
    }
}
