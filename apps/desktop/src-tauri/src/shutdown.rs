//! Global shutdown coordinator.
//!
//! v0.1.0 had two leaks on app close:
//!
//!  1. Per-session PTY reader threads kept spinning. They held the master PTY
//!     and the child process; on reload while a long command was running this
//!     left zombies and could OOM.
//!  2. The metrics thread (`std::thread::spawn` in `lib.rs::run`) was an
//!     infinite `loop { sleep(1s) }` with no cancellation, so on graceful exit
//!     it kept emitting until the runtime tore the world down underneath it.
//!
//! This module exposes a single AtomicBool long-running threads can poll.
//! `lib.rs` flips it from `RunEvent::Exit`; threads observe and break
//! their loops cleanly. Per-session PTY threads still also have their own
//! cancel tokens (used by `close_session`), so the two systems coexist:
//!
//!   * `is_shutting_down()` → app-wide signal
//!   * `CANCEL_TOKENS[session_id]` → per-session signal

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

#[derive(Default)]
struct ShutdownSignal(AtomicBool);

impl ShutdownSignal {
    fn raise(&self) -> bool {
        !self.0.swap(true, Ordering::AcqRel)
    }

    fn is_raised(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

static SHUTDOWN: ShutdownSignal = ShutdownSignal(AtomicBool::new(false));

/// Mark the app as shutting down. Idempotent.
pub fn signal_shutdown() {
    if SHUTDOWN.raise() {
        tracing::info!("shutdown signal raised");
    }
}

/// Polled by long-running threads.
pub fn is_shutting_down() -> bool {
    SHUTDOWN.is_raised()
}

/// Release desktop-owned processes before Tauri exits or relaunches.
pub fn teardown(app_handle: &tauri::AppHandle) {
    let started = Instant::now();
    signal_shutdown();

    let mcp_started = Instant::now();
    crate::mcp::stop_all(app_handle);
    let mcp_ms = elapsed_ms(mcp_started);

    let lsp_started = Instant::now();
    crate::lsp::shutdown_all();
    let lsp_ms = elapsed_ms(lsp_started);

    let sessions_started = Instant::now();
    drain_sessions(app_handle);
    let sessions_ms = elapsed_ms(sessions_started);

    let terminals_started = Instant::now();
    {
        use tauri::Manager;
        let manager = app_handle.state::<crate::zed_terminal::TerminalManager>();
        let drained = manager.drain_all();
        tracing::debug!(count = drained.len(), "zed_terminal drain complete");
    }
    let terminals_ms = elapsed_ms(terminals_started);

    tracing::info!(
        mcp_ms,
        lsp_ms,
        sessions_ms,
        terminals_ms,
        total_ms = elapsed_ms(started),
        "Tauri teardown complete"
    );
}

fn elapsed_ms(started: Instant) -> u64 {
    started.elapsed().as_millis() as u64
}

fn drain_sessions(app_handle: &tauri::AppHandle) {
    use tauri::Manager;
    let started = Instant::now();
    let state = app_handle.state::<crate::sessions::AppSessionState>();

    let sessions = std::mem::take(&mut *state.sessions.lock());
    let tokens = std::mem::take(&mut *state.cancel_tokens.lock());
    for token in tokens.values() {
        token.store(true, Ordering::Relaxed);
    }

    let warmed = state.warmed_session.lock().take();
    if let Some(warmed) = warmed {
        warmed.terminate();
    }

    // State locks are released above: take the sessions into a plain Vec and
    // kill their trees with one batch command, then release the PTYs. Nothing
    // is locked while `taskkill` runs.
    let mut sessions: Vec<crate::sessions::Session> = sessions.into_values().collect();
    let session_count = sessions.len();
    crate::sessions::kill_session_process_trees_batch(&sessions);
    for session in &mut sessions {
        let _ = session.process.kill();
        // Dropping the PTY unblocks the reader. It is already cancelled;
        // waiting on its I/O (or a last emit) can hang Tauri's event thread.
    }
    drop(sessions);
    tracing::info!(
        count = session_count,
        elapsed_ms = elapsed_ms(started),
        "session drain complete"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shutdown_signal_is_visible_and_idempotent() {
        let signal = ShutdownSignal::default();
        assert!(!signal.is_raised());
        assert!(signal.raise());
        std::thread::scope(|scope| {
            scope.spawn(|| {
                assert!(signal.is_raised());
                assert!(!signal.raise());
            });
        });
        assert!(signal.is_raised());
    }
}
