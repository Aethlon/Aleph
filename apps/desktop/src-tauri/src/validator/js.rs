//! Node syntax validation for changed JavaScript files.
//!
//! A model can write a file that does not parse and still set `done:true`; the
//! hidden tests then fail for a reason the visible workspace could have told it
//! about. `node --check` is a cheap, dependency-free parse step, so the done
//! gate runs it on the JS files the session touched. TypeScript is excluded:
//! `--check` cannot parse types, and `validator::tsc` already owns that case.

use super::{DiagnosticError, DiagnosticKind, ValidationResult};
use crate::proc::hidden_cmd;

/// Arguments of the parse check, shared by the blocking and cancellable paths.
pub const NODE_CHECK_ARGS: &[&str] = &["--check"];

/// Changed files `node --check` can parse, deduplicated and sorted.
pub fn syntax_candidates(files_changed: &[(String, String)]) -> Vec<String> {
    let mut out: Vec<String> = files_changed
        .iter()
        .filter(|(path, _)| {
            let lower = path.to_ascii_lowercase();
            [".js", ".mjs", ".cjs"]
                .iter()
                .any(|extension| lower.ends_with(extension))
        })
        .map(|(path, _)| path.clone())
        .collect();
    out.sort();
    out.dedup();
    out
}

/// The hidden `node --check <file>` command for one changed file.
pub fn node_check_command(project_root: &str, file: &str) -> std::process::Command {
    let mut command = hidden_cmd("node");
    command
        .args(NODE_CHECK_ARGS)
        .arg(std::path::Path::new(project_root).join(file));
    command
}

/// Parse-check each candidate. A missing runtime is reported separately from
/// invalid source so it cannot count as a passing check or trigger a repair.
pub fn run_node_check(project_root: &str, files: &[String]) -> std::io::Result<ValidationResult> {
    let mut result = ValidationResult::ok();
    for file in files {
        if !std::path::Path::new(project_root).join(file).is_file() {
            continue;
        }
        let output = node_check_command(project_root, file).output()?;
        if output.status.success() {
            continue;
        }
        let stderr = String::from_utf8_lossy(&output.stderr).to_string();
        apply_node_check_failure(&mut result, file, &stderr);
    }
    Ok(result)
}

/// Cancellable variant of [`run_node_check`]: every child is killed when the
/// caller drops the future. `Err` means node could not run at all, which is
/// distinct from `Ok` with `success == false` (it ran and found a syntax error).
pub async fn run_node_check_async(
    project_root: &str,
    files: &[String],
) -> Result<ValidationResult, String> {
    let mut result = ValidationResult::ok();
    for file in files {
        if !std::path::Path::new(project_root).join(file).is_file() {
            continue;
        }
        let output = super::process::hidden_output(node_check_command(project_root, file))
            .await
            .map_err(|error| format!("Could not run the JavaScript syntax check: {error}"))?;
        if output.status.success() {
            continue;
        }
        let stderr = String::from_utf8_lossy(&output.stderr).to_string();
        apply_node_check_failure(&mut result, file, &stderr);
    }
    Ok(result)
}

/// Fold one failed `node --check` into `result`: a syntax diagnostic plus the
/// raw stderr, exactly as the synchronous path records it.
pub fn apply_node_check_failure(result: &mut ValidationResult, file: &str, stderr: &str) {
    let line = stderr
        .lines()
        .next()
        .and_then(|first| first.rsplit(':').next())
        .and_then(|number| number.trim().parse::<u32>().ok());
    let message = stderr
        .lines()
        .find(|line| line.contains("Error"))
        .unwrap_or("syntax error")
        .trim()
        .to_string();
    result.success = false;
    result.errors.push(DiagnosticError {
        kind: DiagnosticKind::Syntax,
        file: Some(file.to_string()),
        line,
        col: None,
        code: None,
        message,
        source: "node".to_string(),
    });
    if !result.raw_output.is_empty() {
        result.raw_output.push('\n');
    }
    result.raw_output.push_str(stderr);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_javascript_sources_are_candidates() {
        let changed = vec![
            ("src/app.mjs".to_string(), "M".to_string()),
            ("src/app.ts".to_string(), "M".to_string()),
            ("README.md".to_string(), "M".to_string()),
            ("a/b.cjs".to_string(), "M".to_string()),
            ("plain.js".to_string(), "M".to_string()),
            ("src/app.mjs".to_string(), "M".to_string()),
        ];
        assert_eq!(
            syntax_candidates(&changed),
            vec![
                "a/b.cjs".to_string(),
                "plain.js".to_string(),
                "src/app.mjs".to_string()
            ]
        );
    }

    #[test]
    fn an_empty_change_set_checks_nothing() {
        assert!(syntax_candidates(&[]).is_empty());
    }

    #[test]
    fn a_failed_parse_becomes_one_syntax_diagnostic() {
        let mut result = ValidationResult::ok();
        apply_node_check_failure(
            &mut result,
            "src/a.js",
            "/p/src/a.js:3\nSyntaxError: Unexpected token\n",
        );
        assert!(!result.success);
        assert_eq!(result.errors.len(), 1);
        assert_eq!(result.errors[0].file.as_deref(), Some("src/a.js"));
        assert_eq!(result.errors[0].line, Some(3));
        assert_eq!(result.errors[0].message, "SyntaxError: Unexpected token");
        assert!(result.raw_output.contains("Unexpected token"));
    }
}
