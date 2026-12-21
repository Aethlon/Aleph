use super::{DiagnosticError, DiagnosticKind, ValidationResult};
use crate::proc::hidden_cmd;

/// Runs `npx eslint --format=json .` in `project_root` and parses the JSON
/// report into structured `DiagnosticError` objects.
pub fn run_eslint(project_root: &str) -> ValidationResult {
    let output = hidden_cmd("npx")
        .args(["eslint", "--format=json", "."])
        .current_dir(project_root)
        .output();

    let output = match output {
        Ok(o) => o,
        Err(e) => {
            return ValidationResult::from_error(
                &format!("Failed to spawn npx eslint: {}", e),
                "eslint",
            );
        }
    };

    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    let raw = format!("{}{}", stdout, stderr);

    let mut errors = Vec::new();
    let mut warnings = Vec::new();

    // ESLint --format=json produces a top-level array of file result objects.
    let Ok(report) = serde_json::from_str::<serde_json::Value>(&stdout) else {
        // If we can't parse JSON (e.g. no config file), treat as non-fatal.
        return ValidationResult {
            success: true,
            errors: Vec::new(),
            warnings: Vec::new(),
            raw_output: raw,
        };
    };

    let file_results = match report.as_array() {
        Some(a) => a,
        None => {
            return ValidationResult {
                success: true,
                errors: Vec::new(),
                warnings: Vec::new(),
                raw_output: raw,
            };
        }
    };

    for file_result in file_results {
        let file_path = file_result
            .get("filePath")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());

        let messages = file_result
            .get("messages")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();

        for msg in messages {
            let severity = msg.get("severity").and_then(|v| v.as_u64()).unwrap_or(1);
            // 1 = warning, 2 = error
            let line_n = msg.get("line").and_then(|v| v.as_u64()).map(|n| n as u32);
            let col_n = msg.get("column").and_then(|v| v.as_u64()).map(|n| n as u32);
            let message = msg
                .get("message")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let rule_id = msg
                .get("ruleId")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());

            let diagnostic = DiagnosticError {
                kind: DiagnosticKind::Lint,
                file: file_path.clone(),
                line: line_n,
                col: col_n,
                code: rule_id,
                message,
                source: "eslint".to_string(),
            };

            if severity >= 2 {
                errors.push(diagnostic);
            } else {
                warnings.push(diagnostic);
            }
        }
    }

    ValidationResult {
        success: output.status.success() && errors.is_empty(),
        errors,
        warnings,
        raw_output: raw,
    }
}
