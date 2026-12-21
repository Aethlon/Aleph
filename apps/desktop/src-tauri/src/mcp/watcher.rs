//! Hot reload for `~/.haru/mcp.json`.
//!
//! Servers are started once at boot and reloaded whenever the config file
//! changes, so saving the file in any editor is enough to pick up a new server
//! - no restart, no trip to Settings.
//!
//! The shape follows `crate::indexer::watcher`: a `notify` watcher records
//! events into a small gate, and a polling thread fires one reload after the
//! file has been quiet for a while. Editors emit a burst of events per save
//! (truncate, write, rename, attributes), and reloading per event would kill
//! and respawn every server several times per save.

use crate::mcp::McpManager;
use anyhow::{anyhow, Result};
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use parking_lot::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager};

/// Quiet period after the last `mcp.json` event before reloading.
pub const DEBOUNCE_MS: u64 = 750;

/// How often the loop checks whether the quiet period elapsed.
const POLL_INTERVAL_MS: u64 = 50;

/// Event emitted after every reload (boot included) so the UI can refresh.
/// Payload: `{ trigger, connected, errors, config_error }`.
pub const RELOADED_EVENT: &str = "mcp-reloaded";

/// File name watched inside the config directory.
const CONFIG_FILE_NAME: &str = "mcp.json";

/// Coalesces event bursts into a single reload.
///
/// Time is passed in as milliseconds from a process-local monotonic base so the
/// decision logic is testable without sleeping.
pub struct ChangeGate {
    quiet_ms: u64,
    last_event_ms: Mutex<Option<u64>>,
}

impl ChangeGate {
    pub fn new(quiet_ms: u64) -> Self {
        Self {
            quiet_ms,
            last_event_ms: Mutex::new(None),
        }
    }

    pub fn quiet_ms(&self) -> u64 {
        self.quiet_ms
    }

    /// Record an event at `now_ms`.
    pub fn note_at(&self, now_ms: u64) {
        *self.last_event_ms.lock() = Some(now_ms);
    }

    /// True when the file has been quiet for at least `quiet_ms`, or when no
    /// event was ever seen (nothing to reload).
    pub fn due_at(&self, now_ms: u64) -> bool {
        match *self.last_event_ms.lock() {
            None => false,
            Some(last) => now_ms.saturating_sub(last) >= self.quiet_ms,
        }
    }

    /// [`ChangeGate::due_at`] plus reset, so one quiet period fires once.
    pub fn take_due_at(&self, now_ms: u64) -> bool {
        let mut last = self.last_event_ms.lock();
        match *last {
            None => false,
            Some(previous) if now_ms.saturating_sub(previous) >= self.quiet_ms => {
                *last = None;
                true
            }
            Some(_) => false,
        }
    }
}

fn base() -> &'static Instant {
    static BASE: OnceLock<Instant> = OnceLock::new();
    BASE.get_or_init(Instant::now)
}

/// Milliseconds since the first call - monotonic, never goes backwards.
fn monotonic_ms() -> u64 {
    base().elapsed().as_millis() as u64
}

/// True when an event touches `mcp.json` in a way a config write produces.
pub fn is_config_event(event: &notify::Event) -> bool {
    if !matches!(
        event.kind,
        EventKind::Create(_) | EventKind::Modify(_) | EventKind::Remove(_)
    ) {
        return false;
    }
    event.paths.iter().any(|p| {
        p.file_name()
            .map(|name| name == CONFIG_FILE_NAME)
            .unwrap_or(false)
    })
}

/// Watcher for the MCP config file. Dropping it stops the reload thread.
pub struct McpConfigWatcher {
    /// `None` when the platform refused the watch - the reload thread still
    /// runs so boot-time servers start, it simply never sees an event.
    _watcher: Option<RecommendedWatcher>,
    _thread: Option<std::thread::JoinHandle<()>>,
    shutdown: Arc<AtomicBool>,
}

impl McpConfigWatcher {
    /// Start the watcher. Reloads happen on a background thread, so this never
    /// blocks on a slow MCP server.
    pub fn start(app_handle: AppHandle) -> Result<Self> {
        let config_dir = {
            let state = app_handle
                .try_state::<parking_lot::Mutex<McpManager>>()
                .ok_or_else(|| anyhow!("MCP manager is not managed by the app"))?;
            // Bind before the block ends: the guard must be released while
            // `state` is still alive.
            let dir = state.lock().config_dir()?;
            dir
        };

        let gate = Arc::new(ChangeGate::new(DEBOUNCE_MS));
        let gate_for_watcher = gate.clone();

        let mut watcher = match RecommendedWatcher::new(
            move |res: notify::Result<notify::Event>| match res {
                Ok(event) => {
                    if is_config_event(&event) {
                        gate_for_watcher.note_at(monotonic_ms());
                    }
                }
                Err(e) => tracing::warn!(error = %e, "MCP config watcher error"),
            },
            notify::Config::default(),
        ) {
            Ok(watcher) => Some(watcher),
            Err(e) => {
                tracing::warn!(error = %e, "MCP config watcher could not be created");
                None
            }
        };

        if let Some(w) = watcher.as_mut() {
            if let Err(e) = w.watch(&config_dir, RecursiveMode::NonRecursive) {
                tracing::warn!(
                    dir = %config_dir.display(),
                    error = %e,
                    "MCP config directory is not watchable - hot reload disabled"
                );
                watcher = None;
            }
        }

        let shutdown = Arc::new(AtomicBool::new(false));
        let gate_for_thread = gate.clone();
        let shutdown_for_thread = shutdown.clone();
        let handle = app_handle.clone();
        let watch_dir = config_dir.clone();

        let thread = std::thread::Builder::new()
            .name("haru-mcp-config-watch".to_string())
            .spawn(move || {
                // Boot: connect everything already in the config file. Done on
                // this thread so app startup never waits on a server spawn.
                reload_managed_servers(&handle, "startup");

                let poll = Duration::from_millis(POLL_INTERVAL_MS);
                while !shutdown_for_thread.load(Ordering::Relaxed) {
                    std::thread::sleep(poll);
                    if gate_for_thread.take_due_at(monotonic_ms()) {
                        reload_managed_servers(
                            &handle,
                            &format!("{} changed", watch_dir.join(CONFIG_FILE_NAME).display()),
                        );
                    }
                }
                tracing::debug!("MCP config watcher stopped");
            })?;

        tracing::info!(
            path = %config_dir.join(CONFIG_FILE_NAME).display(),
            debounce_ms = DEBOUNCE_MS,
            "MCP hot reload watching"
        );

        Ok(Self {
            _watcher: watcher,
            _thread: Some(thread),
            shutdown,
        })
    }
}

impl Drop for McpConfigWatcher {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::SeqCst);
    }
}

/// The watcher lives for the whole app lifetime.
static WATCHER: OnceLock<Mutex<Option<McpConfigWatcher>>> = OnceLock::new();

/// Boot hook: start the configured MCP servers and watch `mcp.json`.
///
/// Idempotent - the second call is ignored, so `setup` can call it
/// unconditionally.
pub fn start(app_handle: AppHandle) {
    let slot = WATCHER.get_or_init(|| Mutex::new(None));
    let mut guard = slot.lock();
    if guard.is_some() {
        tracing::debug!("MCP hot reload already started");
        return;
    }
    match McpConfigWatcher::start(app_handle) {
        Ok(watcher) => *guard = Some(watcher),
        Err(e) => tracing::warn!(error = %e, "MCP servers will not start automatically"),
    }
}

/// Reload every server and publish the result to the frontend.
fn reload_managed_servers(app_handle: &AppHandle, trigger: &str) {
    let Some(state) = app_handle.try_state::<parking_lot::Mutex<McpManager>>() else {
        tracing::warn!("MCP manager unavailable - skipping reload");
        return;
    };

    let (result, connected, errors) = {
        let mgr = state.lock();
        let result = mgr.reload_all();
        let connected = mgr.clients.lock().values().filter(|c| c.is_alive()).count();
        let errors = mgr.last_errors();
        (result, connected, errors)
    };

    let config_error = result.as_ref().err().map(|e| e.to_string());
    match &result {
        Ok(()) => tracing::info!(trigger, connected, "MCP servers reloaded"),
        Err(e) => tracing::warn!(trigger, error = %e, "MCP reload skipped"),
    }

    // The tool set just changed, so the router's registry is stale — a server
    // that came up exposes new `mcp__*` tools, and one that died must stop
    // being offered. Rebuild before telling the UI, so anything the UI does
    // next sees a registry that matches the servers actually running.
    let router_tools = crate::router::bridge::rebuild_router(app_handle);
    tracing::info!(
        tools = crate::router::bridge::router_tool_count(),
        "tool router rebuilt after MCP reload"
    );
    drop(router_tools);

    let _ = app_handle.emit(
        RELOADED_EVENT,
        serde_json::json!({
            "trigger": trigger,
            "connected": connected,
            "errors": errors,
            "config_error": config_error,
        }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn config_event(name: &str) -> notify::Event {
        let mut event = notify::Event::new(EventKind::Modify(notify::event::ModifyKind::Any));
        event.paths = vec![PathBuf::from("/home/u/.haru").join(name)];
        event
    }

    #[test]
    fn gate_is_silent_until_an_event_is_seen() {
        let gate = ChangeGate::new(100);
        assert!(!gate.due_at(0));
        assert!(!gate.take_due_at(0));
    }

    #[test]
    fn gate_waits_for_the_quiet_period() {
        let gate = ChangeGate::new(100);
        gate.note_at(1_000);
        assert!(!gate.due_at(1_050));
        assert!(!gate.due_at(1_099));
        assert!(gate.due_at(1_100));
        assert!(gate.due_at(9_999));
    }

    #[test]
    fn gate_coalesces_a_burst_into_one_reload() {
        let gate = ChangeGate::new(100);
        // An editor emitting five events over 40ms must not reload five times.
        for offset in [0, 5, 10, 20, 40] {
            gate.note_at(1_000 + offset);
            assert!(!gate.take_due_at(1_000 + offset));
        }
        assert!(!gate.take_due_at(1_139));
        assert!(gate.take_due_at(1_140));
        // Consumed: no second reload without a new event.
        assert!(!gate.take_due_at(5_000));
    }

    #[test]
    fn gate_take_resets_the_deadline() {
        let gate = ChangeGate::new(100);
        gate.note_at(10);
        assert!(gate.take_due_at(500));
        assert!(!gate.take_due_at(500));
        gate.note_at(500);
        assert!(!gate.due_at(560));
        assert!(gate.due_at(600));
    }

    #[test]
    fn gate_reports_its_quiet_period() {
        assert_eq!(ChangeGate::new(DEBOUNCE_MS).quiet_ms(), 750);
    }

    #[test]
    #[allow(clippy::assertions_on_constants)]
    fn debounce_is_long_enough_to_cover_a_save_burst() {
        // The gate polls every 50ms; a period below that would never be seen.
        assert!(DEBOUNCE_MS >= POLL_INTERVAL_MS * 4);
    }

    #[test]
    fn config_events_are_recognised_by_file_name() {
        assert!(is_config_event(&config_event("mcp.json")));
        assert!(!is_config_event(&config_event("mcp.json.bak")));
        assert!(!is_config_event(&config_event("settings.json")));
    }

    #[test]
    fn access_and_other_events_are_ignored() {
        let mut event = config_event("mcp.json");
        event.kind = EventKind::Access(notify::event::AccessKind::Read);
        assert!(!is_config_event(&event));

        let mut event = config_event("mcp.json");
        event.kind = EventKind::Other;
        assert!(!is_config_event(&event));
    }

    #[test]
    fn config_events_without_a_file_name_are_ignored() {
        let mut event = notify::Event::new(EventKind::Create(notify::event::CreateKind::File));
        event.paths = vec![PathBuf::from("/")];
        assert!(!is_config_event(&event));
    }

    #[test]
    fn monotonic_clock_never_goes_backwards() {
        let first = monotonic_ms();
        let second = monotonic_ms();
        assert!(second >= first);
    }
}
