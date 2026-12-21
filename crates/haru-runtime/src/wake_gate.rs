//! Server-checked wake gates for scheduled agents.
//!
//! A gate decides whether a scheduled fire should wake an agent at all. It is
//! deliberately pure: hosts probe their own state (a branch head, a file hash,
//! PR checks) and hand the observed value here. A gate never runs a command the
//! model wrote, never wakes on a probe error, and never wakes past its daily
//! budget.

/// What a gate says about the next scheduled wake.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GateDecision {
    /// No gate configured: fire normally.
    NoGate,
    /// First observation: record it, do not wake.
    Baseline,
    /// Nothing changed: do not wake.
    Unchanged,
    /// The value changed and the daily budget allows a wake.
    Changed,
    /// The probe failed: never wake on an error.
    ProbeFailed,
    /// Changed, but the daily wake budget is spent. The change stays pending
    /// so the first tick after the day resets reports it.
    BudgetExhausted,
}

/// Decide one gate check.
///
/// `previous` is the last successfully observed value (a baseline is stored
/// after the first check), `current` is the fresh probe (`None` = failed),
/// `wakes_today` is the count for the current day and `budget` its cap.
pub fn decide_gate(
    previous: Option<&str>,
    current: Option<&str>,
    wakes_today: u32,
    budget: u32,
) -> GateDecision {
    let Some(current) = current else {
        return GateDecision::ProbeFailed;
    };
    match previous {
        None => GateDecision::Baseline,
        Some(previous) if previous == current => GateDecision::Unchanged,
        Some(_) if wakes_today >= budget => GateDecision::BudgetExhausted,
        Some(_) => GateDecision::Changed,
    }
}

/// The UTC day (`YYYY-MM-DD`) an epoch-millisecond instant belongs to.
///
/// Kept dependency-free (no chrono in this crate) with the civil-from-days
/// algorithm; the epoch day 0 is 1970-01-01.
pub fn utc_day_key(now_ms: i64) -> String {
    let days = now_ms.div_euclid(86_400_000);
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02}")
}

/// Howard Hinnant's `civil_from_days`: days since 1970-01-01 to (y, m, d).
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64; // [0, 146096]
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365; // [0, 399]
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32; // [1, 31]
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32; // [1, 12]
    (if m <= 2 { y + 1 } else { y }, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gate_decisions_cover_every_state() {
        assert_eq!(decide_gate(None, Some("a"), 0, 4), GateDecision::Baseline);
        assert_eq!(
            decide_gate(Some("a"), Some("a"), 0, 4),
            GateDecision::Unchanged
        );
        assert_eq!(
            decide_gate(Some("a"), Some("b"), 0, 4),
            GateDecision::Changed
        );
        assert_eq!(
            decide_gate(Some("a"), Some("b"), 4, 4),
            GateDecision::BudgetExhausted
        );
        assert_eq!(
            decide_gate(Some("a"), None, 0, 4),
            GateDecision::ProbeFailed
        );
        // A failed probe is never a wake, even with a previous value.
        assert_eq!(decide_gate(None, None, 0, 4), GateDecision::ProbeFailed);
    }

    #[test]
    fn utc_day_key_matches_known_dates() {
        assert_eq!(utc_day_key(0), "1970-01-01");
        assert_eq!(utc_day_key(1_704_067_200_000), "2024-01-01");
        assert_eq!(utc_day_key(1_704_067_200_000 + 86_400_000), "2024-01-02");
        // 2024 is a leap year: Feb 29 exists.
        assert_eq!(utc_day_key(1_709_164_800_000), "2024-02-29");
        // Before the epoch still maps to a real date.
        assert_eq!(utc_day_key(-86_400_000), "1969-12-31");
    }
}
