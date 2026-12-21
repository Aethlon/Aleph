//! Bounded startup/context resource admission for sub-agent workers.
//!
//! Spawning a worker and building its context bundle are the two local
//! resource-heavy phases of a delegated run: each may rebuild the repo
//! snapshot, query memory/index databases and read target files. A wide DAG or
//! a burst of supervised dispatches must not start all of that at once.
//!
//! This module provides two bounded lanes:
//! - **startup**: admitted before a task row is persisted / a worker starts;
//! - **context**: admitted around building a context bundle.
//!
//! Each lane has a bounded active count and a bounded queue. A caller that
//! cannot be admitted immediately waits up to the lane timeout, then fails with
//! a typed admission error instead of piling up unbounded work. Permits are
//! RAII: dropping one (including on cancellation or panic) releases the slot
//! and wakes the next waiter.

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use once_cell::sync::Lazy;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// Limits for one admission lane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LaneLimits {
    pub max_active: usize,
    pub max_queued: usize,
    pub wait_timeout: Duration,
}

impl LaneLimits {
    pub fn new(max_active: usize, max_queued: usize, wait_timeout: Duration) -> Self {
        Self {
            max_active: max_active.max(1),
            max_queued,
            wait_timeout,
        }
    }
}

/// Limits for both admission lanes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AdmissionLimits {
    pub startup: LaneLimits,
    pub context: LaneLimits,
}

impl Default for AdmissionLimits {
    fn default() -> Self {
        Self {
            startup: LaneLimits::new(4, 32, Duration::from_secs(30)),
            context: LaneLimits::new(2, 32, Duration::from_secs(30)),
        }
    }
}

/// Typed admission failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdmissionError {
    /// Active slots are full and the bounded wait queue is full too.
    Busy {
        lane: &'static str,
        active: usize,
        queued: usize,
        max_active: usize,
        max_queued: usize,
    },
    /// A queue slot was obtained but no permit arrived before the timeout.
    Timeout { lane: &'static str, waited_ms: u64 },
    /// The lane was closed (never happens in normal operation).
    Closed { lane: &'static str },
}

impl AdmissionError {
    /// Stable machine-readable prefix for callers/UI matching.
    pub fn code(&self) -> &'static str {
        match self {
            AdmissionError::Busy { .. } => "swarm_admission_busy",
            AdmissionError::Timeout { .. } => "swarm_admission_timeout",
            AdmissionError::Closed { .. } => "swarm_admission_closed",
        }
    }
}

impl fmt::Display for AdmissionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AdmissionError::Busy {
                lane,
                active,
                queued,
                max_active,
                max_queued,
            } => write!(
                f,
                "swarm admission lane `{lane}` is busy: {active}/{max_active} active, \
                 {queued}/{max_queued} queued"
            ),
            AdmissionError::Timeout { lane, waited_ms } => write!(
                f,
                "swarm admission lane `{lane}` timed out after {waited_ms}ms"
            ),
            AdmissionError::Closed { lane } => {
                write!(f, "swarm admission lane `{lane}` is closed")
            }
        }
    }
}

impl std::error::Error for AdmissionError {}

/// Snapshot of a lane, useful for diagnostics and tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LaneStatus {
    pub active: usize,
    pub queued: usize,
    pub max_active: usize,
    pub max_queued: usize,
}

#[derive(Default)]
struct LaneState {
    active: usize,
    queued: usize,
}

struct Lane {
    name: &'static str,
    limits: LaneLimits,
    semaphore: Arc<Semaphore>,
    state: Mutex<LaneState>,
}

struct QueuedGuard {
    lane: Arc<Lane>,
    armed: bool,
}

impl QueuedGuard {
    fn disarm(&mut self) {
        if self.armed {
            self.armed = false;
            let mut state = self.lane.state.lock();
            state.queued = state.queued.saturating_sub(1);
        }
    }
}

impl Drop for QueuedGuard {
    fn drop(&mut self) {
        self.disarm();
    }
}

/// An admitted resource slot. Dropping it releases the lane slot.
pub struct AdmissionPermit {
    lane: Arc<Lane>,
    _permit: OwnedSemaphorePermit,
}

impl AdmissionPermit {
    pub fn lane(&self) -> &'static str {
        self.lane.name
    }
}

impl Drop for AdmissionPermit {
    fn drop(&mut self) {
        let mut state = self.lane.state.lock();
        state.active = state.active.saturating_sub(1);
        // The semaphore permit field drops after this impl returns, waking the
        // next waiter once the active count is consistent.
    }
}

impl Lane {
    fn new(name: &'static str, limits: LaneLimits) -> Arc<Self> {
        Arc::new(Self {
            name,
            limits,
            semaphore: Arc::new(Semaphore::new(limits.max_active)),
            state: Mutex::new(LaneState::default()),
        })
    }

    fn status(&self) -> LaneStatus {
        let state = self.state.lock();
        LaneStatus {
            active: state.active,
            queued: state.queued,
            max_active: self.limits.max_active,
            max_queued: self.limits.max_queued,
        }
    }

    async fn acquire(self: &Arc<Self>) -> Result<AdmissionPermit, AdmissionError> {
        // Fast path: an active slot is free. Hold the state lock across the
        // non-blocking try_acquire so active never undercounts a handed-out
        // permit.
        let fast = {
            let mut state = self.state.lock();
            if state.active < self.limits.max_active {
                match self.semaphore.clone().try_acquire_owned() {
                    Ok(permit) => {
                        state.active += 1;
                        Some(permit)
                    }
                    Err(_) => None,
                }
            } else {
                None
            }
        };
        if let Some(permit) = fast {
            return Ok(AdmissionPermit {
                lane: self.clone(),
                _permit: permit,
            });
        }

        // Queue admission: bounded by count under the same lock.
        {
            let mut state = self.state.lock();
            if state.queued >= self.limits.max_queued {
                return Err(AdmissionError::Busy {
                    lane: self.name,
                    active: state.active,
                    queued: state.queued,
                    max_active: self.limits.max_active,
                    max_queued: self.limits.max_queued,
                });
            }
            state.queued += 1;
        }
        let mut queued = QueuedGuard {
            lane: self.clone(),
            armed: true,
        };

        let permit = match tokio::time::timeout(
            self.limits.wait_timeout,
            self.semaphore.clone().acquire_owned(),
        )
        .await
        {
            Ok(Ok(permit)) => permit,
            Ok(Err(_)) => {
                return Err(AdmissionError::Closed { lane: self.name });
            }
            Err(_) => {
                return Err(AdmissionError::Timeout {
                    lane: self.name,
                    waited_ms: self.limits.wait_timeout.as_millis() as u64,
                });
            }
        };

        // Transition the queue slot into an active slot. If the state lock were
        // somehow poisoned (parking_lot does not poison) the guard still drops.
        queued.disarm();
        {
            let mut state = self.state.lock();
            state.active += 1;
        }
        Ok(AdmissionPermit {
            lane: self.clone(),
            _permit: permit,
        })
    }
}

/// Two-lane resource admission controller.
pub struct AdmissionController {
    startup: Arc<Lane>,
    context: Arc<Lane>,
}

impl AdmissionController {
    pub fn new(limits: AdmissionLimits) -> Self {
        Self {
            startup: Lane::new("startup", limits.startup),
            context: Lane::new("context", limits.context),
        }
    }

    /// Admit one worker startup. Hold the returned permit until startup/context
    /// preparation finishes (or the worker is cancelled).
    pub async fn acquire_startup(&self) -> Result<AdmissionPermit, AdmissionError> {
        self.startup.acquire().await
    }

    /// Admit one context build.
    pub async fn acquire_context(&self) -> Result<AdmissionPermit, AdmissionError> {
        self.context.acquire().await
    }

    pub fn startup_status(&self) -> LaneStatus {
        self.startup.status()
    }

    pub fn context_status(&self) -> LaneStatus {
        self.context.status()
    }
}

impl Default for AdmissionController {
    fn default() -> Self {
        Self::new(AdmissionLimits::default())
    }
}

static GLOBAL_ADMISSION: Lazy<AdmissionController> = Lazy::new(AdmissionController::default);

/// Process-wide admission controller used by the runner and context builder.
pub fn global() -> &'static AdmissionController {
    &GLOBAL_ADMISSION
}

#[cfg(test)]
mod tests {
    use super::*;

    fn controller(
        startup_active: usize,
        startup_queue: usize,
        timeout_ms: u64,
    ) -> AdmissionController {
        AdmissionController::new(AdmissionLimits {
            startup: LaneLimits::new(
                startup_active,
                startup_queue,
                Duration::from_millis(timeout_ms),
            ),
            context: LaneLimits::new(
                startup_active,
                startup_queue,
                Duration::from_millis(timeout_ms),
            ),
        })
    }

    async fn wait_for_queued(controller: &AdmissionController, expected: usize) {
        for _ in 0..1_000 {
            if controller.startup_status().queued == expected {
                return;
            }
            tokio::task::yield_now().await;
        }
        panic!(
            "queued never reached {expected}; status={:?}",
            controller.startup_status()
        );
    }

    #[tokio::test]
    async fn fast_path_admits_and_drop_releases_the_slot() {
        let admission = controller(1, 1, 1_000);
        let permit = admission.acquire_startup().await.unwrap();
        assert_eq!(admission.startup_status().active, 1);
        assert_eq!(permit.lane(), "startup");
        drop(permit);
        assert_eq!(admission.startup_status().active, 0);
        let again = admission.acquire_startup().await.unwrap();
        assert_eq!(admission.startup_status().active, 1);
        drop(again);
    }

    #[tokio::test]
    async fn busy_when_active_and_bounded_queue_are_full() {
        let admission = Arc::new(controller(1, 1, 1_000));
        let held = admission.acquire_startup().await.unwrap();
        let handle = tokio::spawn({
            let admission = admission.clone();
            async move { admission.acquire_startup().await.map(|_| ()) }
        });
        wait_for_queued(&admission, 1).await;
        let err = admission.acquire_startup().await.err().unwrap();
        assert!(matches!(
            err,
            AdmissionError::Busy {
                lane: "startup",
                active: 1,
                queued: 1,
                ..
            }
        ));
        assert_eq!(err.code(), "swarm_admission_busy");
        drop(held);
        let result = tokio::time::timeout(Duration::from_secs(1), handle)
            .await
            .expect("waiter must wake after release")
            .unwrap();
        assert!(result.is_ok());
        assert_eq!(admission.startup_status().active, 0);
        assert_eq!(admission.startup_status().queued, 0);
    }

    #[tokio::test]
    async fn queued_waiter_times_out_and_releases_its_queue_slot() {
        let admission = controller(1, 1, 25);
        let _held = admission.acquire_startup().await.unwrap();
        let started = std::time::Instant::now();
        let err = admission.acquire_startup().await.err().unwrap();
        assert!(matches!(
            err,
            AdmissionError::Timeout {
                lane: "startup",
                waited_ms: 25
            }
        ));
        assert_eq!(err.code(), "swarm_admission_timeout");
        assert!(started.elapsed() >= Duration::from_millis(15));
        let status = admission.startup_status();
        assert_eq!(status.queued, 0);
        assert_eq!(status.active, 1);
    }

    #[tokio::test]
    async fn aborting_a_waiter_returns_its_queue_slot() {
        let admission = Arc::new(controller(1, 1, 5_000));
        let _held = admission.acquire_startup().await.unwrap();
        let handle = tokio::spawn({
            let admission = admission.clone();
            async move { admission.acquire_startup().await.map(|_| ()) }
        });
        wait_for_queued(&admission, 1).await;
        handle.abort();
        let _ = handle.await;
        wait_for_queued(&admission, 0).await;
        assert_eq!(admission.startup_status().active, 1);
    }

    #[tokio::test]
    async fn startup_and_context_lanes_are_independent() {
        let admission = controller(1, 0, 1_000);
        let _startup = admission.acquire_startup().await.unwrap();
        assert!(admission.acquire_startup().await.is_err());
        // Context has its own lane and is still available.
        let context = admission.acquire_context().await.unwrap();
        assert_eq!(admission.context_status().active, 1);
        assert_eq!(context.lane(), "context");
        drop(context);
        assert_eq!(admission.context_status().active, 0);
    }

    #[test]
    fn limits_never_allow_zero_active_slots() {
        let limits = LaneLimits::new(0, 0, Duration::from_millis(1));
        assert_eq!(limits.max_active, 1);
        assert_eq!(limits.max_queued, 0);
    }
}
