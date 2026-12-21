//! Desktop wake gates for scheduled tasks.
//!
//! A scheduled task can carry a gate: a server-checked value (a branch head,
//! a file hash, a PR's checks) that must *change* before the model is woken.
//! This module is the pure state machine; the probes and the scheduler live in
//! `scheduled_tasks`. The decision itself is shared with the headless server
//! through [`haru_runtime::wake_gate`].

use haru_runtime::wake_gate::{decide_gate, utc_day_key, GateDecision};

/// The persisted part of a gate (mirrors the `watch_*` columns).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GateState {
    /// `branch-head` | `file-hash` | `pr-checks`.
    pub kind: String,
    /// Branch, dir-relative file or PR selector.
    pub target: String,
    /// Last successfully observed value.
    pub last_value: Option<String>,
    /// UTC day the wake counter belongs to.
    pub wake_day: Option<String>,
    pub wakes_today: u32,
    pub budget_per_day: u32,
}

/// The result of one gate evaluation: what to persist and whether to wake.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GateOutcome {
    pub decision: GateDecision,
    pub last_value: Option<String>,
    pub wake_day: Option<String>,
    pub wakes_today: u32,
    /// Probe failure, kept for the task's error surface.
    pub error: Option<String>,
}

/// Whether `kind` is a gate this build can probe.
pub fn is_supported_kind(kind: &str) -> bool {
    matches!(kind.trim(), "branch-head" | "file-hash" | "pr-checks")
}

/// Evaluate a gate. `probe` is the fresh observation (`Err` = probe failed).
///
/// A budget-exhausted change keeps the old `last_value`, so the first check
/// after the day resets still reports it instead of losing it.
pub fn evaluate(state: &GateState, probe: Result<String, String>, now_ms: i64) -> GateOutcome {
    let day = utc_day_key(now_ms);
    let wakes_today = if state.wake_day.as_deref() == Some(day.as_str()) {
        state.wakes_today
    } else {
        0
    };
    let (current, error) = match probe {
        Ok(value) => (Some(value), None),
        Err(error) => (None, Some(error)),
    };
    let decision = decide_gate(
        state.last_value.as_deref(),
        current.as_deref(),
        wakes_today,
        state.budget_per_day.max(1),
    );
    let last_value = match decision {
        GateDecision::Baseline | GateDecision::Changed => current,
        _ => state.last_value.clone(),
    };
    GateOutcome {
        decision,
        last_value,
        wake_day: Some(day),
        wakes_today: if decision == GateDecision::Changed {
            wakes_today.saturating_add(1)
        } else {
            wakes_today
        },
        error,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(last: Option<&str>) -> GateState {
        GateState {
            kind: "file-hash".to_string(),
            target: "a.txt".to_string(),
            last_value: last.map(str::to_string),
            wake_day: None,
            wakes_today: 0,
            budget_per_day: 2,
        }
    }

    #[test]
    fn first_probe_is_a_baseline_that_stores_the_value() {
        let outcome = evaluate(&state(None), Ok("v1".to_string()), 0);
        assert_eq!(outcome.decision, GateDecision::Baseline);
        assert_eq!(outcome.last_value.as_deref(), Some("v1"));
        assert_eq!(outcome.wakes_today, 0);
    }

    #[test]
    fn an_unchanged_probe_does_not_wake() {
        let outcome = evaluate(&state(Some("v1")), Ok("v1".to_string()), 0);
        assert_eq!(outcome.decision, GateDecision::Unchanged);
        assert_eq!(outcome.last_value.as_deref(), Some("v1"));
        assert_eq!(outcome.wakes_today, 0);
    }

    #[test]
    fn a_change_wakes_and_counts() {
        let outcome = evaluate(&state(Some("v1")), Ok("v2".to_string()), 0);
        assert_eq!(outcome.decision, GateDecision::Changed);
        assert_eq!(outcome.last_value.as_deref(), Some("v2"));
        assert_eq!(outcome.wakes_today, 1);
    }

    #[test]
    fn the_budget_stops_wakes_but_keeps_the_pending_change() {
        let mut previous = state(Some("v1"));
        previous.wake_day = Some(utc_day_key(0));
        previous.wakes_today = 2;
        let outcome = evaluate(&previous, Ok("v2".to_string()), 1_000);
        assert_eq!(outcome.decision, GateDecision::BudgetExhausted);
        // Old value kept, so tomorrow's first tick sees v2 as a change.
        assert_eq!(outcome.last_value.as_deref(), Some("v1"));
        assert_eq!(outcome.wakes_today, 2);
    }

    #[test]
    fn a_new_day_resets_the_counter() {
        let mut previous = state(Some("v1"));
        previous.wake_day = Some("2000-01-01".to_string());
        previous.wakes_today = 99;
        let outcome = evaluate(&previous, Ok("v2".to_string()), 0);
        assert_eq!(outcome.decision, GateDecision::Changed);
        assert_eq!(outcome.wakes_today, 1);
        assert_eq!(outcome.wake_day.as_deref(), Some("1970-01-01"));
    }

    #[test]
    fn a_failed_probe_never_wakes_and_keeps_the_value() {
        let outcome = evaluate(&state(Some("v1")), Err("boom".to_string()), 0);
        assert_eq!(outcome.decision, GateDecision::ProbeFailed);
        assert_eq!(outcome.last_value.as_deref(), Some("v1"));
        assert_eq!(outcome.error.as_deref(), Some("boom"));
    }

    #[test]
    fn only_known_kinds_are_supported() {
        assert!(is_supported_kind("branch-head"));
        assert!(is_supported_kind(" file-hash "));
        assert!(is_supported_kind("pr-checks"));
        assert!(!is_supported_kind("shell"));
    }
}
