//! Static scaling screening and growth classification.
//!
//! A passing test suite cannot show that work per item stays bounded. This
//! module finds the cheap, structural warning signs (a scan or I/O call inside
//! a loop, a nested loop) and classifies measured operation counts by the
//! exponent they imply. It is advisory evidence: a suspect is a reason to
//! measure, never proof of a defect, and it is never a wall-clock test.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SuspectKind {
    NestedLoop,
    QueryInLoop,
    FsInLoop,
    SortInLoop,
    ConcatInLoop,
}

impl SuspectKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NestedLoop => "nested_loop",
            Self::QueryInLoop => "query_in_loop",
            Self::FsInLoop => "fs_in_loop",
            Self::SortInLoop => "sort_in_loop",
            Self::ConcatInLoop => "concat_in_loop",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Suspect {
    pub path: String,
    pub line: usize,
    pub kind: SuspectKind,
}

/// One file's worth of static suspects, deduplicated per line and kind.
pub fn scan_source(path: &str, source: &str) -> Vec<Suspect> {
    let python = path.to_ascii_lowercase().ends_with(".py");
    let mut out: Vec<Suspect> = Vec::new();
    // Python frames are (indent, is_loop); brace frames are (depth, is_loop).
    let mut frames: Vec<(usize, bool)> = Vec::new();
    let mut depth = 0usize;
    for (index, raw) in source.lines().enumerate() {
        if out.len() >= 20 {
            break;
        }
        let line = index + 1;
        let trimmed = raw.trim();
        if trimmed.is_empty()
            || trimmed.starts_with('#')
            || trimmed.starts_with("//")
            || trimmed.starts_with("/*")
            || trimmed.starts_with('*')
        {
            continue;
        }
        let is_loop = starts_with_loop(trimmed);
        let in_loop = if python {
            let indent = raw.len() - raw.trim_start().len();
            while frames.last().is_some_and(|(at, _)| *at >= indent) {
                frames.pop();
            }
            let inside = frames.iter().any(|(_, is_loop)| *is_loop);
            frames.push((indent, is_loop));
            inside
        } else {
            // Braces on this line close frames opened at this depth.
            let leading_close = trimmed.chars().take_while(|c| *c == '}').count();
            depth = depth.saturating_sub(leading_close);
            while frames.last().is_some_and(|(at, _)| *at > depth) {
                frames.pop();
            }
            let inside = frames.iter().any(|(_, is_loop)| *is_loop);
            let opens = raw.matches('{').count();
            let closes = raw.matches('}').count().saturating_sub(leading_close);
            if is_loop {
                frames.push((depth + 1, true));
            }
            depth = depth.saturating_add(opens).saturating_sub(closes);
            inside
        };
        if is_loop && in_loop {
            push(&mut out, path, line, SuspectKind::NestedLoop);
        }
        if in_loop {
            let lower = trimmed.to_ascii_lowercase();
            if is_query(&lower) {
                push(&mut out, path, line, SuspectKind::QueryInLoop);
            }
            if is_fs(&lower) {
                push(&mut out, path, line, SuspectKind::FsInLoop);
            }
            if lower.contains("sorted(") || lower.contains(".sort(") || lower.contains("sort(") {
                push(&mut out, path, line, SuspectKind::SortInLoop);
            }
            if is_concat(trimmed) {
                push(&mut out, path, line, SuspectKind::ConcatInLoop);
            }
        }
    }
    out
}

fn starts_with_loop(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    ["for ", "while ", "async for ", "for(", "while("]
        .iter()
        .any(|prefix| lower.starts_with(prefix))
        || lower.contains(".foreach(")
}

fn is_query(lower: &str) -> bool {
    [
        ".execute(",
        ".executemany(",
        ".fetchone(",
        ".fetchall(",
        "cursor(",
        "select ",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

fn is_fs(lower: &str) -> bool {
    [
        "open(",
        "read_text(",
        "read_bytes(",
        "glob(",
        "walk(",
        "listdir(",
        "readfile",
        "readdir",
        "fs.",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

fn is_concat(line: &str) -> bool {
    if !line.contains("+=") {
        return false;
    }
    ["\"", "'", "str(", "f\""]
        .iter()
        .any(|needle| line.contains(needle))
}

fn push(out: &mut Vec<Suspect>, path: &str, line: usize, kind: SuspectKind) {
    if !out.iter().any(|s| s.line == line && s.kind == kind) {
        out.push(Suspect {
            path: path.to_string(),
            line,
            kind,
        });
    }
}

const MAX_FILE_BYTES: u64 = 512 * 1024;
const MAX_FILES: usize = 20;

/// Scan existing, supported source files under `root`, bounded in count and
/// size so a huge working tree cannot stall the loop.
pub fn scan_files(root: &str, paths: &[String], max_files: usize) -> Vec<Suspect> {
    let max_files = max_files.min(MAX_FILES).max(1);
    let mut out = Vec::new();
    let mut scanned = 0usize;
    for path in paths {
        if scanned >= max_files || out.len() >= 40 {
            break;
        }
        let lower = path.to_ascii_lowercase();
        if ![".py", ".rs", ".ts", ".tsx", ".js", ".jsx", ".go"]
            .iter()
            .any(|extension| lower.ends_with(extension))
        {
            continue;
        }
        let full = std::path::Path::new(root).join(path);
        let Ok(metadata) = std::fs::metadata(&full) else {
            continue;
        };
        if !metadata.is_file() || metadata.len() > MAX_FILE_BYTES {
            continue;
        }
        let Ok(source) = std::fs::read_to_string(&full) else {
            continue;
        };
        scanned += 1;
        out.extend(scan_source(path, &source));
    }
    out
}

/// How measured work grows with input size.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Growth {
    Constant,
    Linear,
    LogLinear,
    Quadratic,
    SuperQuadratic,
    Unknown,
}

impl Growth {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Constant => "constant",
            Self::Linear => "linear",
            Self::LogLinear => "log_linear",
            Self::Quadratic => "quadratic",
            Self::SuperQuadratic => "super_quadratic",
            Self::Unknown => "unknown",
        }
    }

    /// Whether the implied exponent makes a repeated full scan plausible.
    pub fn is_superlinear(self) -> bool {
        matches!(self, Self::Quadratic | Self::SuperQuadratic)
    }
}

/// Classify an operation count measured at two input sizes. The exponent is
/// `ln(large/small) / ln(size_ratio)`; thresholds are deliberately forgiving
/// because operation counts include constant overhead.
pub fn classify_growth(small_ops: f64, large_ops: f64, size_ratio: f64) -> Growth {
    if !(small_ops.is_finite() && large_ops.is_finite() && size_ratio.is_finite())
        || small_ops <= 0.0
        || large_ops < 0.0
        || size_ratio <= 1.0
    {
        return Growth::Unknown;
    }
    let ratio = large_ops / small_ops;
    if ratio <= 1.2 {
        return Growth::Constant;
    }
    let exponent = ratio.ln() / size_ratio.ln();
    if exponent <= 0.35 {
        Growth::Constant
    } else if exponent <= 1.3 {
        Growth::Linear
    } else if exponent <= 1.65 {
        Growth::LogLinear
    } else if exponent <= 2.4 {
        Growth::Quadratic
    } else {
        Growth::SuperQuadratic
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_nested_python_loop_is_flagged() {
        let source =
            "def f(rows):\n    for r in rows:\n        for x in r:\n            print(x)\n";
        let suspects = scan_source("a.py", source);
        assert!(suspects.iter().any(|s| s.kind == SuspectKind::NestedLoop));
    }

    #[test]
    fn a_query_inside_a_loop_is_flagged_but_a_flat_one_is_not() {
        let looped = "for row in rows:\n    c.execute('select 1')\n";
        assert!(scan_source("a.py", looped)
            .iter()
            .any(|s| s.kind == SuspectKind::QueryInLoop));
        let flat = "c.execute('select 1')\nfor row in rows:\n    print(row)\n";
        assert!(!scan_source("a.py", flat)
            .iter()
            .any(|s| s.kind == SuspectKind::QueryInLoop));
    }

    #[test]
    fn a_rust_nested_loop_is_flagged_by_braces() {
        let source = "fn f(items: &[Vec<u8>]) {\n    for row in items {\n        for x in row {\n            println!(\"{x}\");\n        }\n    }\n}\n";
        let suspects = scan_source("a.rs", source);
        assert!(suspects.iter().any(|s| s.kind == SuspectKind::NestedLoop));
    }

    #[test]
    fn comments_and_flat_code_are_quiet() {
        let source = "# for a in b:\n#     for c in d:\nlet x = 1;\n";
        assert!(scan_source("a.py", source).is_empty());
        assert!(scan_source("a.py", "").is_empty());
    }

    #[test]
    fn ledger_measurements_classify_as_quadratic() {
        // 400 queries x 400 live rows, measured at 128 vs 512 items.
        assert_eq!(
            classify_growth(105_488.0, 1_601_552.0, 4.0),
            Growth::Quadratic
        );
        assert_eq!(classify_growth(100.0, 400.0, 4.0), Growth::Linear);
        assert_eq!(classify_growth(500.0, 500.0, 4.0), Growth::Constant);
        assert_eq!(classify_growth(0.0, 100.0, 4.0), Growth::Unknown);
        assert_eq!(classify_growth(100.0, 100.0, 1.0), Growth::Unknown);
        assert!(classify_growth(10.0, 10_000.0, 10.0).is_superlinear());
    }

    #[test]
    fn scan_files_is_bounded_and_ignores_unsupported_paths() {
        let dir = std::env::temp_dir().join(format!("ark-complexity-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("a.py"),
            "for a in b:\n    for c in d:\n        pass\n",
        )
        .unwrap();
        std::fs::write(dir.join("b.txt"), "for a in b:\n").unwrap();
        let paths = vec![
            "a.py".to_string(),
            "b.txt".to_string(),
            "missing.py".to_string(),
        ];
        let suspects = scan_files(dir.to_str().unwrap(), &paths, 5);
        assert_eq!(suspects.len(), 1);
        assert_eq!(suspects[0].path, "a.py");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
