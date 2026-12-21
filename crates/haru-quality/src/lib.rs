//! ARK Quality Gate: baseline-aware, Vanta-aware verification of a change.
//!
//! This crate is the `haru-quality` responsibility described in
//! `docs/ARK_ARCHITECTURE.md` (decision 09) and `docs/ARK_ROADMAP.md` (W7).
//! It is free of Tauri and of host concepts: the desktop adapter in
//! `apps/desktop/src-tauri/src/quality` supplies the project's git status,
//! Vanta graph, event bus and cached LSP diagnostics through the traits below,
//! and owns the two Tauri commands.
//!
//! # The contract
//!
//! * **Existing debt never fails a task.** Findings are matched against
//!   `.haru/quality-baseline.json` by a stable fingerprint. A matched finding is
//!   reported with `baseline: true` and is never blocking, no matter how strict
//!   the level. Only a *new* strict violation fails.
//! * **Advisory checks only warn.** File/function size is advisory by design;
//!   design-token and boundary findings are strict (unless the policy says
//!   `mode = "advisory"`).
//! * **Adaptive means scope-selected.** Checks are chosen from the changed
//!   files and their impact depth (0-4), not from a fixed list, and the report
//!   level rises with that depth.
//! * **Reports come from executed checks only.** A check that did not run is
//!   `skipped`/`unavailable`/`timed_out` in `checks`; it never contributes
//!   findings that were not observed.
//!
//! # Configuration
//!
//! `.haru/quality.toml` is optional. Everything below has a safe default:
//!
//! ```toml
//! [quality]
//! mode = "hybrid"                  # strict | advisory | adaptive | hybrid
//! baseline_existing_debt = true
//! check_changed_scope = true
//! prevent_new_cycles = true
//! enforce_module_boundaries = true
//! file_lines_warning = 400
//! file_lines_review = 800
//! function_lines_warning = 80
//! incremental = true
//! full_suite_on_high_impact = true
//! command_timeout_secs = 120      # bounded validator runs
//! max_findings = 500              # report truncation
//!
//! [[quality.boundary]]            # zero rules by default
//! from = "frontend/src"
//! to = "backend/src"
//! reason = "the frontend must not import backend sources"
//! ```
//!
//! # Providers
//!
//! The crate never shells out to git, never opens Vanta, never touches the LSP
//! and never publishes to an event bus. Each of those is a small trait:
//! [`scope::ChangedFilesProvider`], [`affected::ImpactProvider`],
//! [`lsp::DiagnosticsProvider`] and [`events::QualityEventSink`]. A run without
//! providers is the old fallback behaviour: explicit scopes work, changed files
//! resolve to an empty working tree, affected tests use the naming fallback.

pub mod affected;
pub mod baseline;
pub mod boundaries;
pub mod cache;
pub mod check;
pub mod events;
mod hash;
pub mod lsp;
pub mod policy;
mod process;
pub mod scope;
pub mod size;
pub mod tokens;
pub mod validators;

#[cfg(test)]
pub(crate) mod tests_support;

use serde::{Deserialize, Serialize};

pub use baseline::QualityBaseline;
pub use cache::{content_hash, CacheKind, QualityCache};
pub use check::{run, run_with, run_with_providers, QualityOptions, QualityProviders};
pub use lsp::{DiagnosticSeverity, DiagnosticsProvider, LspDiagnostic};
pub use policy::{BoundaryRule, LoadedPolicy, QualityMode, QualityPolicy};

/// How hard a run (or one finding) is enforced.
///
/// `Adaptive` is a *selection* level: the run resolves it to `Strict` or
/// `Advisory` per check from the impact depth. A finding only ever carries
/// `Strict` or `Advisory`; `Adaptive` belongs to the report.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QualityLevel {
    Advisory,
    Strict,
    Adaptive,
}

impl QualityLevel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Advisory => "advisory",
            Self::Strict => "strict",
            Self::Adaptive => "adaptive",
        }
    }
}

/// What a run covers.
///
/// `ChangedFiles` reads the working tree through the
/// [`scope::ChangedFilesProvider`]; `Explicit` is the path list an agent
/// already knows it touched. Paths are project-relative and may use either
/// slash.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum QualityScope {
    /// Every source file in the project, bounded.
    Project,
    /// Files with a non-clean working-tree status.
    ChangedFiles,
    /// An explicit, project-relative list.
    Explicit { paths: Vec<String> },
}

impl QualityScope {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Project => "project",
            Self::ChangedFiles => "changed_files",
            Self::Explicit { .. } => "explicit",
        }
    }
}

/// One observed violation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QualityFinding {
    /// Stable rule id, e.g. `raw_color`, `cycle:...`, `validator:cargo:E0308`.
    pub rule: String,
    pub level: QualityLevel,
    pub file: Option<String>,
    pub line: Option<u32>,
    pub message: String,
    /// True when the baseline already recorded this finding: never blocking.
    pub baseline: bool,
}

impl QualityFinding {
    pub fn new(
        rule: impl Into<String>,
        level: QualityLevel,
        file: Option<String>,
        line: Option<u32>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            rule: rule.into(),
            level,
            file,
            line,
            message: message.into(),
            baseline: false,
        }
    }

    /// Stable identity used by the baseline.
    ///
    /// Deliberately not `line`: a line number moves whenever anything above it
    /// changes, and a baseline keyed on it would forget the debt on the next
    /// edit. Size findings key on the file (and the function name, which is part
    /// of the rule) so growth stays suppressed; a dependency cycle keys on the
    /// cycle itself, which is already path-sorted.
    pub fn fingerprint(&self) -> String {
        let file = self.file.as_deref().unwrap_or("");
        if self.rule.starts_with("cycle:") {
            return self.rule.clone();
        }
        if self.rule == "file_size" || self.rule.starts_with("function_size:") {
            return format!("{}:{}", self.rule, file);
        }
        format!(
            "{}:{}:{}",
            self.rule,
            file,
            normalise_message(&self.message)
        )
    }
}

fn normalise_message(message: &str) -> String {
    message.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// One check that was considered, and what happened to it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QualityCheck {
    pub name: String,
    pub status: CheckStatus,
    pub detail: Option<String>,
    pub duration_ms: u64,
}

impl QualityCheck {
    pub fn new(name: impl Into<String>, status: CheckStatus, detail: Option<String>) -> Self {
        Self {
            name: name.into(),
            status,
            detail,
            duration_ms: 0,
        }
    }

    pub fn with_duration(mut self, duration_ms: u64) -> Self {
        self.duration_ms = duration_ms;
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckStatus {
    Ran,
    Skipped,
    TimedOut,
    Failed,
    Unavailable,
}

/// The typed answer of one quality run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QualityReport {
    /// The enforcement level this run resolved to.
    pub level: QualityLevel,
    pub checks: Vec<QualityCheck>,
    pub findings: Vec<QualityFinding>,
    /// Test files/modules selected for this change, from Vanta when available.
    pub affected_tests: Vec<String>,
    pub duration_ms: u64,
    /// A bounded input or output was cut (findings, files, imports or tests).
    pub truncated: bool,
}

impl QualityReport {
    /// New strict violations: the only findings that may fail a task.
    pub fn blocking(&self) -> impl Iterator<Item = &QualityFinding> {
        self.findings
            .iter()
            .filter(|finding| finding.level == QualityLevel::Strict && !finding.baseline)
    }

    pub fn passed(&self) -> bool {
        self.blocking().next().is_none()
    }

    pub fn new_findings(&self) -> usize {
        self.findings
            .iter()
            .filter(|finding| !finding.baseline)
            .count()
    }

    pub fn baselined_findings(&self) -> usize {
        self.findings
            .iter()
            .filter(|finding| finding.baseline)
            .count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn finding(rule: &str, file: &str, line: u32, message: &str) -> QualityFinding {
        QualityFinding::new(
            rule,
            QualityLevel::Strict,
            Some(file.to_string()),
            Some(line),
            message,
        )
    }

    #[test]
    fn fingerprints_ignore_line_numbers_but_not_messages() {
        let a = finding("raw_color", "src/a.tsx", 4, "raw colour  #ff0000");
        let b = finding("raw_color", "src/a.tsx", 90, "raw colour #ff0000");
        assert_eq!(a.fingerprint(), b.fingerprint());

        let c = finding("raw_color", "src/a.tsx", 4, "raw colour #00ff00");
        assert_ne!(a.fingerprint(), c.fingerprint());
    }

    #[test]
    fn size_fingerprints_key_on_the_file_not_the_count() {
        let a = finding("file_size", "src/a.rs", 1, "file has 450 lines");
        let b = finding("file_size", "src/a.rs", 1, "file has 900 lines");
        assert_eq!(a.fingerprint(), b.fingerprint());

        let f1 = finding("function_size:parse", "src/a.rs", 10, "120 lines");
        let f2 = finding("function_size:parse", "src/a.rs", 80, "140 lines");
        assert_eq!(f1.fingerprint(), f2.fingerprint());
    }

    #[test]
    fn cycle_fingerprints_are_the_sorted_paths() {
        let a = finding("cycle:src/a.rs|src/b.rs", "src/a.rs", 1, "cycle");
        let b = finding("cycle:src/a.rs|src/b.rs", "src/b.rs", 20, "cycle");
        assert_eq!(a.fingerprint(), b.fingerprint());
    }

    #[test]
    fn blocking_ignores_baselined_and_advisory_findings() {
        let report = QualityReport {
            level: QualityLevel::Strict,
            checks: Vec::new(),
            findings: vec![
                QualityFinding {
                    baseline: true,
                    ..finding("raw_color", "a", 1, "x")
                },
                QualityFinding {
                    level: QualityLevel::Advisory,
                    ..finding("file_size", "b", 1, "y")
                },
            ],
            affected_tests: Vec::new(),
            duration_ms: 0,
            truncated: false,
        };
        assert!(report.passed());

        let report = QualityReport {
            findings: vec![finding("raw_color", "a", 1, "x")],
            ..report
        };
        assert!(!report.passed());
        assert_eq!(report.blocking().count(), 1);
    }
}
