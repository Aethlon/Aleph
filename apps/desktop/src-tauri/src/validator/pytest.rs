use super::{DiagnosticError, DiagnosticKind, ValidationResult};
use crate::proc::hidden_cmd;

pub fn run_pytest(dir: &str) -> ValidationResult {
    let pyproject = std::path::Path::new(dir).join("pyproject.toml");
    let pytest_ini = std::path::Path::new(dir).join("pytest.ini");
    // A pyproject alone often means a Python project, not a pytest project.
    // Only run when there is a pytest config or the dependency is declared.
    let pyproject_text = std::fs::read_to_string(&pyproject).unwrap_or_default();
    let has_config = pytest_ini.exists()
        || pyproject_text.contains("[tool.pytest")
        || pyproject_text.contains("\"pytest\"")
        || pyproject_text.contains("pytest =");
    if !has_config {
        return ValidationResult::ok();
    }

    let mut cmd = hidden_cmd("pytest");
    cmd.args(["-q"]);
    cmd.current_dir(dir);

    let output = match cmd.output() {
        Ok(out) => out,
        Err(e) => {
            let mut result = ValidationResult::ok();
            result.warnings.push(DiagnosticError {
                kind: DiagnosticKind::TestFailure,
                file: None,
                line: None,
                col: None,
                code: None,
                message: format!("pytest is not installed or not on PATH: {}", e),
                source: "pytest".to_string(),
            });
            return result;
        }
    };

    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    let combined = format!("{}\n{}", stdout, stderr);

    let mut result = ValidationResult::ok();
    result.raw_output = combined.clone();

    if !output.status.success() {
        // pytest exits 5 when it collects nothing. That is not a test failure;
        // the Test Explorer should not paint a red run for an empty suite.
        let no_tests = combined.contains("no tests ran") || combined.contains("collected 0 items");
        if no_tests {
            return result;
        }
        result.success = false;
        for line in combined.lines() {
            if line.contains("FAILED") || line.contains("ERROR") {
                result.errors.push(DiagnosticError {
                    kind: DiagnosticKind::TestFailure,
                    file: None,
                    line: None,
                    col: None,
                    code: None,
                    message: line.trim().to_string(),
                    source: "pytest".to_string(),
                });
            }
        }
    }

    result
}
