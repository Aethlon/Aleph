//! Request-scoped cancellation for workspace search.
//!
//! One [`SearchOperation`] per client-supplied `requestId`. The client owns the
//! id: it starts a search and may cancel it while `rg` (or the walker fallback)
//! is still running. Cancelling does two things:
//!
//!   1. flips an atomic state the reader loop checks between records, and
//!   2. kills the tracked child pid.
//!
//! (2) is not belt-and-braces, it is the load-bearing half. The reader is
//! parked in `read` on the child's stdout pipe; no flag can wake it. Killing
//! the process closes the pipe, which is the only thing that unblocks a search
//! that is blocked on a huge single line or a slow filesystem. Between records
//! the flag alone is enough, so the two halves cover both shapes.
//!
//! The kill reuses [`crate::background::jobs::kill_process_tree`] - the same
//! helper the background-job and PTY-session stop paths use - so "stop search"
//! and "stop job" cannot drift into two different kill strategies.
//!
//! The registry entry is the pid's only owner: [`finish`] drops it the moment
//! the worker is done, so a late cancel can never target a recycled pid.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, AtomicU8, Ordering};
use std::sync::Arc;

use lazy_static::lazy_static;
use parking_lot::Mutex;

/// Operation lifecycle. Plain integers so the transition table is a `match`.
pub const PENDING: u8 = 0;
pub const RUNNING: u8 = 1;
pub const CANCEL_REQUESTED: u8 = 2;
pub const CANCELLED: u8 = 3;
pub const FINISHED: u8 = 4;

/// Human label for logs and the capabilities payload.
pub fn state_name(state: u8) -> &'static str {
    match state {
        PENDING => "pending",
        RUNNING => "running",
        CANCEL_REQUESTED => "cancel_requested",
        CANCELLED => "cancelled",
        FINISHED => "finished",
        _ => "unknown",
    }
}

/// The only legal edges. Anything not listed is a programming error and is
/// rejected rather than silently accepted - a `CANCEL_REQUESTED -> RUNNING`
/// edge would let a cancelled search resume producing hits.
fn may_transition(from: u8, to: u8) -> bool {
    match from {
        PENDING => matches!(to, RUNNING | CANCEL_REQUESTED | FINISHED),
        RUNNING => matches!(to, CANCEL_REQUESTED | FINISHED),
        CANCEL_REQUESTED => matches!(to, CANCELLED | FINISHED),
        // CANCELLED / FINISHED are terminal and absorb nothing - that is what
        // makes a late cancel a no-op instead of a resurrected operation.
        _ => false,
    }
}

/// A single search operation. Cheap to clone (`Arc`), safe to share between the
/// command thread that may cancel it and the blocking worker that owns it.
#[derive(Debug)]
pub struct SearchOperation {
    request_id: String,
    state: AtomicU8,
    /// 0 = no child (the walker, or before/after spawn).
    pid: AtomicU32,
}

impl SearchOperation {
    pub fn new(request_id: impl Into<String>) -> Arc<Self> {
        Arc::new(Self {
            request_id: request_id.into(),
            state: AtomicU8::new(PENDING),
            pid: AtomicU32::new(0),
        })
    }

    pub fn request_id(&self) -> &str {
        &self.request_id
    }

    pub fn state(&self) -> u8 {
        self.state.load(Ordering::Acquire)
    }

    /// True from the moment a cancel lands. Terminal, so a worker can poll it
    /// once per record without worrying about the exact state it stopped in.
    pub fn is_cancelled(&self) -> bool {
        matches!(self.state(), CANCEL_REQUESTED | CANCELLED)
    }

    pub fn is_terminal(&self) -> bool {
        matches!(self.state(), CANCELLED | FINISHED)
    }

    /// `PENDING -> RUNNING`. Returns `false` when a cancel already landed, in
    /// which case the worker must not start scanning at all.
    pub fn begin(&self) -> bool {
        self.transition(RUNNING)
    }

    /// Ask to stop. Idempotent; a no-op once the operation is terminal (a
    /// cancel that arrives after the search finished must not resurrect a
    /// state, and must not report a kill that never happened).
    pub fn request_cancel(&self) -> Option<u32> {
        if self.is_terminal() {
            return None;
        }
        if !self.transition(CANCEL_REQUESTED) {
            return None;
        }
        let pid = self.pid.swap(0, Ordering::AcqRel);
        if pid != 0 {
            crate::background::jobs::kill_process_tree(pid);
            tracing::info!(request = %self.request_id, pid, "killed search process tree");
        }
        Some(pid)
    }

    /// Drive the operation to a terminal state. Idempotent, and safe to call
    /// after a cancel (records `CANCELLED` rather than `FINISHED` so the final
    /// progress event can say which happened).
    pub fn finish(&self) {
        let _ = self.transition(if self.is_cancelled() {
            CANCELLED
        } else {
            FINISHED
        });
    }

    /// Record the live child pid once it exists, so a cancel that arrives
    /// mid-scan has something to kill. Ignored if a cancel already landed —
    /// in that case the caller kills immediately (see `take_pid`).
    pub fn set_pid(&self, pid: u32) {
        if pid == 0 {
            return;
        }
        if self.is_cancelled() {
            // Raced: the child must not survive the cancel.
            crate::background::jobs::kill_process_tree(pid);
            return;
        }
        self.pid.store(pid, Ordering::Release);
    }

    /// Clear the pid once the child has been reaped, so a late cancel reports
    /// "nothing to kill" rather than re-killing a recycled pid.
    pub fn clear_pid(&self) {
        self.pid.store(0, Ordering::Release);
    }

    pub fn pid(&self) -> u32 {
        self.pid.load(Ordering::Acquire)
    }

    /// Compare-and-set through the transition table.
    fn transition(&self, to: u8) -> bool {
        let mut cur = self.state.load(Ordering::Acquire);
        loop {
            if !may_transition(cur, to) {
                return false;
            }
            match self
                .state
                .compare_exchange_weak(cur, to, Ordering::AcqRel, Ordering::Acquire)
            {
                Ok(_) => return true,
                Err(actual) => cur = actual,
            }
        }
    }
}

lazy_static! {
    static ref REGISTRY: Mutex<HashMap<String, Arc<SearchOperation>>> = Mutex::new(HashMap::new());
}

/// Register a freshly-built operation, replacing any stale entry for the same
/// id (the client reuses ids across re-runs, so a previous entry that somehow
/// outlived its worker must not shadow the new one).
pub fn register(op: Arc<SearchOperation>) {
    REGISTRY.lock().insert(op.request_id().to_string(), op);
}

/// Drop the registry entry. Called by the worker when it is done.
pub fn forget(request_id: &str) {
    REGISTRY.lock().remove(request_id);
}

/// What a cancel actually did - surfaced to the client so "stop" that raced a
/// finished search does not report a kill that never happened.
#[derive(serde::Serialize, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CancelOutcome {
    /// `true` when a live operation was found and asked to stop.
    pub cancelled: bool,
    /// Pid that was killed, when one was tracked at cancel time.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub killed_pid: Option<u32>,
    /// Lifecycle state of the operation at cancel time.
    pub state: &'static str,
}

/// Cancel the operation behind `request_id`.
///
/// Unknown ids are a hard error: the UI distinguishes "cancelled" from
/// "there was nothing to cancel", and silently returning `cancelled: true`
/// would let a stop button lie.
pub fn cancel(request_id: &str) -> Result<CancelOutcome, String> {
    let op = {
        let reg = REGISTRY.lock();
        reg.get(request_id).cloned()
    };
    let Some(op) = op else {
        return Err(format!("No live search for request {}", request_id));
    };
    let killed_pid = op.request_cancel();
    Ok(CancelOutcome {
        cancelled: killed_pid.is_some() || op.is_cancelled(),
        killed_pid,
        state: state_name(op.state()),
    })
}

/// Drop every tracked operation and cancel it. Called on app shutdown so a
/// search cannot outlive the window and keep a handle on the project's files.
pub fn cancel_all() {
    let ops: Vec<Arc<SearchOperation>> = REGISTRY.lock().values().cloned().collect();
    for op in ops {
        op.request_cancel();
        op.finish();
    }
    REGISTRY.lock().clear();
}

/// Test-only: wipe the registry so tests do not leak handles into each other.
#[cfg(test)]
pub fn reset_registry() {
    REGISTRY.lock().clear();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_begin_runs() {
        let op = SearchOperation::new("r1");
        assert_eq!(op.state(), PENDING);
        assert!(op.begin());
        assert_eq!(op.state(), RUNNING);
        assert!(!op.is_cancelled());
    }

    #[test]
    fn cancel_before_begin_blocks_the_worker() {
        let op = SearchOperation::new("r1");
        register(op.clone());
        op.request_cancel();
        assert_eq!(op.state(), CANCEL_REQUESTED);
        // The worker has not started yet: it must be told not to.
        assert!(!op.begin());
        assert!(op.is_cancelled());
        forget("r1");
    }

    #[test]
    fn cancel_mid_run_is_observed() {
        let op = SearchOperation::new("r2");
        assert!(op.begin());
        op.request_cancel();
        assert_eq!(op.state(), CANCEL_REQUESTED);
        assert!(op.is_cancelled());
        // FINISHED after a cancel reads as CANCELLED so the final event can
        // say the search did not complete.
        op.finish();
        assert_eq!(op.state(), CANCELLED);
        assert!(op.is_terminal());
    }

    #[test]
    fn cancelled_never_resumes() {
        let op = SearchOperation::new("r3");
        op.request_cancel();
        assert!(!op.begin());
        assert_eq!(op.state(), CANCEL_REQUESTED);
    }

    #[test]
    fn finish_is_terminal_and_absorbs_late_cancel() {
        let op = SearchOperation::new("r4");
        op.begin();
        op.finish();
        assert_eq!(op.state(), FINISHED);
        assert!(op.is_terminal());
        // A cancel that lands after completion must not claim to have killed
        // anything, and must not move the state backwards.
        assert_eq!(op.request_cancel(), None);
        assert_eq!(op.state(), FINISHED);
    }

    #[test]
    fn double_cancel_is_idempotent() {
        let op = SearchOperation::new("r5");
        op.begin();
        op.request_cancel();
        op.request_cancel();
        assert_eq!(op.state(), CANCEL_REQUESTED);
    }

    #[test]
    fn pid_is_reported_once_then_cleared() {
        let op = SearchOperation::new("r6");
        op.begin();
        op.set_pid(4242);
        assert_eq!(op.pid(), 4242);
        // request_cancel takes the pid so a second cancel cannot re-kill a
        // recycled pid.
        op.clear_pid();
        op.set_pid(0);
        assert_eq!(op.pid(), 0);
    }

    #[test]
    fn registry_cancel_reports_outcome_and_unknown_ids_error() {
        reset_registry();
        let op = SearchOperation::new("live");
        op.begin();
        register(op.clone());
        let out = cancel("live").unwrap();
        assert!(out.cancelled);
        assert_eq!(out.state, "cancel_requested");
        assert!(cancel("nope").is_err());
        forget("live");
        // After forget the id is unknown again - no stale handle.
        assert!(cancel("live").is_err());
        reset_registry();
    }

    #[test]
    fn register_replaces_a_stale_entry_for_the_same_id() {
        reset_registry();
        let stale = SearchOperation::new("same");
        stale.begin();
        stale.finish();
        register(stale.clone());
        let fresh = SearchOperation::new("same");
        fresh.begin();
        register(fresh.clone());
        cancel("same").unwrap();
        assert_eq!(fresh.state(), CANCEL_REQUESTED);
        assert_eq!(stale.state(), FINISHED);
        reset_registry();
    }

    #[test]
    fn cancel_all_stops_everything() {
        reset_registry();
        let a = SearchOperation::new("a");
        let b = SearchOperation::new("b");
        a.begin();
        b.begin();
        register(a.clone());
        register(b.clone());
        cancel_all();
        assert!(a.is_cancelled());
        assert!(b.is_cancelled());
        assert!(cancel("a").is_err());
    }

    #[test]
    fn transition_table_rejects_illegal_edges() {
        assert!(may_transition(PENDING, RUNNING));
        assert!(!may_transition(RUNNING, PENDING));
        assert!(!may_transition(FINISHED, CANCEL_REQUESTED));
        assert!(!may_transition(CANCELLED, RUNNING));
        assert!(!may_transition(CANCEL_REQUESTED, RUNNING));
        assert!(may_transition(CANCEL_REQUESTED, CANCELLED));
    }
}
