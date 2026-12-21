//! File and function size, against the policy's advisory thresholds.
//!
//! Size is a smell, not a failure: every finding here is
//! [`QualityLevel::Advisory`] and can never fail a task. It still goes through
//! the baseline, so a legacy 1,200-line file is recorded once and stops being
//! re-reported on every run.

use std::path::Path;

use super::policy::QualityPolicy;
use super::{QualityFinding, QualityLevel};

/// Bytes one file may contribute to the scan.
pub const MAX_SCAN_BYTES: usize = 2 * 1024 * 1024;
/// Functions reported per file.
const MAX_FUNCTIONS_PER_FILE: usize = 100;

/// Check one file's length and the length of the functions it declares.
pub fn check_file(
    project_dir: &Path,
    relative: &str,
    policy: &QualityPolicy,
) -> Vec<QualityFinding> {
    let path = project_dir.join(relative);
    let Some(content) = read_text(&path) else {
        return Vec::new();
    };
    check_text(relative, &content, policy)
}

/// [`check_file`] for content the caller already read (the cache hashes it).
pub fn check_text(relative: &str, content: &str, policy: &QualityPolicy) -> Vec<QualityFinding> {
    let mut findings = Vec::new();

    let lines = content.lines().count();
    if lines > policy.file_lines_warning {
        let review = lines > policy.file_lines_review;
        findings.push(QualityFinding::new(
            "file_size",
            QualityLevel::Advisory,
            Some(relative.to_string()),
            Some(policy.file_lines_warning as u32),
            if review {
                format!(
                    "file has {lines} lines (review threshold {}; warning threshold {})",
                    policy.file_lines_review, policy.file_lines_warning
                )
            } else {
                format!(
                    "file has {lines} lines (warning threshold {})",
                    policy.file_lines_warning
                )
            },
        ));
    }

    for span in function_spans(relative, content) {
        if span.lines < policy.function_lines_warning {
            continue;
        }
        findings.push(QualityFinding::new(
            format!("function_size:{}", span.name),
            QualityLevel::Advisory,
            Some(relative.to_string()),
            Some(span.start_line),
            format!(
                "function `{}` has {} lines (warning threshold {})",
                span.name, span.lines, policy.function_lines_warning
            ),
        ));
        if findings.len() >= MAX_FUNCTIONS_PER_FILE {
            break;
        }
    }

    findings
}

/// Read a text file, bounded by [`MAX_SCAN_BYTES`] and refusing binaries.
pub fn read_text(path: &Path) -> Option<String> {
    let metadata = std::fs::metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() as usize > MAX_SCAN_BYTES {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    if bytes.contains(&0) {
        return None;
    }
    Some(String::from_utf8_lossy(&bytes).to_string())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FunctionSpan {
    pub name: String,
    /// 1-based line of the declaration.
    pub start_line: u32,
    pub lines: usize,
}

/// Function spans for Rust and TS/JS files. Brace counting on comment- and
/// string-stripped lines; anything it cannot follow is dropped, never guessed.
pub fn function_spans(relative: &str, content: &str) -> Vec<FunctionSpan> {
    let extension = Path::new(relative)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match extension.as_str() {
        "rs" => spans_with(content, rust_declaration),
        "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" => spans_with(content, script_declaration),
        _ => Vec::new(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Declaration {
    name: String,
}

fn spans_with(content: &str, detect: fn(&str) -> Option<Declaration>) -> Vec<FunctionSpan> {
    let lines: Vec<&str> = content.lines().collect();
    let mut spans = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let Some(declaration) = detect(lines[i]) else {
            i += 1;
            continue;
        };
        // Find the opening brace, allowing a signature to wrap a few lines.
        let mut open_line = None;
        for look in i..(i + 6).min(lines.len()) {
            if lines[look].contains('{') {
                open_line = Some(look);
                break;
            }
            if lines[look].trim_end().ends_with(';') {
                break;
            }
        }
        let Some(open_line) = open_line else {
            i += 1;
            continue;
        };
        let mut depth = 0i64;
        let mut end_line = None;
        'scan: for (offset, line) in lines[open_line..].iter().enumerate() {
            let stripped = strip_for_braces(line);
            for ch in stripped.chars() {
                match ch {
                    '{' => depth += 1,
                    '}' => {
                        depth -= 1;
                        if depth <= 0 {
                            end_line = Some(open_line + offset);
                            break 'scan;
                        }
                    }
                    _ => {}
                }
            }
        }
        if let Some(end_line) = end_line {
            let count = end_line - i + 1;
            spans.push(FunctionSpan {
                name: declaration.name,
                start_line: (i + 1) as u32,
                lines: count,
            });
            i = end_line + 1;
        } else {
            i += 1;
        }
    }
    spans.truncate(MAX_FUNCTIONS_PER_FILE);
    spans
}

fn rust_declaration(line: &str) -> Option<Declaration> {
    let trimmed = line.trim_start();
    if trimmed.starts_with("//") || trimmed.starts_with("/*") {
        return None;
    }
    let position = trimmed.find("fn ")?;
    let before = &trimmed[..position];
    // Keep only `fn` at a word boundary (not `my_fn`).
    if !before
        .chars()
        .last()
        .map(|c| c.is_whitespace())
        .unwrap_or(true)
    {
        return None;
    }
    let rest = &trimmed[position + 3..];
    let name: String = rest
        .chars()
        .take_while(|c| c.is_alphanumeric() || *c == '_')
        .collect();
    if name.is_empty() {
        return None;
    }
    Some(Declaration { name })
}

fn script_declaration(line: &str) -> Option<Declaration> {
    let trimmed = line.trim_start();
    if trimmed.starts_with("//") || trimmed.starts_with("/*") || trimmed.starts_with('*') {
        return None;
    }
    if let Some(position) = trimmed.find("function ") {
        let rest = &trimmed[position + 9..];
        let name: String = rest
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '$')
            .collect();
        if !name.is_empty() {
            return Some(Declaration { name });
        }
    }
    // const name = (...) => { / const name = async (...) => {
    if trimmed.contains("=>") && trimmed.contains('{') {
        let lower = trimmed.to_ascii_lowercase();
        if let Some(eq) = lower.find('=') {
            let head = trimmed[..eq].trim_end();
            let name: String = head
                .chars()
                .rev()
                .take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '$')
                .collect::<String>()
                .chars()
                .rev()
                .collect();
            if !name.is_empty() {
                return Some(Declaration { name });
            }
        }
    }
    None
}

/// Remove comments and string/char literals so braces inside them do not count.
fn strip_for_braces(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars().peekable();
    let mut in_block_comment = false;
    while let Some(ch) = chars.next() {
        if in_block_comment {
            if ch == '*' && chars.peek() == Some(&'/') {
                chars.next();
                in_block_comment = false;
            }
            continue;
        }
        match ch {
            '/' if chars.peek() == Some(&'/') => break,
            '/' if chars.peek() == Some(&'*') => {
                chars.next();
                in_block_comment = true;
            }
            '"' | '\'' | '`' => {
                let quote = ch;
                let mut escaped = false;
                while let Some(inner) = chars.next() {
                    if escaped {
                        escaped = false;
                    } else if inner == '\\' {
                        escaped = true;
                    } else if inner == quote {
                        break;
                    }
                }
            }
            _ => out.push(ch),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests_support::TempProject;

    #[test]
    fn a_large_file_is_an_advisory_finding() {
        let project = TempProject::new("size-file");
        let body = "let x = 1;\n".repeat(450);
        project.file("src/big.rs", &format!("fn big() {{\n{body}}}\n"));
        let policy = QualityPolicy {
            file_lines_warning: 400,
            file_lines_review: 800,
            ..QualityPolicy::default()
        };
        let findings = check_file(project.path(), "src/big.rs", &policy);
        let file: Vec<_> = findings.iter().filter(|f| f.rule == "file_size").collect();
        assert_eq!(file.len(), 1);
        assert_eq!(file[0].level, QualityLevel::Advisory);
        assert!(file[0].message.contains("452"));
    }

    #[test]
    fn a_long_function_is_named_in_its_rule() {
        let project = TempProject::new("size-fn");
        let body = "let x = 1;\n".repeat(100);
        project.file("src/a.rs", &format!("fn parse() {{\n{body}}}\n"));
        let policy = QualityPolicy {
            function_lines_warning: 80,
            ..QualityPolicy::default()
        };
        let findings = check_file(project.path(), "src/a.rs", &policy);
        assert!(
            findings
                .iter()
                .any(|f| f.rule == "function_size:parse" && f.level == QualityLevel::Advisory),
            "{findings:#?}"
        );
    }

    #[test]
    fn braces_in_strings_and_comments_do_not_end_a_function() {
        let source = r#"
fn tricky() {
    let text = "} not the end {";
    // } neither is this
    if text.len() > 1 {
        println!("still here");
    }
}
fn after() {}
"#;
        let spans = function_spans("src/a.rs", source);
        assert_eq!(spans.len(), 2, "{spans:#?}");
        assert_eq!(spans[0].name, "tricky");
        assert_eq!(spans[0].lines, 7);
        assert_eq!(spans[1].name, "after");
    }

    #[test]
    fn typescript_arrows_are_spans_too() {
        let source = r#"
const handler = async (event: Event) => {
    if (event) {
        return 1;
    }
    return 2;
};
function named() {
    return 3;
}
"#;
        let spans = function_spans("src/a.ts", source);
        assert!(spans.iter().any(|s| s.name == "handler"), "{spans:#?}");
        assert!(spans.iter().any(|s| s.name == "named"), "{spans:#?}");
    }

    #[test]
    fn a_small_file_has_no_size_findings() {
        let project = TempProject::new("size-small");
        project.file("src/small.rs", "fn small() {}\n");
        assert!(check_file(project.path(), "src/small.rs", &QualityPolicy::default()).is_empty());
    }
}
