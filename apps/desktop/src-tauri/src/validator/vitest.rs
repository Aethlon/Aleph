use super::{DiagnosticError, DiagnosticKind, ValidationResult};
use crate::proc::hidden_cmd;

pub fn run_vitest(dir: &str) -> ValidationResult {
    let pkg_json = std::path::Path::new(dir).join("package.json");
    if !pkg_json.exists() {
        return ValidationResult::ok();
    }
    // A package.json alone does not mean Vitest is the runner. Without this
    // guard, a Jest-only project gets `npx vitest` (which may try to install)
    // and a false test failure. Accept a vitest config file or a declared dep.
    let has_config = [
        "vitest.config.ts",
        "vitest.config.js",
        "vitest.config.mts",
        "vite.config.ts",
    ]
    .iter()
    .any(|f| std::path::Path::new(dir).join(f).exists());
    let pkg_text = std::fs::read_to_string(&pkg_json).unwrap_or_default();
    if !has_config && !pkg_text.contains("\"vitest\"") {
        return ValidationResult::ok();
    }

    let mut cmd = hidden_cmd("npx");
    cmd.args(["vitest", "run", "--reporter=json", "--passWithNoTests"]);
    cmd.current_dir(dir);

    let output = match cmd.output() {
        Ok(out) => out,
        Err(_) => {
            // Fallback: vitest might not be installed in the project, try npm test
            let mut npm_cmd = hidden_cmd("npm");
            npm_cmd.args(["test", "--", "--watch=false"]);
            npm_cmd.current_dir(dir);
            match npm_cmd.output() {
                Ok(out) => out,
                Err(e) => {
                    return ValidationResult::from_error(
                        &format!("Failed to run JavaScript tests: {}", e),
                        "vitest",
                    )
                }
            }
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
            if line.contains("FAIL") || line.contains("AssertionError") || line.contains("Error:") {
                result.errors.push(DiagnosticError {
                    kind: DiagnosticKind::TestFailure,
                    file: None,
                    line: None,
                    col: None,
                    code: None,
                    message: line.trim().to_string(),
                    source: "vitest".to_string(),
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
                message: "JS/TS test suite failed".to_string(),
                source: "vitest".to_string(),
            });
        }
    }

    result
}
