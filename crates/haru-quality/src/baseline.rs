//! Baseline-aware enforcement: the ratchet that makes a large legacy tree usable.
//!
//! The baseline is a project file, not a database table:
//! `.haru/quality-baseline.json`. That keeps the gate free of schema migrations
//! and lets a team commit the debt record with the tree it describes.
//!
//! An entry is `fingerprint -> remaining count`, so two identical violations are
//! two entries, not one key that silently suppresses both forever. Matching
//! consumes a count: a finding is baselined only while the recorded debt for its
//! fingerprint is not exhausted. Everything else is new.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::QualityFinding;

/// Where a project's baseline lives.
pub const BASELINE_REL_PATH: &str = ".haru/quality-baseline.json";

const BASELINE_VERSION: u32 = 1;

fn version() -> u32 {
    BASELINE_VERSION
}

/// The recorded existing debt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QualityBaseline {
    #[serde(default = "version")]
    pub version: u32,
    /// Fingerprint -> number of occurrences recorded.
    #[serde(default)]
    pub entries: BTreeMap<String, usize>,
}

impl Default for QualityBaseline {
    fn default() -> Self {
        Self {
            version: BASELINE_VERSION,
            entries: BTreeMap::new(),
        }
    }
}

impl QualityBaseline {
    /// Read the baseline for `project_dir`. A missing or unreadable file is an
    /// empty baseline: the gate treats everything as new and reports it, which
    /// is the safe direction.
    pub fn load(project_dir: &Path) -> Self {
        let path = project_dir.join(BASELINE_REL_PATH);
        match std::fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str(&text).unwrap_or_default(),
            Err(_) => Self::default(),
        }
    }

    /// Persist the baseline, creating `.haru` when needed.
    pub fn save(&self, project_dir: &Path) -> Result<(), String> {
        let path = project_dir.join(BASELINE_REL_PATH);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("could not create {}: {e}", parent.display()))?;
        }
        let text = serde_json::to_string_pretty(self)
            .map_err(|e| format!("could not encode quality baseline: {e}"))?;
        std::fs::write(&path, format!("{text}\n"))
            .map_err(|e| format!("could not write {}: {e}", path.display()))
    }

    /// Record every current finding as debt (the ratchet's `--update`).
    pub fn from_findings(findings: &[QualityFinding]) -> Self {
        let mut baseline = Self::default();
        for finding in findings {
            *baseline.entry(&finding.fingerprint()) += 1;
        }
        baseline
    }

    fn entry(&mut self, fingerprint: &str) -> &mut usize {
        self.entries.entry(fingerprint.to_string()).or_insert(0)
    }

    /// Mark findings that the baseline already knows, consuming one recorded
    /// occurrence each. Returns how many were suppressed.
    pub fn apply(&self, findings: &mut [QualityFinding]) -> usize {
        let mut remaining = self.clone();
        let mut suppressed = 0;
        for finding in findings.iter_mut() {
            if finding.baseline {
                continue;
            }
            let key = finding.fingerprint();
            let left = remaining.entry(&key);
            if *left > 0 {
                *left -= 1;
                finding.baseline = true;
                suppressed += 1;
            }
        }
        suppressed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::QualityLevel;

    fn finding(rule: &str, file: &str, message: &str) -> QualityFinding {
        QualityFinding::new(
            rule,
            QualityLevel::Strict,
            Some(file.to_string()),
            Some(1),
            message,
        )
    }

    #[test]
    fn existing_debt_is_suppressed_and_new_duplicates_are_not() {
        let mut debt = vec![
            finding("raw_color", "a.tsx", "#fff"),
            finding("raw_color", "a.tsx", "#fff"),
        ];
        let baseline = QualityBaseline {
            entries: BTreeMap::from([(finding("raw_color", "a.tsx", "#fff").fingerprint(), 1)]),
            ..Default::default()
        };
        let suppressed = baseline.apply(&mut debt);
        assert_eq!(suppressed, 1);
        assert!(debt[0].baseline);
        assert!(!debt[1].baseline, "count is consumed, not a permanent pass");
    }

    #[test]
    fn unknown_findings_stay_new() {
        let mut findings = vec![finding("raw_color", "b.tsx", "#000")];
        let baseline = QualityBaseline::from_findings(&[finding("raw_color", "a.tsx", "#fff")]);
        assert_eq!(baseline.apply(&mut findings), 0);
        assert!(!findings[0].baseline);
    }

    #[test]
    fn update_round_trips_through_the_project_file() {
        let root = super::super::tests_support::TempProject::new("baseline");
        let findings = vec![
            finding("raw_color", "a.tsx", "#fff"),
            finding("file_size", "big.rs", "900 lines"),
        ];
        let baseline = QualityBaseline::from_findings(&findings);
        baseline.save(root.path()).expect("save");

        let loaded = QualityBaseline::load(root.path());
        assert_eq!(loaded, baseline);
        assert!(root.path().join(BASELINE_REL_PATH).exists());

        // A missing file is an empty, safe baseline.
        let empty_root = super::super::tests_support::TempProject::new("baseline-empty");
        assert_eq!(
            QualityBaseline::load(empty_root.path()),
            QualityBaseline::default()
        );
    }

    #[test]
    fn corrupt_baseline_is_empty_not_a_hard_failure() {
        let root = super::super::tests_support::TempProject::new("baseline-corrupt");
        std::fs::create_dir_all(root.path().join(".haru")).expect("dir");
        std::fs::write(root.path().join(BASELINE_REL_PATH), "{not json").expect("write");
        assert_eq!(
            QualityBaseline::load(root.path()),
            QualityBaseline::default()
        );
    }
}
