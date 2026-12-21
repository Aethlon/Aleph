//! Which tests a change affects.
//!
//! Vanta is the good answer: the indexed dependency graph already knows which
//! files reach a changed file, and a reverse walk over the file adjacency gives
//! the dependents. The crate cannot open Vanta, so the host supplies that reach
//! through [`ImpactProvider`]; the walk itself is [`reverse_reach`], shared and
//! bounded here. When no provider is installed, or it resolves nothing, a
//! conservative naming-convention mapping runs instead and the report says
//! which one produced the list.
//!
//! This module selects tests; it does not execute them. The report carries the
//! selected files/modules so a caller (ARK's verification phase, the review
//! panel, a CI bridge) can decide what to run.

use std::collections::{BTreeSet, HashMap};
use std::path::Path;

use super::policy::QualityPolicy;
use super::scope::{is_high_impact, language_of, walk_source_files, Language};

/// Tests one report may name.
pub const MAX_AFFECTED_TESTS: usize = 200;
/// Files the Vanta reverse walk may collect.
pub const MAX_VANTA_FILES: usize = 2_000;
/// Hops the Vanta reverse walk follows.
pub const VANTA_MAX_DEPTH: u32 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AffectedSource {
    Vanta,
    Fallback,
    FullSuite,
    None,
}

impl AffectedSource {
    pub fn label(self) -> &'static str {
        match self {
            Self::Vanta => "vanta",
            Self::Fallback => "fallback",
            Self::FullSuite => "full_suite",
            Self::None => "none",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AffectedSelection {
    pub tests: Vec<String>,
    pub source: AffectedSource,
    /// Human-readable explanation for the report's check row.
    pub detail: String,
    pub truncated: bool,
}

/// Reverse reachability a host graph resolved for a change.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImpactReach {
    /// Project-relative files that depend on the change (the change included).
    pub files: BTreeSet<String>,
    /// The walk hit a file or depth bound.
    pub truncated: bool,
}

/// Host-side dependency reachability (Vanta today, anything graph-shaped
/// tomorrow). `None` means "no graph for this project"; the selection falls back
/// to naming conventions and says so.
pub trait ImpactProvider {
    fn dependents(&self, project_dir: &Path, changed: &[String]) -> Option<ImpactReach>;
}

/// Reverse walk over directed edges `(importer, imported)`.
///
/// Starts at `changed`, follows importers for at most `max_depth` hops, keeps at
/// most `max_files` nodes and reports whether a bound was hit. Deterministic:
/// neighbours are visited in sorted order.
pub fn reverse_reach(
    changed: &[String],
    edges: impl IntoIterator<Item = (String, String)>,
    max_files: usize,
    max_depth: u32,
) -> ImpactReach {
    let mut dependents: HashMap<String, Vec<String>> = HashMap::new();
    for (importer, imported) in edges {
        dependents.entry(imported).or_default().push(importer);
    }
    for rows in dependents.values_mut() {
        rows.sort();
        rows.dedup();
    }

    let mut reached: BTreeSet<String> = changed.iter().cloned().collect();
    let mut frontier: Vec<String> = changed.to_vec();
    let mut truncated = false;
    for _ in 0..max_depth {
        let mut next = Vec::new();
        for file in &frontier {
            let Some(rows) = dependents.get(file.as_str()) else {
                continue;
            };
            for row in rows {
                if reached.len() >= max_files {
                    truncated = true;
                    break;
                }
                if reached.insert(row.clone()) {
                    next.push(row.clone());
                }
            }
            if truncated {
                break;
            }
        }
        if truncated || next.is_empty() {
            break;
        }
        frontier = next;
    }
    ImpactReach {
        files: reached,
        truncated,
    }
}

/// Select affected tests for a resolved file set at a verification depth.
pub fn select(
    project_dir: &Path,
    files: &[String],
    depth: u8,
    policy: &QualityPolicy,
) -> AffectedSelection {
    select_with(project_dir, files, depth, policy, None)
}

/// [`select`] with a host-supplied impact graph.
pub fn select_with(
    project_dir: &Path,
    files: &[String],
    depth: u8,
    policy: &QualityPolicy,
    impact: Option<&dyn ImpactProvider>,
) -> AffectedSelection {
    if files.is_empty() {
        return AffectedSelection {
            tests: Vec::new(),
            source: AffectedSource::None,
            detail: "no files in scope".to_string(),
            truncated: false,
        };
    }

    let (all_files, _) = walk_source_files(project_dir, 10_000);
    let test_files: Vec<String> = all_files.into_iter().filter(|f| is_test_file(f)).collect();

    if depth >= 4 && policy.full_suite_on_high_impact {
        let truncated = test_files.len() > MAX_AFFECTED_TESTS;
        return AffectedSelection {
            tests: test_files.into_iter().take(MAX_AFFECTED_TESTS).collect(),
            source: AffectedSource::FullSuite,
            detail: "high-impact change: full suite selected".to_string(),
            truncated,
        };
    }

    let mut fallback_reason = "Vanta unavailable";
    if let Some(reach) = impact.and_then(|provider| provider.dependents(project_dir, files)) {
        let mut candidates: BTreeSet<String> = reach.files.clone();
        candidates.extend(files.iter().cloned());
        candidates.extend(inline_test_modules(project_dir, files));
        let tests = match_tests(&candidates, &test_files);
        if !tests.is_empty() {
            let truncated = tests.len() >= MAX_AFFECTED_TESTS || reach.truncated;
            return AffectedSelection {
                tests,
                source: AffectedSource::Vanta,
                detail: format!(
                    "vanta: {} dependent file(s) from {} changed",
                    reach.files.len(),
                    files.len()
                ),
                truncated,
            };
        }
        fallback_reason = "Vanta resolved no test files";
    }

    let tests = fallback(files, &test_files);
    AffectedSelection {
        truncated: tests.len() >= MAX_AFFECTED_TESTS,
        detail: format!("fallback: naming convention ({fallback_reason})"),
        source: AffectedSource::Fallback,
        tests,
    }
}

/// A changed Rust file with an inline test module is itself a test module.
fn inline_test_modules(project_dir: &Path, changed: &[String]) -> Vec<String> {
    changed
        .iter()
        .filter(|file| language_of(file) == Language::Rust)
        .filter(|file| {
            std::fs::read_to_string(project_dir.join(file))
                .map(|text| text.contains("#[cfg(test)]") || text.contains("#[test]"))
                .unwrap_or(false)
        })
        .cloned()
        .collect()
}

fn match_tests(candidates: &BTreeSet<String>, tests: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for test in tests {
        if candidates.contains(test) || candidates.iter().any(|c| shares_area(c, test)) {
            out.push(test.clone());
            if out.len() >= MAX_AFFECTED_TESTS {
                break;
            }
        }
    }
    out
}

fn shares_area(changed: &str, test: &str) -> bool {
    let directory = changed.rsplit_once('/').map(|(dir, _)| dir).unwrap_or("");
    let area = directory.rsplit('/').next().unwrap_or(directory);
    !area.is_empty() && test.split('/').any(|segment| segment == area)
}

fn fallback(changed: &[String], tests: &[String]) -> Vec<String> {
    let mut out: BTreeSet<String> = BTreeSet::new();
    for change in changed {
        let path = Path::new(change);
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let directory = path
            .parent()
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .unwrap_or_default();
        let high_impact = is_high_impact(change);
        for test in tests {
            if out.len() >= MAX_AFFECTED_TESTS {
                return out.into_iter().collect();
            }
            let lowered = test.to_ascii_lowercase();
            if high_impact
                || (!stem.is_empty() && lowered.contains(&stem))
                || (!directory.is_empty() && test.starts_with(&format!("{directory}/")))
            {
                out.insert(test.clone());
            }
        }
        if high_impact {
            // One high-impact file already selected everything bounded.
            break;
        }
    }
    out.into_iter().collect()
}

/// Heuristic for "this file is a test" (re-exported from [`crate::scope`]).
pub use crate::scope::is_test_file;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests_support::TempProject;

    #[test]
    fn test_file_heuristic_covers_common_layouts() {
        assert!(is_test_file("backend/tests/quality.rs"));
        assert!(is_test_file(
            "frontend/src/components/__tests__/Button.test.tsx"
        ));
        assert!(is_test_file("src/util.spec.ts"));
        assert!(is_test_file("pkg/service_test.go"));
        assert!(is_test_file("tests/test_api.py"));
        assert!(!is_test_file("src/quality/check.rs"));
        assert!(!is_test_file("docs/tests.md"));
    }

    #[test]
    fn fallback_maps_by_name_and_directory() {
        let changed = vec!["src/quality/check.rs".to_string()];
        let tests = vec![
            "src/quality/inline_tests.rs".to_string(),
            "tests/quality_gate.rs".to_string(),
            "src/unrelated/mod.rs".to_string(),
        ];
        let selected = fallback(&changed, &tests);
        assert!(selected.contains(&"src/quality/inline_tests.rs".to_string()));
        assert!(!selected.contains(&"src/unrelated/mod.rs".to_string()));
    }

    #[test]
    fn fallback_escalates_for_high_impact_files() {
        let changed = vec!["backend/src/db/schema.rs".to_string()];
        let tests = vec!["tests/a.rs".to_string(), "tests/b.rs".to_string()];
        assert_eq!(fallback(&changed, &tests).len(), 2);
    }

    #[test]
    fn selection_without_vanta_says_fallback() {
        let project = TempProject::new("affected-fallback");
        project.file("src/math.ts", "export const add = (a: number) => a + 1;\n");
        project.file("src/math.test.ts", "test('add', () => {});\n");
        let selection = select(
            project.path(),
            &["src/math.ts".to_string()],
            2,
            &QualityPolicy::default(),
        );
        assert_eq!(selection.source, AffectedSource::Fallback);
        assert!(selection.detail.contains("fallback"));
        assert_eq!(selection.tests, vec!["src/math.test.ts".to_string()]);
        assert!(!selection.truncated);
    }

    #[test]
    fn high_impact_depth_selects_the_full_suite() {
        let project = TempProject::new("affected-full");
        project.file("src/a.ts", "export const a = 1;\n");
        project.file("src/a.test.ts", "test('a', () => {});\n");
        project.file("src/b.test.ts", "test('b', () => {});\n");
        let selection = select(
            project.path(),
            &["src/a.ts".to_string()],
            4,
            &QualityPolicy::default(),
        );
        assert_eq!(selection.source, AffectedSource::FullSuite);
        assert_eq!(selection.tests.len(), 2);
    }

    #[test]
    fn empty_scope_selects_nothing() {
        let project = TempProject::new("affected-empty");
        let selection = select(project.path(), &[], 0, &QualityPolicy::default());
        assert_eq!(selection.source, AffectedSource::None);
        assert!(selection.tests.is_empty());
    }

    #[test]
    fn inline_test_modules_are_discovered() {
        let project = TempProject::new("affected-inline");
        project.file(
            "src/quality/check.rs",
            "#[cfg(test)]\nmod tests { #[test] fn t() {} }\n",
        );
        let modules = inline_test_modules(project.path(), &["src/quality/check.rs".to_string()]);
        assert_eq!(modules, vec!["src/quality/check.rs".to_string()]);
    }

    #[test]
    fn reverse_reach_follows_importers_transitively_and_is_bounded() {
        let changed = vec!["core.rs".to_string()];
        let edges = vec![
            ("mid.rs".to_string(), "core.rs".to_string()),
            ("top.rs".to_string(), "mid.rs".to_string()),
            ("unrelated.rs".to_string(), "other.rs".to_string()),
        ];
        let reach = reverse_reach(&changed, edges, 100, 3);
        assert_eq!(
            reach.files,
            BTreeSet::from([
                "core.rs".to_string(),
                "mid.rs".to_string(),
                "top.rs".to_string()
            ])
        );
        assert!(!reach.truncated);

        let bounded = reverse_reach(
            &changed,
            vec![("mid.rs".to_string(), "core.rs".to_string())],
            1,
            3,
        );
        assert!(bounded.truncated);
    }

    struct MockImpact {
        reach: Option<ImpactReach>,
    }

    impl ImpactProvider for MockImpact {
        fn dependents(&self, _project_dir: &Path, _changed: &[String]) -> Option<ImpactReach> {
            self.reach.clone()
        }
    }

    #[test]
    fn impact_provider_reach_is_used_for_selection() {
        let project = TempProject::new("affected-impact");
        project.file("src/math.ts", "export const add = (a: number) => a + 1;\n");
        project.file("src/math.test.ts", "test('add', () => {});\n");
        project.file("other/unrelated.test.ts", "test('u', () => {});\n");
        let provider = MockImpact {
            reach: Some(ImpactReach {
                files: BTreeSet::from(["src/math.test.ts".to_string()]),
                truncated: false,
            }),
        };
        let selection = select_with(
            project.path(),
            &["src/math.ts".to_string()],
            2,
            &QualityPolicy::default(),
            Some(&provider),
        );
        assert_eq!(selection.source, AffectedSource::Vanta);
        assert!(selection.detail.contains("vanta"));
        assert_eq!(selection.tests, vec!["src/math.test.ts".to_string()]);

        let empty = MockImpact { reach: None };
        let selection = select_with(
            project.path(),
            &["src/math.ts".to_string()],
            2,
            &QualityPolicy::default(),
            Some(&empty),
        );
        assert_eq!(selection.source, AffectedSource::Fallback);
        assert!(selection.detail.contains("Vanta unavailable"));
    }
}
