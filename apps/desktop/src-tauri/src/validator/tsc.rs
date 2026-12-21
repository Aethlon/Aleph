use super::{DiagnosticError, DiagnosticKind, ValidationResult};
use crate::proc::hidden_cmd;

/// Arguments of the type check, shared by the blocking and cancellable paths.
pub const TSC_ARGS: &[&str] = &["tsc", "--noEmit"];

/// The hidden `npx tsc` command for `project_root`.
pub fn tsc_command(project_root: &str) -> std::process::Command {
    let mut command = hidden_cmd("npx");
    command.args(TSC_ARGS).current_dir(project_root);
    command
}

/// Runs `npx tsc --noEmit` in `project_root` and parses CLI-format TypeScript
/// diagnostics into structured `DiagnosticError` objects.
///
/// TSC output format:
/// ```text
/// src/foo.ts(12,5): error TS2345: Argument of type 'string' is not ...
/// ```
pub fn run_tsc(project_root: &str) -> ValidationResult {
    match tsc_command(project_root).output() {
        Ok(output) => parse_tsc_output(&output.stdout, &output.stderr, output.status.success()),
        Err(e) => ValidationResult::from_error(&format!("Failed to spawn npx tsc: {}", e), "tsc"),
    }
}

/// Cancellable variant of [`run_tsc`]: the child is killed when the caller
/// drops the future. `Err` means the check could not run at all, which is
/// distinct from `Ok` with `success == false` (it ran and found errors).
pub async fn run_tsc_async(project_root: &str) -> Result<ValidationResult, String> {
    match super::process::hidden_output(tsc_command(project_root)).await {
        Ok(output) => Ok(parse_tsc_output(
            &output.stdout,
            &output.stderr,
            output.status.success(),
        )),
        Err(error) => Err(format!("Could not run tsc: {error}")),
    }
}

/// Parse a finished `npx tsc --noEmit` output.
pub fn parse_tsc_output(stdout: &[u8], stderr: &[u8], status_success: bool) -> ValidationResult {
    let stdout = String::from_utf8_lossy(stdout).to_string();
    let stderr = String::from_utf8_lossy(stderr).to_string();
    let raw = format!("{}{}", stdout, stderr);

    let mut errors = Vec::new();
    let mut warnings = Vec::new();

    for line in raw.lines() {
        // Match: "path/to/file.ts(line,col): error|warning TSxxxx: message"
        if let Some((location, rest)) = line.split_once("): ") {
            // `location` is like "src/foo.ts(12,5"
            let (file_part, pos_part) = match location.split_once('(') {
                Some(p) => p,
                None => continue,
            };

            let (line_n, col_n) = match pos_part.split_once(',') {
                Some((l, c)) => (l.trim().parse::<u32>().ok(), c.trim().parse::<u32>().ok()),
                None => (pos_part.trim().parse::<u32>().ok(), None),
            };

            // `rest` is like "error TS2345: Argument of ..."
            let is_error = rest.starts_with("error ");
            let is_warning = rest.starts_with("warning ");

            if !is_error && !is_warning {
                continue;
            }

            let (code, message) = match rest.splitn(3, ' ').collect::<Vec<_>>().as_slice() {
                // ["error", "TS2345:", "message"]
                [_level, code_colon, msg] => {
                    let code = code_colon.trim_end_matches(':').to_string();
                    (Some(code), msg.to_string())
                }
                _ => (None, rest.to_string()),
            };

            let kind = if message.contains("Cannot find") || message.contains("has no exported") {
                DiagnosticKind::ImportError
            } else if message.contains("Type ") || message.contains("is not assignable") {
                DiagnosticKind::TypeError
            } else {
                DiagnosticKind::Syntax
            };

            let diagnostic = DiagnosticError {
                kind,
                file: Some(file_part.trim().to_string()),
                line: line_n,
                col: col_n,
                code,
                message,
                source: "tsc".to_string(),
            };

            if is_error {
                errors.push(diagnostic);
            } else {
                warnings.push(diagnostic);
            }
        }
    }

    ValidationResult {
        success: status_success && errors.is_empty(),
        errors,
        warnings,
        raw_output: raw,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_cli_diagnostics_with_locations() {
        let raw = "src/foo.ts(12,5): error TS2345: Argument of type 'string' is not assignable\n\
                   src/bar.ts(1,1): warning TS6133: 'x' is declared but its value is never read\n";
        let result = parse_tsc_output(raw.as_bytes(), b"", false);
        assert!(!result.success);
        assert_eq!(result.errors.len(), 1);
        assert_eq!(result.errors[0].file.as_deref(), Some("src/foo.ts"));
        assert_eq!(result.errors[0].line, Some(12));
        assert_eq!(result.errors[0].col, Some(5));
        assert_eq!(result.errors[0].code.as_deref(), Some("TS2345"));
        assert_eq!(result.errors[0].kind, DiagnosticKind::TypeError);
        assert_eq!(result.warnings.len(), 1);
    }

    #[test]
    fn non_diagnostic_lines_are_ignored() {
        let result = parse_tsc_output(b"some unrelated output\n", b"", true);
        assert!(result.success);
        assert!(result.errors.is_empty());
    }
}
