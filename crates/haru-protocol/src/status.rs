//! Run lifecycle.
//!
//! [`RunStatus`] is the single vocabulary for a run's execution state. The
//! helpers make the terminal/live distinction explicit so callers never have to
//! guess from a string, and [`RunStatus::vanta_outcome`] maps the settled states
//! to the outcome Vanta records.

use serde::{Deserialize, Serialize};

/// Execution state of one ARK run instance.
///
/// `Suspended` and `Cancelling` are non-terminal: a suspended run keeps logical
/// ownership of its thread and can resume; a cancelling run can still settle as
/// completed, aborted or failed. Hibernation is a resource condition, not a
/// status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    Queued,
    Running,
    Suspended,
    Recovering,
    Verifying,
    Completed,
    Cancelling,
    Aborted,
    Failed,
    Exhausted,
}

impl RunStatus {
    pub const ALL: &'static [RunStatus] = &[
        RunStatus::Queued,
        RunStatus::Running,
        RunStatus::Suspended,
        RunStatus::Recovering,
        RunStatus::Verifying,
        RunStatus::Completed,
        RunStatus::Cancelling,
        RunStatus::Aborted,
        RunStatus::Failed,
        RunStatus::Exhausted,
    ];

    /// A settled state: the run will not transition again without a new run.
    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            RunStatus::Completed | RunStatus::Aborted | RunStatus::Failed | RunStatus::Exhausted
        )
    }

    /// Actively executing, including suspended (owns the thread, no worker) and
    /// cancelling (stop requested, not settled). `Queued` is pending, not live.
    pub fn is_live(self) -> bool {
        matches!(
            self,
            RunStatus::Running
                | RunStatus::Suspended
                | RunStatus::Recovering
                | RunStatus::Verifying
                | RunStatus::Cancelling
        )
    }

    /// Vanta's outcome, or `None` while the run is still in flight.
    ///
    /// A user abort is a cancellation, not a failure; running out of budget is a
    /// failure. `Cancelling` reports the requested cancellation until the run
    /// settles (it may still settle as completed, aborted or failed).
    pub fn vanta_outcome(self) -> Option<VantaOutcome> {
        match self {
            RunStatus::Aborted | RunStatus::Cancelling => Some(VantaOutcome::Cancelled),
            RunStatus::Completed => Some(VantaOutcome::Done),
            RunStatus::Failed | RunStatus::Exhausted => Some(VantaOutcome::Failed),
            _ => None,
        }
    }
}

/// Settled outcome recorded for a run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VantaOutcome {
    Done,
    Cancelled,
    Failed,
}

impl VantaOutcome {
    pub const ALL: &'static [VantaOutcome] = &[
        VantaOutcome::Done,
        VantaOutcome::Cancelled,
        VantaOutcome::Failed,
    ];
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_and_live_are_disjoint_and_cover_the_settled_states() {
        for status in RunStatus::ALL {
            assert!(
                !(status.is_terminal() && status.is_live()),
                "{status:?} cannot be both terminal and live"
            );
        }
        assert!(RunStatus::Completed.is_terminal());
        assert!(RunStatus::Aborted.is_terminal());
        assert!(RunStatus::Failed.is_terminal());
        assert!(RunStatus::Exhausted.is_terminal());
        assert!(!RunStatus::Cancelling.is_terminal());
        assert!(!RunStatus::Suspended.is_terminal());
        assert!(!RunStatus::Queued.is_live());
        assert!(RunStatus::Suspended.is_live());
    }

    #[test]
    fn vanta_outcome_maps_cancellation_separately_from_failure() {
        assert_eq!(
            RunStatus::Aborted.vanta_outcome(),
            Some(VantaOutcome::Cancelled)
        );
        assert_eq!(
            RunStatus::Completed.vanta_outcome(),
            Some(VantaOutcome::Done)
        );
        assert_eq!(
            RunStatus::Failed.vanta_outcome(),
            Some(VantaOutcome::Failed)
        );
        assert_eq!(
            RunStatus::Exhausted.vanta_outcome(),
            Some(VantaOutcome::Failed)
        );
        assert_eq!(
            RunStatus::Cancelling.vanta_outcome(),
            Some(VantaOutcome::Cancelled)
        );
        assert_eq!(RunStatus::Running.vanta_outcome(), None);
    }

    #[test]
    fn status_wire_names_are_snake_case() {
        assert_eq!(
            serde_json::to_string(&RunStatus::Cancelling).unwrap(),
            "\"cancelling\""
        );
        assert_eq!(
            serde_json::from_str::<RunStatus>("\"exhausted\"").unwrap(),
            RunStatus::Exhausted
        );
    }

    #[test]
    fn all_lists_every_variant() {
        assert_eq!(RunStatus::ALL.len(), 10);
        assert_eq!(VantaOutcome::ALL.len(), 3);
    }
}
