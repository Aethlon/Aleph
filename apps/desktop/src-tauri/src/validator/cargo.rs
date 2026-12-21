use super::{DiagnosticError, DiagnosticKind, ValidationResult};
use crate::proc::hidden_cmd;

/// Arguments of the structured check, shared by the blocking and cancellable
/// paths.
pub const CARGO_CHECK_ARGS: &[&str] = &["check", "--message-format=json"];

/// The hidden `cargo check` command for `project_root`.
pub fn cargo_check_command(project_root: &str) -> std::process::Command {
    let mut command = hidden_cmd("cargo");
    command.args(CARGO_CHECK_ARGS).current_dir(project_root);
    command
}

/// Runs `cargo check --message-format=json` in `project_root` and parses
/// the JSON diagnostic stream into structured `DiagnosticError` objects.
pub fn run_cargo_check(project_root: &str) -> ValidationResult {
    match cargo_check_command(project_root).output() {
        Ok(output) => parse_cargo_output(&output.stdout, &output.stderr, output.status.success()),
        Err(e) => ValidationResult::from_error(&format!("Failed to spawn cargo: {}", e), "cargo"),
    }
}

/// Cancellable variant of [`run_cargo_check`]: the child is killed when the
/// caller drops the future. `Err` means the check could not run at all, which
/// is distinct from `Ok` with `success == false` (it ran and found errors).
pub async fn run_cargo_check_async(project_root: &str) -> Result<ValidationResult, String> {
    match super::process::hidden_output(cargo_check_command(project_root)).await {
        Ok(output) => Ok(parse_cargo_output(
            &output.stdout,
            &output.stderr,
            output.status.success(),
        )),
        Err(error) => Err(format!("Could not run cargo check: {error}")),
    }
}

/// Parse a finished `cargo check --message-format=json` output.
pub fn parse_cargo_output(stdout: &[u8], stderr: &[u8], status_success: bool) -> ValidationResult {
    let stdout = String::from_utf8_lossy(stdout).to_string();
    let stderr = String::from_utf8_lossy(stderr).to_string();
    let raw_output = format!("{}{}", stdout, stderr);

    let mut errors = Vec::new();
    let mut warnings = Vec::new();

    for line in stdout.lines() {
        let Ok(json) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };

        // Only process compiler-message events.
        if json.get("reason").and_then(|v| v.as_str()) != Some("compiler-message") {
            continue;
        }

        let msg = match json.get("message") {
            Some(m) => m,
            None => continue,
        };

        let level = msg.get("level").and_then(|v| v.as_str()).unwrap_or("error");
        let message_text = msg
            .get("message")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let code_str = msg
            .pointer("/code/code")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());

        // Extract primary span for location.
        let spans = msg
            .get("spans")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        let primary_span = spans.iter().find(|s| {
            s.get("is_primary")
                .and_then(|v| v.as_bool())
                .unwrap_or(false)
        });

        let (file, line, col) = primary_span
            .map(|s| {
                let f = s
                    .get("file_name")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string());
                let l = s
                    .get("line_start")
                    .and_then(|v| v.as_u64())
                    .map(|n| n as u32);
                let c = s
                    .get("column_start")
                    .and_then(|v| v.as_u64())
                    .map(|n| n as u32);
                (f, l, c)
            })
            .unwrap_or((None, None, None));

        let kind = if message_text.contains("cannot find") || message_text.contains("unresolved") {
            DiagnosticKind::MissingSymbol
        } else if message_text.contains("mismatched types") || message_text.contains("expected") {
            DiagnosticKind::TypeError
        } else {
            DiagnosticKind::BuildFailure
        };

        let diagnostic = DiagnosticError {
            kind,
            file,
            line,
            col,
            code: code_str,
            message: message_text,
            source: "cargo".to_string(),
        };

        if level == "warning" {
            warnings.push(diagnostic);
        } else {
            errors.push(diagnostic);
        }
    }

    ValidationResult {
        success: status_success && errors.is_empty(),
        errors,
        warnings,
        raw_output,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_compiler_messages_into_errors_and_warnings() {
        let stdout = [
            r#"{"reason":"compiler-message","message":{"level":"error","message":"cannot find value `x` in this scope","code":{"code":"E0425"},"spans":[{"is_primary":true,"file_name":"src/main.rs","line_start":3,"column_start":5}]}}"#,
            r#"{"reason":"compiler-message","message":{"level":"warning","message":"unused variable: `y`","code":null,"spans":[]}}"#,
            r#"{"reason":"build-finished","success":false}"#,
        ]
        .join("\n");

        let result = parse_cargo_output(stdout.as_bytes(), b"", false);
        assert!(!result.success);
        assert_eq!(result.errors.len(), 1);
        assert_eq!(result.errors[0].kind, DiagnosticKind::MissingSymbol);
        assert_eq!(result.errors[0].file.as_deref(), Some("src/main.rs"));
        assert_eq!(result.errors[0].line, Some(3));
        assert_eq!(result.errors[0].col, Some(5));
        assert_eq!(result.errors[0].code.as_deref(), Some("E0425"));
        assert_eq!(result.warnings.len(), 1);
    }

    #[test]
    fn a_clean_stdout_is_success() {
        let result = parse_cargo_output(b"", b"", true);
        assert!(result.success);
        assert!(result.errors.is_empty());
        assert!(result.warnings.is_empty());
    }
}
