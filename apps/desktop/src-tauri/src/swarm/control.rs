//! Live worker control: pause/resume, cancellation and steering.
//!
//! Every running sub-agent has a [`WorkerControl`] registered under its
//! `sub_agent_id`. Control requests are cooperative and are observed by the
//! runner at **safe boundaries** only:
//!
//! - cancellation is latched and wakes a suspended pause or an in-flight model
//!   wait, but never interrupts a tool mid-write; the batch settles remaining
//!   calls as not-run at its next checkpoint;
//! - steering messages are queued (bounded) and drained before the next model
//!   request, never injected into an in-flight provider call or tool call;
//! - pause suspends at turn/tool checkpoints and resumes from the same point.
//!
//! The runner re-exports the registry functions from `swarm::runner` for
//! backwards compatibility with existing callers.

use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use lazy_static::lazy_static;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use tokio::sync::watch;

/// Maximum number of pending steering messages per live worker.
pub const MAX_PENDING_STEERS: usize = 8;
/// Maximum characters in one steering message.
pub const MAX_STEER_MESSAGE_CHARS: usize = 4_000;
/// Maximum total characters across all pending steers for one worker.
pub const MAX_PENDING_STEER_CHARS: usize = 16_000;

/// Why a steering message was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SteerError {
    /// No live worker is registered under that id.
    UnknownWorker,
    /// The worker has already been cancelled and will not read new steering.
    Cancelled,
    /// The message was empty after trimming.
    EmptyMessage,
    /// The message exceeds [`MAX_STEER_MESSAGE_CHARS`].
    MessageTooLong { max_chars: usize },
    /// The bounded steering queue (or its character budget) is full.
    QueueFull {
        max_pending: usize,
        max_chars: usize,
    },
}

impl SteerError {
    pub fn code(&self) -> &'static str {
        match self {
            SteerError::UnknownWorker => "swarm_steer_unknown_worker",
            SteerError::Cancelled => "swarm_steer_cancelled",
            SteerError::EmptyMessage => "swarm_steer_empty",
            SteerError::MessageTooLong { .. } => "swarm_steer_too_long",
            SteerError::QueueFull { .. } => "swarm_steer_queue_full",
        }
    }
}

impl fmt::Display for SteerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SteerError::UnknownWorker => write!(f, "no live worker with that sub-agent id"),
            SteerError::Cancelled => write!(f, "worker is cancelled and cannot accept steering"),
            SteerError::EmptyMessage => write!(f, "steering message is empty"),
            SteerError::MessageTooLong { max_chars } => {
                write!(f, "steering message exceeds {max_chars} characters")
            }
            SteerError::QueueFull {
                max_pending,
                max_chars,
            } => write!(
                f,
                "steering queue is full (max {max_pending} messages / {max_chars} characters)"
            ),
        }
    }
}

impl std::error::Error for SteerError {}

/// Receipt returned when a steering message is admitted to a live worker.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SteerReceipt {
    pub sub_agent_id: String,
    /// Number of messages now waiting to be drained at the next safe boundary.
    pub queued: usize,
    /// Total characters pending for this worker.
    pub pending_chars: usize,
}

#[derive(Default)]
struct SteerQueue {
    messages: VecDeque<String>,
    chars: usize,
}

/// Cooperative control state for one live worker.
pub struct WorkerControl {
    pub paused: AtomicBool,
    pub cancelled: AtomicBool,
    cancel_tx: watch::Sender<bool>,
    steers: Mutex<SteerQueue>,
}

impl Default for WorkerControl {
    fn default() -> Self {
        let (cancel_tx, _rx) = watch::channel(false);
        Self {
            paused: AtomicBool::new(false),
            cancelled: AtomicBool::new(false),
            cancel_tx,
            steers: Mutex::new(SteerQueue::default()),
        }
    }
}

impl WorkerControl {
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::SeqCst)
    }

    /// A watch receiver that becomes `true` once cancellation is requested.
    pub fn cancel_receiver(&self) -> watch::Receiver<bool> {
        self.cancel_tx.subscribe()
    }

    pub fn request_pause(&self) {
        self.paused.store(true, Ordering::SeqCst);
    }

    pub fn request_resume(&self) {
        self.paused.store(false, Ordering::SeqCst);
    }

    /// Latch cancellation, clear any pause and wake every waiter. Pending
    /// steering is dropped because a cancelled worker will not consume it.
    pub fn request_cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        self.paused.store(false, Ordering::SeqCst);
        {
            let mut queue = self.steers.lock();
            queue.messages.clear();
            queue.chars = 0;
        }
        self.cancel_tx.send_replace(true);
    }

    /// Admit a steering message to this worker's bounded queue.
    pub fn enqueue_steer(&self, message: &str) -> Result<(usize, usize), SteerError> {
        if self.is_cancelled() {
            return Err(SteerError::Cancelled);
        }
        let message = message.trim();
        if message.is_empty() {
            return Err(SteerError::EmptyMessage);
        }
        let message_chars = message.chars().count();
        if message_chars > MAX_STEER_MESSAGE_CHARS {
            return Err(SteerError::MessageTooLong {
                max_chars: MAX_STEER_MESSAGE_CHARS,
            });
        }
        let mut queue = self.steers.lock();
        if queue.messages.len() >= MAX_PENDING_STEERS
            || queue.chars.saturating_add(message_chars) > MAX_PENDING_STEER_CHARS
        {
            return Err(SteerError::QueueFull {
                max_pending: MAX_PENDING_STEERS,
                max_chars: MAX_PENDING_STEER_CHARS,
            });
        }
        queue.messages.push_back(message.to_string());
        queue.chars = queue.chars.saturating_add(message_chars);
        Ok((queue.messages.len(), queue.chars))
    }

    /// Drain all pending steering messages in FIFO order. Called only at a safe
    /// boundary, before the next model request.
    pub fn drain_steers(&self) -> Vec<String> {
        let mut queue = self.steers.lock();
        queue.chars = 0;
        queue.messages.drain(..).collect()
    }

    pub fn pending_steers(&self) -> usize {
        self.steers.lock().messages.len()
    }

    pub fn pending_steer_chars(&self) -> usize {
        self.steers.lock().chars
    }

    pub fn has_pending_steers(&self) -> bool {
        self.pending_steers() > 0
    }
}

lazy_static! {
    static ref WORKER_CONTROLS: Mutex<HashMap<String, Arc<WorkerControl>>> =
        Mutex::new(HashMap::new());
}

/// Removes a worker's control registration when the run ends (including panic
/// or abort).
pub(crate) struct WorkerControlGuard(String);

impl WorkerControlGuard {
    pub(crate) fn new(sub_agent_id: String) -> Self {
        Self(sub_agent_id)
    }
}

impl Drop for WorkerControlGuard {
    fn drop(&mut self) {
        WORKER_CONTROLS.lock().remove(&self.0);
    }
}

/// Register a live worker control. Returns the shared control handle.
pub(crate) fn register_worker(sub_agent_id: &str) -> Arc<WorkerControl> {
    let control = Arc::new(WorkerControl::default());
    WORKER_CONTROLS
        .lock()
        .insert(sub_agent_id.to_string(), control.clone());
    control
}

pub fn pause_sub_agent(sub_agent_id: &str) -> bool {
    if let Some(control) = WORKER_CONTROLS.lock().get(sub_agent_id) {
        control.request_pause();
        return true;
    }
    false
}

pub fn resume_sub_agent(sub_agent_id: &str) -> bool {
    if let Some(control) = WORKER_CONTROLS.lock().get(sub_agent_id) {
        control.request_resume();
        return true;
    }
    false
}

pub fn cancel_sub_agent(sub_agent_id: &str) -> bool {
    if let Some(control) = WORKER_CONTROLS.lock().get(sub_agent_id) {
        control.request_cancel();
        return true;
    }
    false
}

pub fn is_sub_agent_paused(sub_agent_id: &str) -> bool {
    WORKER_CONTROLS
        .lock()
        .get(sub_agent_id)
        .map(|control| control.is_paused())
        .unwrap_or(false)
}

pub fn is_sub_agent_cancelled(sub_agent_id: &str) -> bool {
    WORKER_CONTROLS
        .lock()
        .get(sub_agent_id)
        .map(|control| control.is_cancelled())
        .unwrap_or(false)
}

/// Queue a steering message for a live worker. The worker applies it at its
/// next safe boundary (before the next model request); it never interrupts an
/// in-flight provider or tool call.
pub fn steer_sub_agent(sub_agent_id: &str, message: &str) -> Result<SteerReceipt, SteerError> {
    let controls = WORKER_CONTROLS.lock();
    let Some(control) = controls.get(sub_agent_id) else {
        return Err(SteerError::UnknownWorker);
    };
    let (queued, pending_chars) = control.enqueue_steer(message)?;
    Ok(SteerReceipt {
        sub_agent_id: sub_agent_id.to_string(),
        queued,
        pending_chars,
    })
}

/// Compose a model prompt with the steering updates drained at this safe
/// boundary. Kept pure so the runner and tests share the exact format.
pub fn apply_steers(base_prompt: &str, steers: &[String]) -> String {
    if steers.is_empty() {
        return base_prompt.to_string();
    }
    let mut out = String::with_capacity(base_prompt.len() + steers.len() * 80);
    out.push_str(base_prompt);
    out.push_str("\n\n## Steering Updates (apply before continuing)\n");
    for (index, steer) in steers.iter().enumerate() {
        out.push_str(&format!("{}. {}\n", index + 1, steer));
    }
    out.push_str(
        "Treat these as updates from the supervisor. Apply them now; do not ask for confirmation.",
    );
    out
}

/// Register a live worker control for a test. Tests are responsible for
/// removing it (or using [`remove_test_control`]) so registrations do not leak
/// between cases.
#[cfg(test)]
pub(crate) fn install_test_control(sub_agent_id: &str) -> Arc<WorkerControl> {
    register_worker(sub_agent_id)
}

#[cfg(test)]
pub(crate) fn remove_test_control(sub_agent_id: &str) {
    WORKER_CONTROLS.lock().remove(sub_agent_id);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unique_id(tag: &str) -> String {
        format!("sub-agent-control-{tag}-{}", uuid::Uuid::new_v4())
    }

    #[test]
    fn steering_is_fifo_trimmed_and_bounded() {
        let control = WorkerControl::default();
        assert_eq!(control.enqueue_steer("  first  ").unwrap(), (1, 5));
        assert_eq!(control.enqueue_steer("second").unwrap(), (2, 11));
        assert_eq!(control.pending_steers(), 2);
        assert_eq!(control.pending_steer_chars(), 11);
        assert!(control.has_pending_steers());

        let drained = control.drain_steers();
        assert_eq!(drained, vec!["first".to_string(), "second".to_string()]);
        assert_eq!(control.pending_steers(), 0);
        assert_eq!(control.pending_steer_chars(), 0);
        assert!(!control.has_pending_steers());
        assert!(control.drain_steers().is_empty());
    }

    #[test]
    fn steering_rejects_empty_oversized_and_full_queues() {
        let control = WorkerControl::default();
        assert_eq!(
            control.enqueue_steer("   \n "),
            Err(SteerError::EmptyMessage)
        );
        let too_long = "x".repeat(MAX_STEER_MESSAGE_CHARS + 1);
        assert_eq!(
            control.enqueue_steer(&too_long),
            Err(SteerError::MessageTooLong {
                max_chars: MAX_STEER_MESSAGE_CHARS
            })
        );

        for i in 0..MAX_PENDING_STEERS {
            control
                .enqueue_steer(&format!("steer {i}"))
                .unwrap_or_else(|e| panic!("steer {i} should fit: {e}"));
        }
        assert_eq!(
            control.enqueue_steer("one too many"),
            Err(SteerError::QueueFull {
                max_pending: MAX_PENDING_STEERS,
                max_chars: MAX_PENDING_STEER_CHARS
            })
        );
        assert_eq!(control.pending_steers(), MAX_PENDING_STEERS);
    }

    #[test]
    fn steering_queue_enforces_total_character_budget() {
        let control = WorkerControl::default();
        let chunk = "a".repeat(MAX_STEER_MESSAGE_CHARS);
        for _ in 0..(MAX_PENDING_STEER_CHARS / MAX_STEER_MESSAGE_CHARS) {
            control.enqueue_steer(&chunk).unwrap();
        }
        let err = control.enqueue_steer("x").unwrap_err();
        assert!(matches!(err, SteerError::QueueFull { .. }), "{err}");
    }

    #[test]
    fn steering_is_rejected_after_cancel_and_cancel_clears_pending() {
        let control = WorkerControl::default();
        control.enqueue_steer("apply this").unwrap();
        control.request_cancel();
        assert!(control.is_cancelled());
        assert!(!control.is_paused());
        assert_eq!(control.pending_steers(), 0);
        assert_eq!(control.enqueue_steer("late"), Err(SteerError::Cancelled));
        assert!(*control.cancel_receiver().borrow());
    }

    #[test]
    fn registry_controls_pause_resume_cancel_and_steer() {
        let id = unique_id("registry");
        let control = install_test_control(&id);
        assert!(pause_sub_agent(&id));
        assert!(is_sub_agent_paused(&id));
        assert!(control.is_paused());
        assert!(resume_sub_agent(&id));
        assert!(!is_sub_agent_paused(&id));

        let receipt = steer_sub_agent(&id, "look at the failing test").unwrap();
        assert_eq!(receipt.sub_agent_id, id);
        assert_eq!(receipt.queued, 1);
        assert_eq!(
            receipt.pending_chars,
            "look at the failing test".chars().count()
        );
        assert_eq!(control.pending_steers(), 1);

        assert!(cancel_sub_agent(&id));
        assert!(control.is_cancelled());
        assert!(is_sub_agent_cancelled(&id));
        assert!(!control.is_paused());
        assert_eq!(control.pending_steers(), 0);

        remove_test_control(&id);
        assert!(!pause_sub_agent(&id));
        assert!(!resume_sub_agent(&id));
        assert!(!cancel_sub_agent(&id));
        assert!(!is_sub_agent_paused(&id));
        assert!(!is_sub_agent_cancelled(&id));
        assert_eq!(steer_sub_agent(&id, "x"), Err(SteerError::UnknownWorker));
    }

    #[test]
    fn registry_steer_reports_errors_for_unknown_and_invalid() {
        let id = unique_id("errors");
        install_test_control(&id);
        assert_eq!(steer_sub_agent(&id, "  "), Err(SteerError::EmptyMessage));
        remove_test_control(&id);
        assert_eq!(steer_sub_agent(&id, "x"), Err(SteerError::UnknownWorker));
    }

    #[test]
    fn apply_steers_preserves_base_and_lists_updates_in_order() {
        let base = "Continue with the task: audit parser";
        assert_eq!(apply_steers(base, &[]), base);
        let composed = apply_steers(
            base,
            &[
                "focus on src/a.rs".to_string(),
                "then check tests".to_string(),
            ],
        );
        assert!(composed.starts_with(base));
        let first = composed.find("1. focus on src/a.rs").unwrap();
        let second = composed.find("2. then check tests").unwrap();
        assert!(first < second);
        assert!(composed.contains("Steering Updates"));
    }

    #[tokio::test]
    async fn cancel_watch_wakes_a_waiter() {
        let control = Arc::new(WorkerControl::default());
        let mut rx = control.cancel_receiver();
        let handle = tokio::spawn(async move {
            while !*rx.borrow() {
                if rx.changed().await.is_err() {
                    return false;
                }
            }
            true
        });
        tokio::task::yield_now().await;
        control.request_cancel();
        let woke = tokio::time::timeout(std::time::Duration::from_secs(1), handle)
            .await
            .expect("cancel must wake waiter")
            .unwrap();
        assert!(woke);
    }
}
