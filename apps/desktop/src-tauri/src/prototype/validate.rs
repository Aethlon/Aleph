//! `prototype.validate`: bounded, offline checks for a component's files.
//!
//! It reuses the repository's existing JavaScript validator (`node --check`)
//! and adds grammar-level checks where the repository already has a grammar
//! (TypeScript/TSX through the `tree-sitter-typescript` dependency). HTML, CSS,
//! SVG and JSON get small structural checks with no process and no network.
//! A missing runtime is a `skipped` row, never a pass.

use serde::{Deserialize, Serialize};
use std::path::Path;

use super::{component_file, project_root};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CheckStatus {
    Pass,
    Warn,
    Fail,
    Skipped,
}

/// One typed check result.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CheckRow {
    pub check: String,
    pub status: CheckStatus,
    pub file: Option<String>,
    pub line: Option<u32>,
    pub message: String,
    pub source: String,
}

/// The validate tool's payload.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ValidateReport {
    pub component_id: String,
    /// False only when a `fail` row exists. Warnings and skips do not fail.
    pub ok: bool,
    pub checks: Vec<CheckRow>,
}

const MAX_ERROR_ROWS: usize = 20;

/// Validate every file of one component. Files are read through the same
/// containment-checked resolver the planner uses.
pub fn validate_component(project_dir: &str, component_id: &str) -> Result<ValidateReport, String> {
    let component = crate::components::read(project_dir, component_id)?;
    let root = project_root(project_dir)?;
    let mut checks = Vec::new();
    for file in &component.files {
        let path = component_file(project_dir, component_id, &file.path)?;
        let ext = path
            .extension()
            .and_then(|value| value.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let rows = match ext.as_str() {
            "html" | "htm" | "svg" => html_checks(&file.path, &file.content),
            "css" => css_checks(&file.path, &file.content),
            "ts" | "tsx" | "jsx" => ts_checks(&file.path, &file.content, &ext),
            "js" | "mjs" | "cjs" => node_checks(&root, &path, &file.path),
            "json" => json_checks(&file.path, &file.content),
            _ => vec![CheckRow {
                check: "recognised-source".to_string(),
                status: CheckStatus::Skipped,
                file: Some(file.path.clone()),
                line: None,
                message: format!("No validator for .{ext}; file was read but not checked"),
                source: "prototype".to_string(),
            }],
        };
        checks.extend(rows);
        if checks.len() >= MAX_ERROR_ROWS * 4 {
            checks.push(CheckRow {
                check: "row-budget".to_string(),
                status: CheckStatus::Warn,
                file: None,
                line: None,
                message: "Stopped after the row budget; later files were not checked".to_string(),
                source: "prototype".to_string(),
            });
            break;
        }
    }
    if checks.is_empty() {
        checks.push(CheckRow {
            check: "files".to_string(),
            status: CheckStatus::Pass,
            file: None,
            line: None,
            message: "Component has no readable source files".to_string(),
            source: "prototype".to_string(),
        });
    }
    let ok = !checks.iter().any(|row| row.status == CheckStatus::Fail);
    Ok(ValidateReport {
        component_id: component_id.to_string(),
        ok,
        checks,
    })
}

fn row(
    check: &str,
    status: CheckStatus,
    file: &str,
    line: Option<u32>,
    message: String,
    source: &str,
) -> CheckRow {
    CheckRow {
        check: check.to_string(),
        status,
        file: Some(file.to_string()),
        line,
        message,
        source: source.to_string(),
    }
}

fn node_checks(root: &Path, path: &Path, relative: &str) -> Vec<CheckRow> {
    let Ok(rel) = path.strip_prefix(root) else {
        return vec![row(
            "node-check",
            CheckStatus::Skipped,
            relative,
            None,
            "File is not inside the project".to_string(),
            "node",
        )];
    };
    let rel = rel.to_string_lossy().replace('\\', "/");
    match crate::validator::js::run_node_check(&root.to_string_lossy(), &[rel]) {
        Ok(result) if result.success => vec![row(
            "node-check",
            CheckStatus::Pass,
            relative,
            None,
            "node --check parsed the file".to_string(),
            "node",
        )],
        Ok(result) => {
            let mut rows: Vec<CheckRow> = result
                .errors
                .iter()
                .take(MAX_ERROR_ROWS)
                .map(|error| {
                    row(
                        "node-check",
                        CheckStatus::Fail,
                        relative,
                        error.line,
                        error.message.clone(),
                        "node",
                    )
                })
                .collect();
            if rows.is_empty() {
                rows.push(row(
                    "node-check",
                    CheckStatus::Fail,
                    relative,
                    None,
                    "node --check failed".to_string(),
                    "node",
                ));
            }
            rows
        }
        Err(error) => vec![row(
            "node-check",
            CheckStatus::Skipped,
            relative,
            None,
            format!("node is unavailable: {error}"),
            "node",
        )],
    }
}

fn ts_checks(file: &str, content: &str, ext: &str) -> Vec<CheckRow> {
    let language: tree_sitter::Language = if ext == "ts" {
        tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into()
    } else {
        tree_sitter_typescript::LANGUAGE_TSX.into()
    };
    let mut parser = tree_sitter::Parser::new();
    if let Err(error) = parser.set_language(&language) {
        return vec![row(
            "tree-sitter",
            CheckStatus::Skipped,
            file,
            None,
            format!("TypeScript grammar unavailable: {error}"),
            "tree-sitter",
        )];
    }
    let Some(tree) = parser.parse(content, None) else {
        return vec![row(
            "tree-sitter",
            CheckStatus::Skipped,
            file,
            None,
            "Parser returned no tree".to_string(),
            "tree-sitter",
        )];
    };
    let mut errors = Vec::new();
    collect_errors(tree.root_node(), &mut errors, MAX_ERROR_ROWS);
    if errors.is_empty() {
        vec![row(
            "tree-sitter",
            CheckStatus::Pass,
            file,
            None,
            "TypeScript/TSX parsed without error nodes".to_string(),
            "tree-sitter",
        )]
    } else {
        errors
            .into_iter()
            .map(|(line, kind)| {
                row(
                    "tree-sitter",
                    CheckStatus::Fail,
                    file,
                    Some(line),
                    format!("Syntax error near {kind}"),
                    "tree-sitter",
                )
            })
            .collect()
    }
}

fn collect_errors(node: tree_sitter::Node, out: &mut Vec<(u32, String)>, limit: usize) {
    if out.len() >= limit {
        return;
    }
    if node.is_error() || node.is_missing() {
        out.push((
            (node.start_position().row + 1) as u32,
            node.kind().to_string(),
        ));
        return;
    }
    if !node.has_error() {
        return;
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect_errors(child, out, limit);
        if out.len() >= limit {
            return;
        }
    }
}

fn json_checks(file: &str, content: &str) -> Vec<CheckRow> {
    match serde_json::from_str::<serde_json::Value>(content) {
        Ok(_) => vec![row(
            "json",
            CheckStatus::Pass,
            file,
            None,
            "JSON parsed".to_string(),
            "serde_json",
        )],
        Err(error) => vec![row(
            "json",
            CheckStatus::Fail,
            file,
            Some(error.line() as u32),
            error.to_string(),
            "serde_json",
        )],
    }
}

fn css_checks(file: &str, content: &str) -> Vec<CheckRow> {
    let bytes = content.as_bytes();
    let mut rows = Vec::new();
    let mut braces = 0i32;
    let mut parens = 0i32;
    let mut quote: Option<u8> = None;
    let mut index = 0;
    while index < bytes.len() {
        let byte = bytes[index];
        if let Some(q) = quote {
            if byte == b'\\' {
                index += 2;
                continue;
            }
            if byte == q {
                quote = None;
            }
            index += 1;
            continue;
        }
        match byte {
            b'"' | b'\'' => quote = Some(byte),
            b'/' if bytes.get(index + 1) == Some(&b'*') => {
                index += 2;
                while index + 1 < bytes.len() && !(bytes[index] == b'*' && bytes[index + 1] == b'/')
                {
                    index += 1;
                }
                index += 1;
            }
            b'{' => braces += 1,
            b'}' => braces -= 1,
            b'(' => parens += 1,
            b')' => parens -= 1,
            _ => {}
        }
        if braces < 0 || parens < 0 {
            rows.push(row(
                "css-structure",
                CheckStatus::Fail,
                file,
                Some(line_of(content, index)),
                "Unbalanced closing brace or parenthesis".to_string(),
                "prototype",
            ));
            return rows;
        }
        index += 1;
    }
    if braces != 0 {
        rows.push(row(
            "css-structure",
            CheckStatus::Fail,
            file,
            None,
            format!("{braces} unclosed '{{'"),
            "prototype",
        ));
    }
    if parens != 0 {
        rows.push(row(
            "css-structure",
            CheckStatus::Fail,
            file,
            None,
            format!("{parens} unclosed '('"),
            "prototype",
        ));
    }
    if quote.is_some() {
        rows.push(row(
            "css-structure",
            CheckStatus::Fail,
            file,
            None,
            "Unterminated string".to_string(),
            "prototype",
        ));
    }
    if rows.is_empty() {
        rows.push(row(
            "css-structure",
            CheckStatus::Pass,
            file,
            None,
            "Braces, parentheses and strings are balanced".to_string(),
            "prototype",
        ));
    }
    rows
}

fn html_checks(file: &str, content: &str) -> Vec<CheckRow> {
    const VOID: &[&str] = &[
        "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param",
        "source", "track", "wbr",
    ];
    let lower = content.to_ascii_lowercase();
    let bytes = content.as_bytes();
    let mut stack: Vec<(String, u32)> = Vec::new();
    let mut rows = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] != b'<' {
            index += 1;
            continue;
        }
        if content[index..].starts_with("<!--") {
            match content[index..].find("-->") {
                Some(offset) => {
                    index += offset + 3;
                    continue;
                }
                None => {
                    rows.push(row(
                        "html-structure",
                        CheckStatus::Fail,
                        file,
                        Some(line_of(content, index)),
                        "Unterminated comment".to_string(),
                        "prototype",
                    ));
                    break;
                }
            }
        }
        let mut cursor = index + 1;
        let closing = bytes.get(cursor) == Some(&b'/');
        if closing {
            cursor += 1;
        }
        let name_start = cursor;
        while cursor < bytes.len()
            && (bytes[cursor].is_ascii_alphanumeric() || bytes[cursor] == b'-')
        {
            cursor += 1;
        }
        let name = content[name_start..cursor].to_ascii_lowercase();
        let Some(tag_end) = content[cursor..].find('>').map(|offset| cursor + offset) else {
            rows.push(row(
                "html-structure",
                CheckStatus::Fail,
                file,
                Some(line_of(content, index)),
                "Unterminated tag".to_string(),
                "prototype",
            ));
            break;
        };
        if name.is_empty()
            || content[index..].starts_with("<!")
            || content[index..].starts_with("<?")
        {
            index = tag_end + 1;
            continue;
        }
        let self_closing = content[index..tag_end].trim_end().ends_with('/');
        let line = line_of(content, index);
        if closing {
            match stack.pop() {
                Some((open, _open_line)) if open == name => {}
                Some((open, open_line)) => {
                    rows.push(row(
                        "html-structure",
                        CheckStatus::Fail,
                        file,
                        Some(line),
                        format!("</{name}> closes <{open}> opened at line {open_line}"),
                        "prototype",
                    ));
                    stack.push((open, open_line));
                }
                None => rows.push(row(
                    "html-structure",
                    CheckStatus::Fail,
                    file,
                    Some(line),
                    format!("</{name}> has no opening tag"),
                    "prototype",
                )),
            }
        } else if !self_closing && !VOID.contains(&name.as_str()) {
            stack.push((name.clone(), line));
        }
        index = tag_end + 1;
        // Raw text elements: their contents are not markup. Jump to the close.
        if !closing && (name == "script" || name == "style") && !self_closing {
            let close = format!("</{name}");
            if let Some(offset) = lower[index..].find(&close) {
                index += offset;
            }
        }
    }
    for (open, line) in stack {
        rows.push(row(
            "html-structure",
            CheckStatus::Fail,
            file,
            Some(line),
            format!("<{open}> is never closed"),
            "prototype",
        ));
    }
    if rows.is_empty() {
        rows.push(row(
            "html-structure",
            CheckStatus::Pass,
            file,
            None,
            "Tags are balanced".to_string(),
            "prototype",
        ));
    }
    rows.truncate(MAX_ERROR_ROWS);
    rows
}

fn line_of(content: &str, position: usize) -> u32 {
    content[..position.min(content.len())]
        .bytes()
        .filter(|byte| *byte == b'\n')
        .count() as u32
        + 1
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prototype::test_support::{temp_project, write_component};

    #[test]
    fn validates_html_css_tsx_and_json() {
        let root = temp_project("validate");
        write_component(
            &root,
            "card",
            &[
                ("index.html", "<div class=\"card\"><span>ok</span></div>"),
                ("styles.css", ".card { padding: 8px; }"),
                (
                    "Card.tsx",
                    "export function Card() { return <div>ok</div>; }",
                ),
                ("data.json", "{\"ok\": true}"),
            ],
        );
        let dir = root.to_string_lossy().to_string();
        let report = validate_component(&dir, "card").unwrap();
        assert!(report.ok, "{:?}", report.checks);
        assert!(report
            .checks
            .iter()
            .any(|row| row.check == "tree-sitter" && row.status == CheckStatus::Pass));
        assert!(report
            .checks
            .iter()
            .any(|row| row.check == "css-structure" && row.status == CheckStatus::Pass));
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn broken_sources_produce_typed_failures() {
        let root = temp_project("validate-bad");
        write_component(
            &root,
            "bad",
            &[
                ("index.html", "<div><span></div>"),
                ("styles.css", ".x { padding: 1px;"),
                ("Bad.tsx", "export function Bad( { return <div>; }"),
                ("bad.json", "{\"x\": }"),
            ],
        );
        let dir = root.to_string_lossy().to_string();
        let report = validate_component(&dir, "bad").unwrap();
        assert!(!report.ok);
        for check in ["html-structure", "css-structure", "tree-sitter", "json"] {
            assert!(
                report
                    .checks
                    .iter()
                    .any(|row| row.check == check && row.status == CheckStatus::Fail),
                "missing a failure for {check}: {:?}",
                report.checks
            );
        }
        std::fs::remove_dir_all(&root).ok();
    }
}
