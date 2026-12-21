//! Python verification for the files a run changed.
//!
//! Syntax is checked by parsing with `ast` (no bytecode is written), which is
//! fast and side-effect free. The project's own `unittest` discovery runs only
//! when the run touched a Python test file: that is the only case where the
//! test suite is part of the change. Every child is killable through the same
//! `hidden_output` transport as cargo and tsc.

use super::{DiagnosticError, DiagnosticKind, ValidationResult};

/// Interpreter names tried in order; the first one that exists is used.
const INTERPRETERS: &[&str] = &["python", "python3", "py"];

const SYNTAX_SCRIPT: &str = r#"import ast, sys
for f in sys.argv[1:]:
    try:
        ast.parse(open(f, encoding='utf-8').read(), f)
    except SyntaxError as e:
        print(f"{f}:{e.lineno}:{e.offset or 0}: {e.msg}")
        sys.exit(1)
"#;

/// Existing-candidate paths: only `.py` files, sorted and deduplicated.
pub fn python_files(files_changed: &[(String, String)]) -> Vec<String> {
    let mut out: Vec<String> = files_changed
        .iter()
        .filter(|(path, _)| path.to_ascii_lowercase().ends_with(".py"))
        .map(|(path, _)| path.clone())
        .collect();
    out.sort();
    out.dedup();
    out
}

/// Directories whose unittest discovery covers the changed test files.
pub fn test_directories(files: &[String]) -> Vec<String> {
    let mut out: Vec<String> = files
        .iter()
        .filter(|path| crate::agent::acceptance::is_test_file(path))
        .map(|path| {
            let normalized = path.replace('\\', "/");
            match normalized.rsplit_once('/') {
                Some((parent, _)) if !parent.is_empty() => parent.to_string(),
                _ => ".".to_string(),
            }
        })
        .collect();
    out.sort();
    out.dedup();
    out.truncate(2);
    out
}

fn syntax_command(interpreter: &str, dir: &str, files: &[String]) -> std::process::Command {
    let mut command = crate::proc::hidden_cmd(interpreter);
    command
        .current_dir(dir)
        .arg("-B")
        .arg("-c")
        .arg(SYNTAX_SCRIPT)
        .args(files);
    command
}

fn test_command(interpreter: &str, dir: &str, test_dir: &str) -> std::process::Command {
    let mut command = crate::proc::hidden_cmd(interpreter);
    command
        .current_dir(dir)
        .args(["-B", "-m", "unittest", "discover", "-s", test_dir]);
    command
}

async fn run_first(
    build: impl Fn(&str) -> std::process::Command,
) -> Result<std::process::Output, String> {
    let mut missing: Option<std::io::Error> = None;
    for interpreter in INTERPRETERS {
        match super::process::hidden_output(build(interpreter)).await {
            Ok(output) => return Ok(output),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => missing = Some(error),
            Err(error) => return Err(error.to_string()),
        }
    }
    Err(match missing {
        Some(error) => format!("python not found: {error}"),
        None => "python not found".to_string(),
    })
}

/// Parse `file:line:col: message` lines emitted by the syntax script.
pub fn parse_syntax_output(stdout: &str, stderr: &str, success: bool) -> ValidationResult {
    let mut result = ValidationResult::ok();
    result.success = success;
    for line in stdout.lines() {
        let mut parts = line.splitn(4, ':');
        let (Some(file), Some(line_no), Some(col)) = (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let (Ok(line_no), Ok(col)) = (line_no.trim().parse::<u32>(), col.trim().parse::<u32>())
        else {
            continue;
        };
        result.errors.push(DiagnosticError {
            kind: DiagnosticKind::Syntax,
            file: Some(file.to_string()),
            line: Some(line_no),
            col: Some(col),
            code: None,
            message: parts.next().unwrap_or("syntax error").trim().to_string(),
            source: "python".to_string(),
        });
    }
    if !success && result.errors.is_empty() {
        let tail = stderr.trim();
        result.errors.push(DiagnosticError {
            kind: DiagnosticKind::Syntax,
            file: None,
            line: None,
            col: None,
            code: None,
            message: if tail.is_empty() {
                "python syntax check failed".to_string()
            } else {
                tail.chars()
                    .rev()
                    .take(800)
                    .collect::<String>()
                    .chars()
                    .rev()
                    .collect()
            },
            source: "python".to_string(),
        });
    }
    result.raw_output = format!("{stdout}{stderr}");
    result
}

/// Parse unittest's text output into bounded test diagnostics.
pub fn parse_unittest_output(stdout: &str, stderr: &str, success: bool) -> ValidationResult {
    let mut result = ValidationResult::ok();
    result.success = success;
    let combined = format!("{stdout}{stderr}");
    if !success {
        for line in combined.lines() {
            let trimmed = line.trim_end();
            if let Some(name) = trimmed
                .strip_prefix("FAIL: ")
                .or_else(|| trimmed.strip_prefix("ERROR: "))
            {
                if result.errors.len() < 8 {
                    result.errors.push(DiagnosticError {
                        kind: DiagnosticKind::TestFailure,
                        file: None,
                        line: None,
                        col: None,
                        code: None,
                        message: name.to_string(),
                        source: "python".to_string(),
                    });
                }
            }
        }
        if result.errors.is_empty() {
            let lines: Vec<&str> = combined.lines().collect();
            let tail = lines[lines.len().saturating_sub(12)..].join("\n");
            result.errors.push(DiagnosticError {
                kind: DiagnosticKind::TestFailure,
                file: None,
                line: None,
                col: None,
                code: None,
                message: if tail.trim().is_empty() {
                    "unittest failed".to_string()
                } else {
                    tail
                },
                source: "python".to_string(),
            });
        }
    }
    result.raw_output = combined;
    result
}

/// Syntax-check every changed Python file, then run unittest discovery for
/// each changed test directory. `Err` means python could not be started at
/// all, which is distinct from a failing check.
pub async fn run_python_check_async(
    dir: &str,
    files: &[String],
) -> Result<ValidationResult, String> {
    let mut summary = ValidationResult::ok();
    let output = run_first(|interpreter| syntax_command(interpreter, dir, files)).await?;
    summary.merge(parse_syntax_output(
        &String::from_utf8_lossy(&output.stdout),
        &String::from_utf8_lossy(&output.stderr),
        output.status.success(),
    ));
    if !summary.success {
        return Ok(summary);
    }
    for test_dir in test_directories(files) {
        let output = run_first(|interpreter| test_command(interpreter, dir, &test_dir)).await?;
        summary.merge(parse_unittest_output(
            &String::from_utf8_lossy(&output.stdout),
            &String::from_utf8_lossy(&output.stderr),
            output.status.success(),
        ));
        if !summary.success {
            break;
        }
    }
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn changed(paths: &[&str]) -> Vec<(String, String)> {
        paths
            .iter()
            .map(|p| (p.to_string(), "M".to_string()))
            .collect()
    }

    #[test]
    fn only_python_paths_are_kept_sorted_and_unique() {
        let files = python_files(&changed(&["b.py", "a.ts", "a.py", "b.py"]));
        assert_eq!(files, vec!["a.py".to_string(), "b.py".to_string()]);
    }

    #[test]
    fn only_test_directories_trigger_discovery() {
        let files = vec![
            "src/service.py".to_string(),
            "tests/test_a.py".to_string(),
            "tests/helpers/test_b.py".to_string(),
            "test_root.py".to_string(),
        ];
        assert_eq!(
            test_directories(&files),
            vec![".", "tests"]
                .into_iter()
                .map(String::from)
                .collect::<Vec<_>>()
        );
        assert!(test_directories(&["src/service.py".to_string()]).is_empty());
    }

    #[test]
    fn syntax_output_maps_to_file_line_diagnostics() {
        let result = parse_syntax_output("a.py:3:10: invalid syntax\n", "", false);
        assert!(!result.success);
        assert_eq!(result.errors.len(), 1);
        assert_eq!(result.errors[0].file.as_deref(), Some("a.py"));
        assert_eq!(result.errors[0].line, Some(3));
        assert_eq!(result.errors[0].message, "invalid syntax");
    }

    #[test]
    fn a_silent_syntax_failure_still_reports() {
        let result = parse_syntax_output("", "Traceback: boom", false);
        assert_eq!(result.errors.len(), 1);
        assert!(result.errors[0].message.contains("boom"));
    }

    #[test]
    fn unittest_failures_become_bounded_diagnostics() {
        let output =
            "FAIL: test_a (tests.test_x)\nERROR: test_b (tests.test_x)\nFAILED (failures=1)\n";
        let result = parse_unittest_output("", output, false);
        assert_eq!(result.errors.len(), 2);
        assert_eq!(result.errors[0].message, "test_a (tests.test_x)");
        assert_eq!(result.errors[0].kind, DiagnosticKind::TestFailure);
    }

    #[test]
    fn passing_unittest_output_is_clean() {
        let result = parse_unittest_output("Ran 3 tests in 0.01s\n\nOK\n", "", true);
        assert!(result.success);
        assert!(result.errors.is_empty());
    }
}
