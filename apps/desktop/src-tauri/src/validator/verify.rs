//! Cancellable post-turn verification of the files a run changed.
//!
//! `verify_changes` used to run the blocking validators on `spawn_blocking`.
//! Dropping that future (run deadline, Stop, closing window) could not stop the
//! blocking task, so cargo, tsc and node kept running with nobody waiting for
//! them. These paths run the same commands, arguments and parsers through tokio
//! children with `kill_on_drop`, so cancellation kills the check. The blocking
//! validators stay available for synchronous callers.

use super::{cargo, js, python, tsc, ValidationResult};
use std::path::Path;

/// Verdict of the post-turn verification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verification {
    Passed,
    Skipped,
    Unavailable(String),
    Failed(String),
}

/// Check the current worktree after the model proposes a final answer.
///
/// `files_changed` is the run's `(path, status)` list; only JavaScript paths
/// that still exist on disk are parse-checked. `Unavailable` means a validator
/// that should have run could not be started, `Failed` means one ran and
/// reported errors.
pub async fn verify_changes(dir: &str, files_changed: &[(String, String)]) -> Verification {
    let has_cargo = Path::new(dir).join("Cargo.toml").exists();
    let has_ts = Path::new(dir).join("tsconfig.json").exists();
    let js_files: Vec<String> = js::syntax_candidates(files_changed)
        .into_iter()
        .filter(|file| Path::new(dir).join(file).is_file())
        .collect();
    let py_files: Vec<String> = python::python_files(files_changed)
        .into_iter()
        .filter(|file| Path::new(dir).join(file).is_file())
        .collect();
    if !has_cargo && !has_ts && js_files.is_empty() && py_files.is_empty() {
        return Verification::Skipped;
    }

    let mut summary = ValidationResult::ok();
    let mut unavailable: Vec<String> = Vec::new();
    if has_cargo {
        match cargo::run_cargo_check_async(dir).await {
            Ok(result) => summary.merge(result),
            Err(message) => unavailable.push(message),
        }
    }
    if has_ts {
        match tsc::run_tsc_async(dir).await {
            Ok(result) => summary.merge(result),
            Err(message) => unavailable.push(message),
        }
    }
    if !js_files.is_empty() {
        match js::run_node_check_async(dir, &js_files).await {
            Ok(result) => summary.merge(result),
            Err(message) => unavailable.push(message),
        }
    }
    // Python has no build step: parse the changed files and run the project's
    // own unittest discovery only when the run touched a test file.
    if !py_files.is_empty() {
        match python::run_python_check_async(dir, &py_files).await {
            Ok(result) => summary.merge(result),
            Err(message) => unavailable.push(message),
        }
    }
    verdict_from_result(summary, unavailable)
}

/// Map the merged validator output to the loop's verdict.
///
/// Unavailability only wins when every validator that did run passed: a real
/// diagnostic is a failure, not a missing check.
fn verdict_from_result(result: ValidationResult, unavailable: Vec<String>) -> Verification {
    if result.success {
        return if unavailable.is_empty() {
            Verification::Passed
        } else {
            Verification::Unavailable(unavailable.join(" "))
        };
    }

    let lines: Vec<String> = result
        .errors
        .iter()
        .take(12)
        .map(|e| {
            let loc = match (&e.file, e.line) {
                (Some(f), Some(l)) => format!("{}:{}", f, l),
                (Some(f), None) => f.clone(),
                _ => "?".to_string(),
            };
            format!("- [{}] {}: {}", e.source, loc, e.message)
        })
        .collect();
    if lines.is_empty() {
        let output = result.raw_output.trim();
        return Verification::Failed(if output.is_empty() {
            "Verification failed. The validator returned no diagnostics.".to_string()
        } else {
            format!("Verification failed.\n{}", truncate_chars(output, 4_000))
        });
    }
    Verification::Failed(format!(
        "Verification failed ({} error(s)):\n{}",
        result.errors.len(),
        lines.join("\n")
    ))
}

/// Char-boundary-safe truncation for the raw-output fallback. Mirrors the run
/// loop helper of the same name so a moved caller keeps its exact output.
fn truncate_chars(s: &str, max: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= max {
        s.to_string()
    } else {
        chars[..max].iter().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::validator::{DiagnosticError, DiagnosticKind};

    fn diagnostic(source: &str, file: Option<&str>, line: Option<u32>) -> DiagnosticError {
        DiagnosticError {
            kind: DiagnosticKind::BuildFailure,
            file: file.map(str::to_string),
            line,
            col: None,
            code: None,
            message: "mismatched types".to_string(),
            source: source.to_string(),
        }
    }

    #[test]
    fn a_passing_result_is_passed() {
        assert_eq!(
            verdict_from_result(ValidationResult::ok(), Vec::new()),
            Verification::Passed
        );
    }

    #[test]
    fn unavailability_is_not_a_failure() {
        let verdict = verdict_from_result(
            ValidationResult::ok(),
            vec!["Could not run cargo check: not found".to_string()],
        );
        assert_eq!(
            verdict,
            Verification::Unavailable("Could not run cargo check: not found".to_string())
        );
    }

    #[test]
    fn a_real_failure_outranks_unavailability() {
        let mut result = ValidationResult::ok();
        result.success = false;
        result
            .errors
            .push(diagnostic("cargo", Some("src/lib.rs"), Some(12)));
        let verdict = verdict_from_result(result, vec!["node is missing".to_string()]);
        match verdict {
            Verification::Failed(message) => {
                assert!(message.contains("1 error(s)"));
                assert!(message.contains("- [cargo] src/lib.rs:12: mismatched types"));
            }
            other => panic!("expected a failure, got {other:?}"),
        }
    }

    #[test]
    fn a_failure_without_diagnostics_falls_back_to_raw_output() {
        let mut result = ValidationResult::ok();
        result.success = false;
        result.raw_output = "linker exploded".to_string();
        assert_eq!(
            verdict_from_result(result, Vec::new()),
            Verification::Failed("Verification failed.\nlinker exploded".to_string())
        );
    }

    #[test]
    fn a_failure_without_output_says_so() {
        let mut result = ValidationResult::ok();
        result.success = false;
        assert_eq!(
            verdict_from_result(result, Vec::new()),
            Verification::Failed(
                "Verification failed. The validator returned no diagnostics.".to_string()
            )
        );
    }

    #[tokio::test]
    async fn nothing_to_check_is_skipped() {
        let dir = std::env::temp_dir().join(format!("haru-verify-empty-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let outcome = verify_changes(dir.to_str().unwrap(), &[]).await;
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(outcome, Verification::Skipped);
    }
}
