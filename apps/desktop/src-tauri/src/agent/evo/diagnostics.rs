//! Phase 14: root-cause diagnostics for settled episodes.
//!
//! A diagnosis is a hypothesis, not a verdict: it names the most likely cause
//! of a failure together with the observations that support it. It is derived
//! only from durable evidence (the ground-truth outcome, failure categories and
//! turn counters) and never changes an outcome by itself.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::outcome::{EpisodeOutcome, FailureCategory};
use super::EvoEpisode;

/// A bounded vocabulary of root causes, aligned with the failure taxonomy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureCause {
    PrematureCompletion,
    MissingContext,
    RepetitiveLoop,
    VerificationGap,
    ProviderInstability,
    ContextLoss,
    BoundaryBlindness,
    ConcurrencyBlindness,
    StateCorruption,
    PlanningFailure,
    ToolMisuse,
    Unknown,
}

impl FailureCause {
    pub const ALL: [FailureCause; 12] = [
        FailureCause::PrematureCompletion,
        FailureCause::MissingContext,
        FailureCause::RepetitiveLoop,
        FailureCause::VerificationGap,
        FailureCause::ProviderInstability,
        FailureCause::ContextLoss,
        FailureCause::BoundaryBlindness,
        FailureCause::ConcurrencyBlindness,
        FailureCause::StateCorruption,
        FailureCause::PlanningFailure,
        FailureCause::ToolMisuse,
        FailureCause::Unknown,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::PrematureCompletion => "premature_completion",
            Self::MissingContext => "missing_context",
            Self::RepetitiveLoop => "repetitive_loop",
            Self::VerificationGap => "verification_gap",
            Self::ProviderInstability => "provider_instability",
            Self::ContextLoss => "context_loss",
            Self::BoundaryBlindness => "boundary_blindness",
            Self::ConcurrencyBlindness => "concurrency_blindness",
            Self::StateCorruption => "state_corruption",
            Self::PlanningFailure => "planning_failure",
            Self::ToolMisuse => "tool_misuse",
            Self::Unknown => "unknown",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|cause| cause.as_str() == raw)
    }
}

/// One hypothesis with its supporting observations.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Diagnosis {
    pub cause: FailureCause,
    pub confidence: f64,
    pub evidence: Vec<String>,
}

const MAX_DIAGNOSES: usize = 3;
const MIN_CONFIDENCE: f64 = 0.2;
const MAX_CONFIDENCE: f64 = 0.95;

fn bump(scores: &mut BTreeMap<FailureCause, f64>, cause: FailureCause, amount: f64) {
    *scores.entry(cause).or_insert(0.0) += amount;
}

fn note(facts: &mut BTreeMap<FailureCause, Vec<String>>, cause: FailureCause, fact: &str) {
    if fact.is_empty() {
        return;
    }
    let entry = facts.entry(cause).or_default();
    if !entry.iter().any(|existing| existing == fact) {
        entry.push(fact.to_string());
    }
}

/// Diagnose one episode from its durable signals and independent categories.
pub fn diagnose(episode: &EvoEpisode, categories: &[FailureCategory]) -> Vec<Diagnosis> {
    let mut scores: BTreeMap<FailureCause, f64> = BTreeMap::new();
    let mut facts: BTreeMap<FailureCause, Vec<String>> = BTreeMap::new();
    let mut add = |cause: FailureCause, amount: f64, fact: &str| {
        bump(&mut scores, cause, amount);
        note(&mut facts, cause, fact);
    };

    match episode.outcome {
        EpisodeOutcome::VerifiedSuccess | EpisodeOutcome::PartialSuccess => {}
        EpisodeOutcome::FalseCompletion => {
            add(
                FailureCause::PrematureCompletion,
                0.55,
                "claimed success but independent evidence failed it",
            );
            if episode.tool_calls == 0 {
                add(
                    FailureCause::PrematureCompletion,
                    0.15,
                    "finished without a tool call",
                );
            }
            if episode.files_changed == 0 {
                add(
                    FailureCause::PrematureCompletion,
                    0.1,
                    "claimed success without changing a file",
                );
            }
        }
        EpisodeOutcome::VerificationFailed => {
            add(FailureCause::VerificationGap, 0.45, "verification failed");
        }
        EpisodeOutcome::Timeout => {
            add(
                FailureCause::RepetitiveLoop,
                0.35,
                "run exceeded its deadline",
            );
            if episode.tool_calls >= 40 {
                add(
                    FailureCause::RepetitiveLoop,
                    0.2,
                    "many tool calls before the deadline",
                );
            }
            if episode.tool_calls == 0 {
                add(
                    FailureCause::ProviderInstability,
                    0.2,
                    "timed out without a tool call",
                );
            }
        }
        EpisodeOutcome::InfrastructureFailure => {
            add(
                FailureCause::ProviderInstability,
                0.8,
                "provider, network or machine failure",
            );
        }
        EpisodeOutcome::Cancelled => {}
        EpisodeOutcome::UserCorrected => {
            add(
                FailureCause::MissingContext,
                0.35,
                "a person had to correct the result",
            );
        }
        EpisodeOutcome::Regression => {
            add(
                FailureCause::VerificationGap,
                0.35,
                "a verified result later regressed",
            );
            add(
                FailureCause::PrematureCompletion,
                0.2,
                "the earlier completion was not durable",
            );
        }
        EpisodeOutcome::Unverified => {}
    }

    if episode.had_error {
        add(FailureCause::ToolMisuse, 0.2, "a tool call errored");
        add(FailureCause::RepetitiveLoop, 0.1, "a tool call errored");
    }

    for category in categories {
        let mapped = match category {
            FailureCategory::BoundaryCondition => (
                FailureCause::BoundaryBlindness,
                0.6,
                "repeated boundary-condition failures",
            ),
            FailureCategory::RequirementOmission => (
                FailureCause::MissingContext,
                0.45,
                "requirements were omitted",
            ),
            FailureCategory::Concurrency => (
                FailureCause::ConcurrencyBlindness,
                0.6,
                "repeated concurrency failures",
            ),
            FailureCategory::StateManagement => (
                FailureCause::StateCorruption,
                0.55,
                "state-management failures",
            ),
            FailureCategory::Verification => {
                (FailureCause::VerificationGap, 0.5, "verification failures")
            }
            FailureCategory::PrematureCompletion => (
                FailureCause::PrematureCompletion,
                0.6,
                "premature completion was observed",
            ),
            FailureCategory::ToolMisuse => {
                (FailureCause::ToolMisuse, 0.5, "tool misuse was observed")
            }
            FailureCategory::Efficiency => {
                (FailureCause::RepetitiveLoop, 0.25, "inefficient tool use")
            }
            FailureCategory::Recovery => (
                FailureCause::RepetitiveLoop,
                0.3,
                "recovery attempts failed",
            ),
            FailureCategory::ContextLoss => (FailureCause::ContextLoss, 0.6, "context was lost"),
            FailureCategory::Planning => (FailureCause::PlanningFailure, 0.6, "planning failed"),
            FailureCategory::Unknown => continue,
        };
        add(mapped.0, mapped.1, mapped.2);
    }

    let mut out: Vec<Diagnosis> = scores
        .into_iter()
        .map(|(cause, score)| Diagnosis {
            cause,
            confidence: score.clamp(0.0, MAX_CONFIDENCE),
            evidence: facts.remove(&cause).unwrap_or_default(),
        })
        .filter(|diagnosis| diagnosis.confidence >= MIN_CONFIDENCE)
        .collect();
    out.sort_by(|a, b| {
        b.confidence
            .partial_cmp(&a.confidence)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.cause.cmp(&b.cause))
    });
    out.truncate(MAX_DIAGNOSES);
    out
}

/// Cause counts across many diagnoses, most frequent first.
pub fn summary(diagnoses: &[Diagnosis]) -> Vec<(FailureCause, usize)> {
    let mut counts: BTreeMap<FailureCause, usize> = BTreeMap::new();
    for diagnosis in diagnoses {
        *counts.entry(diagnosis.cause).or_insert(0) += 1;
    }
    let mut rows: Vec<(FailureCause, usize)> = counts.into_iter().collect();
    rows.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    rows
}

#[cfg(test)]
mod tests {
    use super::super::outcome::{EpisodeOutcome, FailureCategory};
    use super::super::test_support::episode;
    use super::*;

    #[test]
    fn false_completion_is_diagnosed_as_premature() {
        let mut ep = episode("s1", EpisodeOutcome::FalseCompletion);
        ep.tool_calls = 0;
        let out = diagnose(&ep, &[]);
        assert_eq!(out[0].cause, FailureCause::PrematureCompletion);
        assert!(out[0].confidence >= 0.7);
        assert!(out[0]
            .evidence
            .iter()
            .any(|e| e.contains("claimed success")));
    }

    #[test]
    fn infrastructure_failure_is_not_blamed_on_the_agent() {
        let ep = episode("s1", EpisodeOutcome::InfrastructureFailure);
        let out = diagnose(&ep, &[]);
        assert_eq!(out[0].cause, FailureCause::ProviderInstability);
    }

    #[test]
    fn categories_map_to_their_causes() {
        let ep = episode("s1", EpisodeOutcome::VerificationFailed);
        let out = diagnose(
            &ep,
            &[
                FailureCategory::BoundaryCondition,
                FailureCategory::Concurrency,
                FailureCategory::ContextLoss,
            ],
        );
        let causes: Vec<FailureCause> = out.iter().map(|d| d.cause).collect();
        assert!(causes.contains(&FailureCause::BoundaryBlindness));
        assert!(causes.contains(&FailureCause::ConcurrencyBlindness));
        assert!(causes.contains(&FailureCause::ContextLoss));
        assert!(out.len() <= MAX_DIAGNOSES);
    }

    #[test]
    fn verified_success_has_no_failure_diagnosis() {
        let ep = episode("s1", EpisodeOutcome::VerifiedSuccess);
        assert!(diagnose(&ep, &[]).is_empty());
    }

    #[test]
    fn diagnoses_are_bounded_and_ordered() {
        let ep = episode("s1", EpisodeOutcome::Timeout);
        let out = diagnose(
            &ep,
            &[
                FailureCategory::Recovery,
                FailureCategory::Efficiency,
                FailureCategory::ToolMisuse,
                FailureCategory::Planning,
            ],
        );
        assert!(out.len() <= MAX_DIAGNOSES);
        assert!(out
            .windows(2)
            .all(|pair| pair[0].confidence >= pair[1].confidence));
        assert!(out.iter().all(|d| d.confidence <= MAX_CONFIDENCE));
    }

    #[test]
    fn summary_orders_by_count_then_name() {
        let a = Diagnosis {
            cause: FailureCause::PlanningFailure,
            confidence: 0.6,
            evidence: vec![],
        };
        let b = Diagnosis {
            cause: FailureCause::ContextLoss,
            confidence: 0.5,
            evidence: vec![],
        };
        let rows = summary(&[a.clone(), b, a]);
        assert_eq!(rows[0], (FailureCause::PlanningFailure, 2));
        assert_eq!(rows[1], (FailureCause::ContextLoss, 1));
    }
}
