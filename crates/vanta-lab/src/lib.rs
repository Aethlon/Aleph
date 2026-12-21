//! VANTA's falsification harness.
//!
//! This crate exists to try to prove VANTA wrong, and it is deliberately not
//! linked into the application. Three things belong here and nowhere else:
//!
//! - **Synthetic repositories** ([`synthetic`]) of a known shape, so a measurement
//!   depends on the shape rather than on whoever ran it.
//! - **The legacy walk, replayed** ([`falsify`]), so a claim about being faster is
//!   measured against the real algorithm rather than a description of it.
//! - **Adversarial cases** — the refactor that must cost nothing, the shared
//!   utility that must cost everything, the change that must not widen.
//!
//! A benchmark that cannot fail is not a benchmark. Every comparison here prints
//! its ratio and its agreement, and asserts *agreement* rather than a speedup: a
//! fast wrong answer is the only genuinely bad outcome, and asserting a speedup
//! would let a future change buy time by reaching fewer entities.

pub mod falsify;
pub mod synthetic;

pub use falsify::{compare, Comparison, Measurement, NaiveWalker};
pub use synthetic::{generate, Repo, Shape};

/// One claim, and whether this run supports it.
#[derive(Debug, Clone)]
pub struct Verdict {
    pub claim: String,
    pub holds: bool,
    /// The numbers behind the verdict, so a failure says which way.
    pub detail: String,
}

impl Verdict {
    pub fn pass(claim: &str, detail: impl Into<String>) -> Self {
        Verdict {
            claim: claim.to_string(),
            holds: true,
            detail: detail.into(),
        }
    }

    pub fn fail(claim: &str, detail: impl Into<String>) -> Self {
        Verdict {
            claim: claim.to_string(),
            holds: false,
            detail: detail.into(),
        }
    }

    /// Whether the verdict carries enough information to act on.
    ///
    /// A failure with no detail cannot be diagnosed, and a pass with none cannot
    /// be trusted — a benchmark that reports a bare boolean is asking to be
    /// believed on faith, which is the opposite of what this crate is for.
    pub fn is_informative(&self) -> bool {
        !self.claim.is_empty() && !self.detail.is_empty()
    }
}

/// The report, with a non-zero exit on any failure.
///
/// The exit code is the point. A falsification harness that prints a failure and
/// exits 0 will be ignored the first time it is inconvenient.
pub struct Report {
    pub verdicts: Vec<Verdict>,
}

impl Report {
    pub fn new() -> Self {
        Report {
            verdicts: Vec::new(),
        }
    }

    pub fn record(&mut self, verdict: Verdict) {
        self.verdicts.push(verdict);
    }

    pub fn failures(&self) -> usize {
        self.verdicts.iter().filter(|v| !v.holds).count()
    }

    pub fn all_hold(&self) -> bool {
        self.failures() == 0
    }

    pub fn print(&self) {
        println!();
        println!("  VANTA falsification report");
        println!("  {}", "-".repeat(72));
        for verdict in &self.verdicts {
            let mark = if verdict.holds { "PASS" } else { "FAIL" };
            println!("  [{mark}] {}", verdict.claim);
            println!("         {}", verdict.detail);
        }
        println!("  {}", "-".repeat(72));
        let total = self.verdicts.len();
        println!("  {}/{} claims hold", total - self.failures(), total);
    }
}

impl Default for Report {
    fn default() -> Self {
        Report::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_report_with_no_failures_holds() {
        let mut report = Report::new();
        report.record(Verdict::pass("a", "ok"));
        assert!(report.all_hold());
        assert_eq!(report.failures(), 0);
    }

    #[test]
    fn one_failure_fails_the_report() {
        let mut report = Report::new();
        report.record(Verdict::pass("a", "ok"));
        report.record(Verdict::fail("b", "reached 3, expected 5"));
        assert!(!report.all_hold());
        assert_eq!(report.failures(), 1);
    }

    #[test]
    fn an_empty_report_holds_vacuously() {
        // A harness that ran nothing has proved nothing, so this is worth naming.
        let report = Report::new();
        assert!(report.all_hold());
        assert_eq!(report.verdicts.len(), 0);
    }

    #[test]
    fn a_verdict_without_a_detail_is_not_informative() {
        // A failure with no numbers cannot be diagnosed, and a pass with none
        // cannot be trusted.
        assert!(!Verdict::pass("a", "").is_informative());
        assert!(!Verdict::fail("a", "").is_informative());
        assert!(Verdict::fail("a", "reached 3, expected 5").is_informative());
    }

    #[test]
    fn a_verdict_without_a_claim_is_not_informative() {
        assert!(!Verdict::pass("", "ok").is_informative());
    }

    #[test]
    fn a_reported_verdict_is_informative() {
        let mut report = Report::new();
        report.record(Verdict::pass("agreement", "same: 2 reached"));
        report.record(Verdict::fail("speedup", "reached 3, expected 5"));
        assert!(report.verdicts.iter().all(|v| v.is_informative()));
    }
}
