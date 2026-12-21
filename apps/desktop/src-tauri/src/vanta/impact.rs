//! Phase 11: one impact report for a change.
//!
//! Combines the dependency ranking, changed-file test mapping and retrieval
//! feedback into a bounded answer: what else is likely affected, which tests
//! to run, and how risky the change looks. It reads the graph when a snapshot
//! is supplied and degrades to path heuristics otherwise.

use serde::{Deserialize, Serialize};

use super::graph::Snapshot;
use super::relevance::{rank_files, RelevanceHit};
use super::retrieval_feedback::{self, FeedbackTable};
use super::test_mapping::{is_test_path, related_tests};

pub const DEFAULT_LIMIT: usize = 12;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ImpactReport {
    pub seeds: Vec<String>,
    pub ranked: Vec<RelevanceHit>,
    pub tests: Vec<String>,
    pub risk: String,
    pub reasons: Vec<String>,
}

pub fn assess(
    snapshot: Option<&Snapshot>,
    changed: &[String],
    goal: &str,
    feedback: &FeedbackTable,
    limit: usize,
) -> ImpactReport {
    let limit = limit.max(1);
    let seeds: Vec<String> = changed.to_vec();
    let mut ranked = match snapshot {
        Some(snapshot) => rank_files(snapshot, &seeds, goal, limit),
        None => Vec::new(),
    };
    if ranked.is_empty() {
        ranked = changed
            .iter()
            .map(|path| RelevanceHit {
                path: path.clone(),
                score: 1.0,
                distance: Some(0),
                reason: "changed file".to_string(),
            })
            .collect();
    }
    retrieval_feedback::reweight(feedback, &mut ranked);
    ranked.truncate(limit);

    let candidates: Vec<String> = snapshot
        .map(|snapshot| snapshot.file_paths())
        .unwrap_or_default();
    let mut tests: Vec<String> = Vec::new();
    for path in changed {
        for test in related_tests(path, &candidates) {
            if !tests.contains(&test) {
                tests.push(test);
            }
        }
    }
    tests.truncate(limit);

    let non_test_changes = changed.iter().filter(|path| !is_test_path(path)).count();
    let risk = if ranked.len() >= 20 || (non_test_changes >= 2 && tests.is_empty()) {
        "high"
    } else if ranked.len() >= 8 || (non_test_changes >= 1 && tests.is_empty()) {
        "medium"
    } else {
        "low"
    };

    let mut reasons = vec![format!(
        "{} changed file(s); {} ranked by dependency distance",
        changed.len(),
        ranked.len()
    )];
    if tests.is_empty() {
        reasons.push("no related test file was found by name".to_string());
    } else {
        reasons.push(format!("{} related test file(s)", tests.len()));
    }
    if !feedback.is_empty() {
        reasons.push(format!(
            "retrieval feedback applied to {} path(s)",
            feedback.len()
        ));
    }

    ImpactReport {
        seeds,
        ranked,
        tests,
        risk: risk.to_string(),
        reasons,
    }
}

#[cfg(test)]
mod tests {
    use super::super::graph::Snapshot;
    use super::super::retrieval_feedback::{record, FeedbackTable, RetrievalSignal};
    use super::super::service::VantaService;
    use super::*;

    fn snapshot() -> Snapshot {
        let mut service = VantaService::in_memory().expect("in-memory service");
        let items: Vec<(String, String)> = vec![
            (
                "src/auth.rs".to_string(),
                "pub fn verify_token(t: u8) -> bool { t > 0 }\n".to_string(),
            ),
            (
                "src/handler.rs".to_string(),
                "pub fn login() { let _ = crate::auth::verify_token(1); }\n".to_string(),
            ),
            (
                "src/auth_test.rs".to_string(),
                "fn t() { assert!(crate::auth::verify_token(1)); }\n".to_string(),
            ),
        ];
        service.index_sources(&items).expect("fixture parses");
        Snapshot::build(&service).expect("snapshot")
    }

    #[test]
    fn without_a_snapshot_the_changed_file_is_still_reported() {
        let report = assess(
            None,
            &["src/auth.rs".to_string()],
            "fix auth",
            &FeedbackTable::new(),
            DEFAULT_LIMIT,
        );
        assert_eq!(report.ranked[0].path, "src/auth.rs");
        assert_eq!(report.risk, "medium");
        assert!(report.reasons.iter().any(|reason| reason.contains("test")));
    }

    #[test]
    fn a_test_only_change_is_low_risk() {
        let report = assess(
            None,
            &["src/auth_test.rs".to_string()],
            "update the test",
            &FeedbackTable::new(),
            DEFAULT_LIMIT,
        );
        assert_eq!(report.risk, "low");
    }

    #[test]
    fn with_a_snapshot_dependents_and_tests_are_found() {
        let snapshot = snapshot();
        let report = assess(
            Some(&snapshot),
            &["src/auth.rs".to_string()],
            "fix auth",
            &FeedbackTable::new(),
            DEFAULT_LIMIT,
        );
        assert_eq!(report.ranked[0].path, "src/auth.rs");
        assert!(report.ranked.iter().any(|hit| hit.path == "src/handler.rs"));
        assert!(report.tests.contains(&"src/auth_test.rs".to_string()));
        // With a related test the change is not forced to medium.
        assert_ne!(report.risk, "high");
    }

    #[test]
    fn feedback_can_demote_a_noisy_dependency() {
        let snapshot = snapshot();
        let mut feedback = FeedbackTable::new();
        for _ in 0..8 {
            record(&mut feedback, "src/handler.rs", RetrievalSignal::Ignored);
        }
        let report = assess(
            Some(&snapshot),
            &["src/auth.rs".to_string()],
            "fix auth",
            &feedback,
            DEFAULT_LIMIT,
        );
        let handler = report
            .ranked
            .iter()
            .find(|hit| hit.path == "src/handler.rs");
        let plain = assess(
            Some(&snapshot),
            &["src/auth.rs".to_string()],
            "fix auth",
            &FeedbackTable::new(),
            DEFAULT_LIMIT,
        );
        let baseline = plain
            .ranked
            .iter()
            .find(|hit| hit.path == "src/handler.rs")
            .unwrap();
        if let Some(handler) = handler {
            assert!(handler.score < baseline.score);
        }
    }
}
