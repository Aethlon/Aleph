//! Adaptive recovery policy for ARK, derived from EVO's ground-truth record.
//!
//! The kernel already detects stalled inference (stream idle timeout),
//! unproductive turns and truncated turns. What it cannot know is *which*
//! failure keeps recurring in this project. This module turns the verified
//! failure categories in one scope into a small, bounded plan:
//!
//! * extra continuation nudges, so truncated or blank turns get one more
//!   chance before the run settles incomplete;
//! * an explicit approach-change instruction when retrying the same approach
//!   is known to fail;
//! * verification checklist lines that target the observed defect class.
//!
//! The plan is advisory and bounded: at most [`MAX_NUDGE_BONUS`] extra nudges
//! and [`MAX_CHECKS`] checklist lines. Permissions, security and runtime
//! budgets are never changed here.

/// Categories that justify one more continuation attempt.
const RETRY_CATEGORIES: &[&str] = &[
    "premature_completion",
    "verification",
    "recovery",
    "efficiency",
    "tool_misuse",
    "context_loss",
];

/// Categories where repeating the same approach is known to fail.
const APPROACH_CHANGE_CATEGORIES: &[&str] = &[
    "boundary_condition",
    "concurrency",
    "state_management",
    "planning",
];

pub const MAX_NUDGE_BONUS: u32 = 2;
pub const MAX_CHECKS: usize = 3;
/// Hard ceiling for continuation nudges, including the genome's own value.
pub const MAX_NUDGES_TOTAL: u32 = 5;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RecoveryPlan {
    /// Extra continuation nudges beyond the strategy's own limit.
    pub nudge_bonus: u32,
    /// Force an approach change after the next unproductive escalation.
    pub approach_change: bool,
    /// Targeted verification lines, most relevant first.
    pub checks: Vec<String>,
}

impl RecoveryPlan {
    pub fn is_empty(&self) -> bool {
        self.nudge_bonus == 0 && !self.approach_change && self.checks.is_empty()
    }
}

fn check_for(category: &str) -> Option<&'static str> {
    Some(match category {
        "boundary_condition" => {
            "Boundary check: exercise inclusive and exclusive limits, empty input and off-by-one values in every changed function."
        }
        "requirement_omission" => {
            "Requirement check: enumerate every requested behavior, then confirm each one against the final diff."
        }
        "concurrency" => {
            "Concurrency check: run interleaved and cancelled paths more than once; confirm no shared state is read unlocked."
        }
        "state_management" => {
            "State check: confirm transaction atomicity, rollback on error, and persistence across a restart."
        }
        "verification" => {
            "Verification check: run the exact failing command yourself and quote its output before claiming success."
        }
        "premature_completion" => {
            "Completion check: do not finish until every independent check you can run has passed."
        }
        "tool_misuse" => {
            "Tool check: use the dedicated tool, verify exit status, and avoid repeating a command that already failed."
        }
        "efficiency" => {
            "Efficiency check: narrow the search before editing instead of re-reading the same broad range."
        }
        "recovery" => {
            "Recovery check: if a command hangs, stop it and request a narrower range or a smaller step."
        }
        "context_loss" => {
            "Context check: re-read every file you changed after compaction before editing again."
        }
        "planning" => {
            "Plan check: order the remaining work by dependency and verify each step before the next."
        }
        _ => return None,
    })
}

/// Build a bounded plan from `(category, verified failure count)` pairs.
/// `base_nudges` is the strategy's own continuation limit.
pub fn plan(failures: &[(String, u32)], base_nudges: u32) -> RecoveryPlan {
    let mut out = RecoveryPlan::default();
    for (category, count) in failures {
        if *count == 0 {
            continue;
        }
        if RETRY_CATEGORIES.contains(&category.as_str()) {
            out.nudge_bonus = out.nudge_bonus.max(1);
        }
        if *count >= 2 && RETRY_CATEGORIES.contains(&category.as_str()) {
            out.nudge_bonus = MAX_NUDGE_BONUS;
        }
        if APPROACH_CHANGE_CATEGORIES.contains(&category.as_str()) {
            out.approach_change = true;
        }
        if let Some(check) = check_for(category) {
            if !out.checks.iter().any(|existing| existing == check) {
                out.checks.push(check.to_string());
            }
        }
        if out.checks.len() >= MAX_CHECKS {
            break;
        }
    }
    out.nudge_bonus = out
        .nudge_bonus
        .min(MAX_NUDGE_BONUS)
        .min(MAX_NUDGES_TOTAL.saturating_sub(base_nudges));
    out
}

/// Effective continuation nudge limit for one run.
pub fn nudge_limit(base_nudges: u32, plan: &RecoveryPlan) -> u32 {
    base_nudges
        .saturating_add(plan.nudge_bonus)
        .clamp(1, MAX_NUDGES_TOTAL)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pairs(items: &[(&str, u32)]) -> Vec<(String, u32)> {
        items
            .iter()
            .map(|(category, count)| (category.to_string(), *count))
            .collect()
    }

    #[test]
    fn no_failures_is_an_empty_plan() {
        let plan = plan(&[], 3);
        assert!(plan.is_empty());
        assert_eq!(nudge_limit(3, &plan), 3);
    }

    #[test]
    fn repeated_premature_completion_adds_bounded_nudges() {
        let once = plan(&pairs(&[("premature_completion", 1)]), 3);
        assert_eq!(once.nudge_bonus, 1);
        let twice = plan(&pairs(&[("premature_completion", 2)]), 3);
        assert_eq!(twice.nudge_bonus, 2);
        assert_eq!(nudge_limit(3, &twice), 5);
        // The hard ceiling is never exceeded.
        assert_eq!(nudge_limit(5, &twice), 5);
        assert_eq!(plan(&pairs(&[("verification", 5)]), 5).nudge_bonus, 0);
    }

    #[test]
    fn boundary_and_state_failures_force_an_approach_change() {
        let recovery_plan = plan(
            &pairs(&[("boundary_condition", 2), ("state_management", 1)]),
            3,
        );
        assert!(recovery_plan.approach_change);
        assert_eq!(recovery_plan.nudge_bonus, 0);
        assert!(recovery_plan
            .checks
            .iter()
            .any(|check| check.starts_with("Boundary check")));
        assert!(recovery_plan
            .checks
            .iter()
            .any(|check| check.starts_with("State check")));
        let plain = plan(&pairs(&[("verification", 1)]), 3);
        assert!(!plain.approach_change);
    }

    #[test]
    fn checks_are_deduplicated_and_bounded() {
        let plan = plan(
            &pairs(&[
                ("boundary_condition", 3),
                ("concurrency", 2),
                ("verification", 2),
                ("planning", 1),
                ("recovery", 1),
            ]),
            3,
        );
        assert_eq!(plan.checks.len(), MAX_CHECKS);
        let unique: std::collections::HashSet<_> = plan.checks.iter().collect();
        assert_eq!(unique.len(), plan.checks.len());
    }

    #[test]
    fn unknown_categories_are_ignored() {
        let plan = plan(&pairs(&[("mystery", 4), ("", 1)]), 2);
        assert!(plan.is_empty());
    }

    #[test]
    fn nudge_limit_is_at_least_one() {
        let plan = RecoveryPlan::default();
        assert_eq!(nudge_limit(0, &plan), 1);
    }
}
