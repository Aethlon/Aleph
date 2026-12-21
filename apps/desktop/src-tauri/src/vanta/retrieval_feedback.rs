//! Retrieval feedback: which context actually helped.
//!
//! Signals are explicit (`used` when a retrieved file was edited or cited,
//! `ignored` when it was retrieved and discarded). Weights are Laplace-smoothed
//! so one observation cannot dominate, and they only reorder candidates.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::relevance::RelevanceHit;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RetrievalSignal {
    Used,
    Cited,
    Ignored,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeedbackRow {
    pub used: u32,
    pub cited: u32,
    pub ignored: u32,
}

pub type FeedbackTable = BTreeMap<String, FeedbackRow>;

fn key(path: &str) -> String {
    path.replace('\\', "/")
}

pub fn record(table: &mut FeedbackTable, path: &str, signal: RetrievalSignal) {
    let row = table.entry(key(path)).or_default();
    match signal {
        RetrievalSignal::Used => row.used = row.used.saturating_add(1),
        RetrievalSignal::Cited => row.cited = row.cited.saturating_add(1),
        RetrievalSignal::Ignored => row.ignored = row.ignored.saturating_add(1),
    }
}

/// Smoothed usefulness in `[0, 1]`; unseen paths sit at the neutral `0.5`.
pub fn weight(table: &FeedbackTable, path: &str) -> f64 {
    let Some(row) = table.get(&key(path)) else {
        return 0.5;
    };
    let positive = 2.0 * row.used as f64 + row.cited as f64;
    let negative = row.ignored as f64;
    (positive + 1.0) / (positive + negative + 2.0)
}

/// Multiply hit scores by `0.5 + weight`, preserving the base ordering when
/// there is no feedback.
pub fn reweight(table: &FeedbackTable, hits: &mut [RelevanceHit]) {
    for hit in hits.iter_mut() {
        hit.score *= 0.5 + weight(table, &hit.path);
    }
    hits.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.path.cmp(&b.path))
    });
}

pub fn rank(table: &FeedbackTable, paths: &[String]) -> Vec<String> {
    let mut out = paths.to_vec();
    out.sort_by(|a, b| {
        weight(table, b)
            .partial_cmp(&weight(table, a))
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.cmp(b))
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(path: &str, score: f64) -> RelevanceHit {
        RelevanceHit {
            path: path.to_string(),
            score,
            distance: Some(1),
            reason: "dependency".to_string(),
        }
    }

    #[test]
    fn unseen_paths_are_neutral() {
        let table = FeedbackTable::new();
        assert!((weight(&table, "src/a.rs") - 0.5).abs() < 1e-9);
    }

    #[test]
    fn used_context_gains_and_ignored_context_loses() {
        let mut table = FeedbackTable::new();
        for _ in 0..4 {
            record(&mut table, "src/used.rs", RetrievalSignal::Used);
            record(&mut table, "src/ignored.rs", RetrievalSignal::Ignored);
        }
        assert!(weight(&table, "src/used.rs") > 0.8);
        assert!(weight(&table, "src/ignored.rs") < 0.2);
    }

    #[test]
    fn reweighting_reorders_only_with_evidence() {
        let empty = FeedbackTable::new();
        let mut hits = vec![hit("src/a.rs", 0.6), hit("src/b.rs", 1.0)];
        reweight(&empty, &mut hits);
        assert_eq!(hits[0].path, "src/b.rs");

        let mut table = FeedbackTable::new();
        for _ in 0..6 {
            record(&mut table, "src/a.rs", RetrievalSignal::Used);
            record(&mut table, "src/b.rs", RetrievalSignal::Ignored);
        }
        let mut hits = vec![hit("src/a.rs", 0.6), hit("src/b.rs", 1.0)];
        reweight(&table, &mut hits);
        assert_eq!(hits[0].path, "src/a.rs");
    }

    #[test]
    fn ranking_is_deterministic() {
        let mut table = FeedbackTable::new();
        record(&mut table, "src/b.rs", RetrievalSignal::Cited);
        let paths = vec!["src/a.rs".to_string(), "src/b.rs".to_string()];
        assert_eq!(rank(&table, &paths), vec!["src/b.rs", "src/a.rs"]);
    }
}
