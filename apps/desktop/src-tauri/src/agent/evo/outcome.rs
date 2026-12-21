//! Ground-truth outcome vocabulary for EVO.
//!
//! The agent's own completion claim is only the first observation of an
//! episode. Independent checks (hidden tests, compilers, reviewers, a user
//! correction) may arrive later and must be able to revise what EVO believes
//! about the same run. This module is pure: it classifies evidence and derives
//! the effective outcome. Persistence lives in `store` and `mod`.

use serde::{Deserialize, Serialize};

/// Maximum bytes retained for one evidence detail string.
pub const MAX_OUTCOME_DETAIL_CHARS: usize = 1000;
/// Maximum bytes accepted for one idempotency key.
pub const MAX_EVIDENCE_KEY_CHARS: usize = 200;
/// Maximum bytes accepted for one model identity.
pub const MAX_MODEL_CHARS: usize = 120;

/// The best-known truth about one settled episode.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EpisodeOutcome {
    /// Nothing independent has checked the run yet.
    #[default]
    Unverified,
    /// Independent evidence confirmed the result.
    VerifiedSuccess,
    /// Some requirements are met but the result is not fully verified.
    /// Reserved for callers that can establish partial credit.
    PartialSuccess,
    /// The agent claimed success and independent evidence failed it.
    FalseCompletion,
    /// The agent did not claim success and verification failed.
    VerificationFailed,
    /// The run exceeded its deadline.
    Timeout,
    /// The user or the harness cancelled the run.
    Cancelled,
    /// The provider, network or machine failed. Not a judgement of the agent.
    InfrastructureFailure,
    /// A person corrected or reverted the result.
    UserCorrected,
    /// A previously verified result later failed.
    Regression,
}

impl EpisodeOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unverified => "unverified",
            Self::VerifiedSuccess => "verified_success",
            Self::PartialSuccess => "partial_success",
            Self::FalseCompletion => "false_completion",
            Self::VerificationFailed => "verification_failed",
            Self::Timeout => "timeout",
            Self::Cancelled => "cancelled",
            Self::InfrastructureFailure => "infrastructure_failure",
            Self::UserCorrected => "user_corrected",
            Self::Regression => "regression",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Some(match value.trim().to_ascii_lowercase().as_str() {
            "unverified" => Self::Unverified,
            "verified_success" | "verified-success" | "passed" => Self::VerifiedSuccess,
            "partial_success" | "partial-success" => Self::PartialSuccess,
            "false_completion" | "false-completion" => Self::FalseCompletion,
            "verification_failed" | "verification-failed" | "failed" => Self::VerificationFailed,
            "timeout" | "timed_out" => Self::Timeout,
            "cancelled" | "canceled" => Self::Cancelled,
            "infrastructure_failure" | "infrastructure-failure" | "error" => {
                Self::InfrastructureFailure
            }
            "user_corrected" | "user-corrected" => Self::UserCorrected,
            "regression" => Self::Regression,
            _ => return None,
        })
    }

    /// An outcome that says something went wrong with the agent's work.
    pub fn is_agent_failure(self) -> bool {
        matches!(
            self,
            Self::FalseCompletion
                | Self::VerificationFailed
                | Self::Regression
                | Self::UserCorrected
        )
    }

    /// Infrastructure and cancellation are not evidence about agent quality.
    pub fn is_excluded_from_learning(self) -> bool {
        matches!(
            self,
            Self::InfrastructureFailure | Self::Cancelled | Self::Unverified
        )
    }

    pub fn counts_as_win(self) -> bool {
        self == Self::VerifiedSuccess
    }
}

/// One independent observation about an episode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutcomeVerdict {
    Passed,
    Failed,
    Timeout,
    Error,
    Cancelled,
    UserCorrected,
}

impl OutcomeVerdict {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Passed => "passed",
            Self::Failed => "failed",
            Self::Timeout => "timeout",
            Self::Error => "error",
            Self::Cancelled => "cancelled",
            Self::UserCorrected => "user_corrected",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Some(match value.trim().to_ascii_lowercase().as_str() {
            "passed" | "pass" | "success" | "succeeded" => Self::Passed,
            "failed" | "fail" | "failure" => Self::Failed,
            "timeout" | "timed_out" => Self::Timeout,
            "error" | "infrastructure_error" => Self::Error,
            "cancelled" | "canceled" | "aborted" => Self::Cancelled,
            "user_corrected" | "corrected" | "reverted" => Self::UserCorrected,
            _ => return None,
        })
    }
}

/// Coarse, curated failure taxonomy. Categories drive lesson selection; raw
/// failure text is never copied into a lesson.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum FailureCategory {
    BoundaryCondition,
    RequirementOmission,
    Concurrency,
    StateManagement,
    Verification,
    PrematureCompletion,
    ToolMisuse,
    Efficiency,
    Recovery,
    ContextLoss,
    Planning,
    #[default]
    Unknown,
}

impl FailureCategory {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::BoundaryCondition => "boundary_condition",
            Self::RequirementOmission => "requirement_omission",
            Self::Concurrency => "concurrency",
            Self::StateManagement => "state_management",
            Self::Verification => "verification",
            Self::PrematureCompletion => "premature_completion",
            Self::ToolMisuse => "tool_misuse",
            Self::Efficiency => "efficiency",
            Self::Recovery => "recovery",
            Self::ContextLoss => "context_loss",
            Self::Planning => "planning",
            Self::Unknown => "unknown",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        let lower = value.trim().to_ascii_lowercase();
        let normalized = lower.replace([' ', '-'], "_");
        Some(match normalized.as_str() {
            "boundary" | "boundary_condition" | "edge_case" | "off_by_one" | "limit" => {
                Self::BoundaryCondition
            }
            "requirement" | "requirements" | "requirement_omission" | "spec" | "contract" => {
                Self::RequirementOmission
            }
            "concurrency" | "race" | "race_condition" | "async" | "deadlock" | "cancellation" => {
                Self::Concurrency
            }
            "state" | "state_management" | "transaction" | "atomicity" | "rollback"
            | "persistence" | "isolation" => Self::StateManagement,
            "verification" | "testing" | "test" | "coverage" => Self::Verification,
            "premature_completion" | "false_completion" | "overclaim" | "hallucinated_success" => {
                Self::PrematureCompletion
            }
            "tool" | "tool_misuse" | "permission" | "command" => Self::ToolMisuse,
            "efficiency" | "token" | "latency" | "cost" | "performance" => Self::Efficiency,
            "recovery" | "timeout" | "loop" | "stuck" => Self::Recovery,
            "context" | "context_loss" | "compaction" | "memory" => Self::ContextLoss,
            "planning" | "dependency" | "ordering" | "decomposition" => Self::Planning,
            _ => return None,
        })
    }

    /// Deterministic keyword inference used only when the caller supplies no
    /// category. The first matching category in this fixed order wins.
    pub fn infer(text: &str) -> Self {
        let lower = text.to_ascii_lowercase();
        let has = |needles: &[&str]| needles.iter().any(|needle| lower.contains(needle));
        if has(&["race", "concurren", "deadlock", "interleav", "cancellation"]) {
            Self::Concurrency
        } else if has(&[
            "transaction",
            "rollback",
            "atomic",
            "stale",
            "aliasing",
            "persist",
        ]) {
            Self::StateManagement
        } else if has(&[
            "boundary",
            "off-by-one",
            "off by one",
            "expiry",
            "expired",
            "limit",
        ]) {
            Self::BoundaryCondition
        } else if has(&[
            "requirement",
            "spec",
            "contract",
            "missing field",
            "omitted",
        ]) {
            Self::RequirementOmission
        } else if has(&["timeout", "timed out", "loop", "stuck", "recovery"]) {
            Self::Recovery
        } else if has(&["context", "compaction", "forgot", "memory"]) {
            Self::ContextLoss
        } else if has(&["plan", "dependency", "ordering", "sequence"]) {
            Self::Planning
        } else if has(&["tool", "command", "permission", "denied"]) {
            Self::ToolMisuse
        } else if has(&["token", "latency", "slow", "cost"]) {
            Self::Efficiency
        } else if has(&["test", "verify", "check", "assert"]) {
            Self::Verification
        } else {
            Self::Unknown
        }
    }
}

/// Caller-supplied evidence about one settled episode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutcomeEvidence {
    /// Idempotency key. Repeating the same key never applies twice.
    pub key: String,
    pub verdict: OutcomeVerdict,
    pub category: Option<FailureCategory>,
    /// Model that produced the checked work, when known. Only used to scope
    /// lessons; it is never part of a lesson's text.
    pub model: String,
    pub detail: String,
}

impl OutcomeEvidence {
    pub fn new(key: impl Into<String>, verdict: OutcomeVerdict) -> Self {
        Self {
            key: key.into(),
            verdict,
            category: None,
            model: String::new(),
            detail: String::new(),
        }
    }

    pub fn with_category(mut self, category: FailureCategory) -> Self {
        self.category = Some(category);
        self
    }

    pub fn with_model(mut self, model: impl Into<String>) -> Self {
        self.model = model.into();
        self
    }

    pub fn with_detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = detail.into();
        self
    }

    /// Reject unusable evidence and bound everything that is persisted.
    pub fn sanitized(mut self) -> Result<Self, String> {
        self.key = self.key.trim().to_string();
        if self.key.is_empty() {
            return Err("outcome evidence needs a non-empty key".to_string());
        }
        if self.key.chars().count() > MAX_EVIDENCE_KEY_CHARS {
            return Err("outcome evidence key is too long".to_string());
        }
        self.model = sanitize_model(&self.model);
        self.detail = sanitize_detail(&self.detail);
        Ok(self)
    }
}

/// Normalize a model identity into a bounded scope-safe token. Case is kept
/// (model ids are compared verbatim); whitespace and control characters are
/// not.
pub fn sanitize_model(model: &str) -> String {
    let cleaned: String = model
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .map(|c| if c.is_whitespace() { '-' } else { c })
        .take(MAX_MODEL_CHARS)
        .collect();
    cleaned.trim_matches('-').to_string()
}

/// Strip control characters and bound an evidence detail. Details are never
/// used for lessons; they exist only so a person can audit the ledger.
pub fn sanitize_detail(detail: &str) -> String {
    let cleaned: String = detail
        .chars()
        .filter(|c| *c != '\0' && (!c.is_control() || matches!(c, '\n' | '\t')))
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.chars().count() <= MAX_OUTCOME_DETAIL_CHARS {
        return trimmed.to_string();
    }
    let mut out: String = trimmed.chars().take(MAX_OUTCOME_DETAIL_CHARS - 1).collect();
    out.push('…');
    out
}

/// Derive the effective outcome from the prior belief, the agent's claim and
/// one verdict.
///
/// * A failure can never be cleared by a later pass on the same episode:
///   `FalseCompletion`, `Regression` and `UserCorrected` are sticky facts about
///   that run. A pass upgrades every other prior state.
/// * A verified episode that later fails is a `Regression`, not a first-time
///   failure.
/// * `Error` is attributed to infrastructure, never to the agent.
pub fn derive_outcome(
    claimed_success: bool,
    prior: EpisodeOutcome,
    verdict: OutcomeVerdict,
) -> EpisodeOutcome {
    use EpisodeOutcome as O;
    use OutcomeVerdict as V;
    // Disproved claims and corrections are facts about that run: no later
    // observation clears them.
    if matches!(prior, O::FalseCompletion | O::Regression | O::UserCorrected) {
        return prior;
    }
    match verdict {
        V::Passed => O::VerifiedSuccess,
        V::Failed => {
            if prior == O::VerifiedSuccess {
                O::Regression
            } else if claimed_success {
                O::FalseCompletion
            } else {
                O::VerificationFailed
            }
        }
        // An ambiguous or infrastructure verdict never demotes an already
        // verified result.
        V::Timeout | V::Error | V::Cancelled if prior == O::VerifiedSuccess => prior,
        V::Timeout => O::Timeout,
        V::Error => O::InfrastructureFailure,
        V::Cancelled => O::Cancelled,
        V::UserCorrected => O::UserCorrected,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_check_on_a_claimed_success_is_a_false_completion() {
        assert_eq!(
            derive_outcome(true, EpisodeOutcome::Unverified, OutcomeVerdict::Failed),
            EpisodeOutcome::FalseCompletion
        );
        assert_eq!(
            derive_outcome(false, EpisodeOutcome::Unverified, OutcomeVerdict::Failed),
            EpisodeOutcome::VerificationFailed
        );
        assert_eq!(
            derive_outcome(
                true,
                EpisodeOutcome::VerifiedSuccess,
                OutcomeVerdict::Failed
            ),
            EpisodeOutcome::Regression
        );
    }

    #[test]
    fn a_later_pass_never_clears_a_false_completion() {
        for sticky in [
            EpisodeOutcome::FalseCompletion,
            EpisodeOutcome::Regression,
            EpisodeOutcome::UserCorrected,
        ] {
            assert_eq!(derive_outcome(true, sticky, OutcomeVerdict::Passed), sticky);
        }
        for upgradeable in [
            EpisodeOutcome::Unverified,
            EpisodeOutcome::VerificationFailed,
            EpisodeOutcome::Timeout,
            EpisodeOutcome::InfrastructureFailure,
            EpisodeOutcome::Cancelled,
        ] {
            assert_eq!(
                derive_outcome(false, upgradeable, OutcomeVerdict::Passed),
                EpisodeOutcome::VerifiedSuccess
            );
        }
    }

    #[test]
    fn infrastructure_and_cancellation_are_not_agent_failures() {
        for verdict in [OutcomeVerdict::Error, OutcomeVerdict::Cancelled] {
            let outcome = derive_outcome(true, EpisodeOutcome::Unverified, verdict);
            assert!(!outcome.is_agent_failure());
            assert!(outcome.is_excluded_from_learning());
            assert!(!outcome.counts_as_win());
            // ... but they never demote an already verified result either.
            assert_eq!(
                derive_outcome(true, EpisodeOutcome::VerifiedSuccess, verdict),
                EpisodeOutcome::VerifiedSuccess
            );
        }
        assert_eq!(
            derive_outcome(true, EpisodeOutcome::Unverified, OutcomeVerdict::Timeout),
            EpisodeOutcome::Timeout
        );
        assert_eq!(
            derive_outcome(
                true,
                EpisodeOutcome::VerifiedSuccess,
                OutcomeVerdict::Timeout
            ),
            EpisodeOutcome::VerifiedSuccess
        );
    }

    #[test]
    fn outcomes_and_verdicts_round_trip_through_their_wire_names() {
        for outcome in [
            EpisodeOutcome::Unverified,
            EpisodeOutcome::VerifiedSuccess,
            EpisodeOutcome::PartialSuccess,
            EpisodeOutcome::FalseCompletion,
            EpisodeOutcome::VerificationFailed,
            EpisodeOutcome::Timeout,
            EpisodeOutcome::Cancelled,
            EpisodeOutcome::InfrastructureFailure,
            EpisodeOutcome::UserCorrected,
            EpisodeOutcome::Regression,
        ] {
            assert_eq!(EpisodeOutcome::parse(outcome.as_str()), Some(outcome));
            let json = serde_json::to_string(&outcome).unwrap();
            assert_eq!(json, format!("\"{}\"", outcome.as_str()));
            assert_eq!(
                serde_json::from_str::<EpisodeOutcome>(&json).unwrap(),
                outcome
            );
        }
        for verdict in [
            OutcomeVerdict::Passed,
            OutcomeVerdict::Failed,
            OutcomeVerdict::Timeout,
            OutcomeVerdict::Error,
            OutcomeVerdict::Cancelled,
            OutcomeVerdict::UserCorrected,
        ] {
            assert_eq!(OutcomeVerdict::parse(verdict.as_str()), Some(verdict));
        }
        assert_eq!(EpisodeOutcome::parse("nonsense"), None);
        assert_eq!(OutcomeVerdict::parse(""), None);
    }

    #[test]
    fn categories_parse_aliases_and_infer_deterministically() {
        assert_eq!(
            FailureCategory::parse("off-by-one"),
            Some(FailureCategory::BoundaryCondition)
        );
        assert_eq!(
            FailureCategory::parse("race condition"),
            Some(FailureCategory::Concurrency)
        );
        assert_eq!(FailureCategory::parse("invented"), None);
        assert_eq!(
            FailureCategory::infer("the lease expired one second early"),
            FailureCategory::BoundaryCondition
        );
        assert_eq!(
            FailureCategory::infer("stale writer overwrote a newer generation"),
            FailureCategory::StateManagement
        );
        assert_eq!(FailureCategory::infer(""), FailureCategory::Unknown);
    }

    #[test]
    fn evidence_is_sanitized_and_bounded() {
        let long = format!("ok\0\u{1b}[31m{}", "x".repeat(5000));
        let detail = sanitize_detail(&long);
        assert!(!detail.contains('\0'));
        assert!(!detail.contains('\u{1b}'));
        assert_eq!(detail.chars().count(), MAX_OUTCOME_DETAIL_CHARS);
        assert!(OutcomeEvidence::new("  ", OutcomeVerdict::Passed)
            .sanitized()
            .is_err());
        let key = "k".repeat(MAX_EVIDENCE_KEY_CHARS + 1);
        assert!(OutcomeEvidence::new(key, OutcomeVerdict::Passed)
            .sanitized()
            .is_err());
    }

    #[test]
    fn model_ids_are_bounded_tokens() {
        assert_eq!(
            sanitize_model("  subq-savant-1.4-free "),
            "subq-savant-1.4-free"
        );
        assert_eq!(sanitize_model("a\0b\n c"), "ab-c");
        assert_eq!(sanitize_model(""), "");
        assert_eq!(sanitize_model("   "), "");
        let long = sanitize_model(&"m".repeat(500));
        assert_eq!(long.chars().count(), MAX_MODEL_CHARS);
        let evidence = OutcomeEvidence::new("k", OutcomeVerdict::Passed)
            .with_model("  my model ")
            .sanitized()
            .expect("sanitized");
        assert_eq!(evidence.model, "my-model");
    }
}
