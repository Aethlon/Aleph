use super::{DiagnosticError, DiagnosticKind, ValidationResult};
use crate::proc::hidden_cmd;

pub fn run_cargo_test(dir: &str) -> ValidationResult {
    if !std::path::Path::new(dir).join("Cargo.toml").exists() {
        return ValidationResult::ok();
    }
    let mut cmd = hidden_cmd("cargo");
    cmd.args(["test", "--no-fail-fast"]);
    cmd.current_dir(dir);

    let output = match cmd.output() {
        Ok(out) => out,
        Err(e) => {
            return ValidationResult::from_error(
                &format!("cargo test failed to spawn: {}", e),
                "cargo_test",
            )
        }
    };

    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    let combined = format!("{}\n{}", stdout, stderr);

    let mut result = ValidationResult::ok();
    result.raw_output = combined.clone();

    if !output.status.success() {
        result.success = false;

        for line in combined.lines() {
            if line.contains("FAILED") || line.contains("panicked at") {
                result.errors.push(DiagnosticError {
                    kind: DiagnosticKind::TestFailure,
                    file: None,
                    line: None,
                    col: None,
                    code: None,
                    message: line.trim().to_string(),
                    source: "cargo_test".to_string(),
                });
            }
        }

        if result.errors.is_empty() {
            result.errors.push(DiagnosticError {
                kind: DiagnosticKind::TestFailure,
                file: None,
                line: None,
                col: None,
                code: None,
                message: "cargo test suite failed".to_string(),
                source: "cargo_test".to_string(),
            });
        }
    }

    result
}
