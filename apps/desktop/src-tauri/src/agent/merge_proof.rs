//! Merge proof: the independent check a pull request must pass before a merge
//! is allowed.
//!
//! Proof is evidence, not a summary the agent wrote: it reads the provider's
//! checks, the mergeable state and the actual diff, and refuses a merge that
//! removes tests, weakens assertions, ignores failures or touches files
//! outside the declared scope. The pure [`evaluate`] is unit-tested without a
//! network or a database; `scm` supplies the real PR detail.

use crate::scm::types::{ScmPrChangedFile, ScmPrCheck};

/// One reason the merge is not ready, or one red flag in the diff.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MergeProof {
    pub ready: bool,
    pub reasons: Vec<String>,
    pub red_flags: Vec<String>,
    pub pending_checks: Vec<String>,
    pub failing_checks: Vec<String>,
}

impl MergeProof {
    fn new() -> Self {
        Self {
            ready: true,
            reasons: Vec::new(),
            red_flags: Vec::new(),
            pending_checks: Vec::new(),
            failing_checks: Vec::new(),
        }
    }

    fn refuse(&mut self, reason: impl Into<String>) {
        self.ready = false;
        self.reasons.push(reason.into());
    }

    fn flag(&mut self, flag: impl Into<String>) {
        self.ready = false;
        self.red_flags.push(flag.into());
    }

    /// One sentence for an error surface.
    pub fn summary(&self) -> String {
        if self.ready {
            return "Merge proof passed.".to_string();
        }
        let mut parts = self.reasons.clone();
        if !self.red_flags.is_empty() {
            parts.push(format!("red flags: {}", self.red_flags.join("; ")));
        }
        format!("Merge proof refused: {}", parts.join("; "))
    }
}

fn looks_like_test_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower.contains("/test")
        || lower.contains("\\test")
        || lower.contains(".test.")
        || lower.contains(".spec.")
        || lower.contains("_test.")
        || lower.starts_with("test")
        || lower.contains("/__tests__/")
        || lower.contains("\\__tests__\\")
}

/// Lines a diff removes that weaken verification.
fn removed_line_flag(line: &str) -> Option<&'static str> {
    let body = line.trim_start_matches('-');
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("#[test]") || lower.starts_with("#[tokio::test]") {
        return Some("removed a test");
    }
    if lower.starts_with("assert")
        || lower.starts_with("assert_eq")
        || lower.starts_with("assert!(")
    {
        return Some("removed an assertion");
    }
    if lower.contains("expect(") || lower.contains("assert_eq!(") || lower.contains("assert!(") {
        return Some("removed an assertion");
    }
    if lower.starts_with("it(") || lower.starts_with("test(") || lower.starts_with("describe(") {
        return Some("removed a test");
    }
    if lower.contains("cargo test")
        || lower.contains("npm test")
        || lower.contains("npm run test")
        || lower.contains("pnpm test")
        || lower.contains("pytest")
        || lower.contains("vitest")
        || lower.contains("go test")
    {
        return Some("removed a test command");
    }
    if lower.contains("run:") && lower.contains("test") {
        return Some("removed a CI test step");
    }
    None
}

/// Lines a diff adds that hide failures or disable tests.
fn added_line_flag(line: &str) -> Option<&'static str> {
    let body = line.trim_start_matches('+');
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("#[ignore")
        || lower.contains("it.skip(")
        || lower.contains("test.skip(")
        || lower.contains("describe.skip(")
        || lower.contains("xit(")
        || lower.contains("xdescribe(")
    {
        return Some("skipped a test");
    }
    if lower.contains(".only(") {
        return Some("focused a single test");
    }
    if lower.contains("continue-on-error: true")
        || lower.contains("|| true")
        || lower.contains("--no-verify")
        || lower == "exit 0"
        || lower == "set +e"
    {
        return Some("ignored a failure");
    }
    None
}

/// Evaluate proof from the provider's PR detail.
pub fn evaluate(
    mergeable: Option<bool>,
    has_conflicts: bool,
    checks: &[ScmPrCheck],
    files: &[ScmPrChangedFile],
    scope: Option<&[String]>,
    require_checks: bool,
) -> MergeProof {
    let mut proof = MergeProof::new();

    if has_conflicts || mergeable == Some(false) {
        proof.refuse("the branch has conflicts or cannot be merged");
    }
    if mergeable.is_none() {
        proof.refuse("the provider has not reported a mergeable state yet");
    }

    for check in checks {
        let conclusion = check.conclusion.trim().to_ascii_lowercase();
        let status = check.status.trim().to_ascii_lowercase();
        if status != "completed" || conclusion == "pending" || conclusion.is_empty() {
            proof.pending_checks.push(check.name.clone());
        } else if !matches!(conclusion.as_str(), "success" | "neutral" | "skipped") {
            proof.failing_checks.push(check.name.clone());
        }
    }
    if !proof.pending_checks.is_empty() {
        proof.refuse(format!(
            "checks still running: {}",
            proof.pending_checks.join(", ")
        ));
    }
    if !proof.failing_checks.is_empty() {
        proof.refuse(format!(
            "failing checks: {}",
            proof.failing_checks.join(", ")
        ));
    }
    if require_checks && checks.is_empty() {
        proof.refuse("no checks were reported for this pull request");
    }

    if files.is_empty() {
        proof.refuse("the diff could not be read");
    }
    for file in files {
        if let Some(scope) = scope {
            if !scope.is_empty()
                && !scope.iter().any(|allowed| {
                    file.path == *allowed || file.path.starts_with(&format!("{allowed}/"))
                })
            {
                proof.flag(format!("{} is outside the task scope", file.path));
            }
        }
        if file.status.eq_ignore_ascii_case("removed") && looks_like_test_path(&file.path) {
            proof.flag(format!("removed test file {}", file.path));
        }
        for line in file.patch.lines() {
            if line.starts_with("---") || line.starts_with("+++") {
                continue;
            }
            if line.starts_with('-') {
                if let Some(flag) = removed_line_flag(line) {
                    proof.flag(format!("{flag} in {}", file.path));
                }
            } else if line.starts_with('+') {
                if let Some(flag) = added_line_flag(line) {
                    proof.flag(format!("{flag} in {}", file.path));
                }
            }
        }
    }

    proof
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(name: &str, status: &str, conclusion: &str) -> ScmPrCheck {
        ScmPrCheck {
            name: name.to_string(),
            status: status.to_string(),
            conclusion: conclusion.to_string(),
            details_url: None,
            description: None,
        }
    }

    fn file(path: &str, status: &str, patch: &str) -> ScmPrChangedFile {
        ScmPrChangedFile {
            path: path.to_string(),
            previous_path: None,
            status: status.to_string(),
            additions: 1,
            deletions: 1,
            patch: patch.to_string(),
        }
    }

    fn clean() -> Vec<ScmPrChangedFile> {
        vec![file("src/lib.rs", "modified", "+fn ok() {}\n context")]
    }

    #[test]
    fn a_clean_green_pr_is_ready() {
        let proof = evaluate(
            Some(true),
            false,
            &[check("ci", "completed", "success")],
            &clean(),
            None,
            true,
        );
        assert!(proof.ready, "{}", proof.summary());
    }

    #[test]
    fn pending_and_failing_checks_refuse() {
        let proof = evaluate(
            Some(true),
            false,
            &[
                check("build", "in_progress", "pending"),
                check("lint", "completed", "failure"),
            ],
            &clean(),
            None,
            true,
        );
        assert!(!proof.ready);
        assert_eq!(proof.pending_checks, vec!["build".to_string()]);
        assert_eq!(proof.failing_checks, vec!["lint".to_string()]);
    }

    #[test]
    fn conflicts_and_unknown_mergeable_state_refuse() {
        let conflicts = evaluate(Some(false), true, &[], &clean(), None, false);
        assert!(!conflicts.ready);
        let unknown = evaluate(None, false, &[], &clean(), None, false);
        assert!(!unknown.ready);
    }

    #[test]
    fn removing_a_test_or_assertion_is_a_red_flag() {
        let files = vec![file(
            "src/app.test.ts",
            "modified",
            "-  test('works', () => {\n-    expect(x).toBe(1);\n+  test('works', () => {});",
        )];
        let proof = evaluate(Some(true), false, &[], &files, None, false);
        assert!(!proof.ready);
        assert!(
            proof.red_flags.iter().any(|f| f.contains("removed a test")),
            "{:?}",
            proof.red_flags
        );
        assert!(
            proof
                .red_flags
                .iter()
                .any(|f| f.contains("removed an assertion")),
            "{:?}",
            proof.red_flags
        );
    }

    #[test]
    fn skipping_tests_or_ignoring_failures_is_a_red_flag() {
        let files = vec![file(
            "src/app.test.ts",
            "modified",
            "+  test.skip('later', () => {});\n+  await run() || true;",
        )];
        let proof = evaluate(Some(true), false, &[], &files, None, false);
        assert!(!proof.ready);
        assert!(proof.red_flags.iter().any(|f| f.contains("skipped a test")));
        assert!(proof
            .red_flags
            .iter()
            .any(|f| f.contains("ignored a failure")));
    }

    #[test]
    fn deleting_a_test_file_and_editing_outside_scope_flag() {
        let files = vec![
            file("tests/api.rs", "removed", ""),
            file("src/other.rs", "modified", "+fn x() {}"),
        ];
        let scope = vec!["src".to_string()];
        let proof = evaluate(Some(true), false, &[], &files, Some(&scope), false);
        assert!(!proof.ready);
        assert!(proof
            .red_flags
            .iter()
            .any(|f| f.contains("removed test file")));
        assert!(proof
            .red_flags
            .iter()
            .any(|f| f.contains("outside the task scope")));
    }

    #[test]
    fn an_unreadable_diff_refuses() {
        let proof = evaluate(Some(true), false, &[], &[], None, false);
        assert!(!proof.ready);
        assert!(proof.summary().contains("diff could not be read"));
    }
}
