use super::confidence::PatchConfidence;
use serde::{Deserialize, Serialize};

/// A parsed SEARCH/REPLACE block extracted from a patch string.
///
/// Format expected in the raw patch text:
/// ```text
/// <<<<<<< SEARCH
/// [original lines]
/// =======
/// [replacement lines]
/// >>>>>>> REPLACE
/// ```
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParsedBlock {
    /// The text that must be found verbatim (or approximately) in the file.
    pub search: String,
    /// The text that will replace the matched region.
    pub replace: String,
}

/// Result of attempting to locate a `ParsedBlock` inside file content.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MatchResult {
    /// Byte offset of the matched region start inside the file content.
    pub start: usize,
    /// Byte offset of the matched region end (exclusive).
    pub end: usize,
    /// Confidence level of the match.
    pub confidence: PatchConfidence,
}

fn strip_edge_newline(s: &str) -> &str {
    let s = s
        .strip_prefix("\r\n")
        .or_else(|| s.strip_prefix('\n'))
        .unwrap_or(s);
    s.strip_suffix("\r\n")
        .or_else(|| s.strip_suffix('\n'))
        .unwrap_or(s)
}

/// Parses a raw patch string into a list of SEARCH/REPLACE blocks.
///
/// Accepts both `<<<<<<< SEARCH / ======= / >>>>>>> REPLACE` blocks and standard
/// single-hunk/multi-hunk unified diffs (`@@ ... @@` with `-`/`+`/context lines).
pub fn parse_blocks(patch: &str) -> Result<Vec<ParsedBlock>, String> {
    let mut blocks = Vec::new();
    let mut rest = patch;

    while let Some(search_start) = rest.find("<<<<<<< SEARCH") {
        let after_marker = &rest[search_start + "<<<<<<< SEARCH".len()..];
        let sep_pos = after_marker
            .find("=======")
            .ok_or("Malformed patch block: missing '=======' separator")?;

        let search_text = strip_edge_newline(&after_marker[..sep_pos]).to_string();
        let after_sep = &after_marker[sep_pos + "=======".len()..];

        let end_pos = after_sep
            .find(">>>>>>> REPLACE")
            .ok_or("Malformed patch block: missing '>>>>>>> REPLACE' marker")?;

        let replace_text = strip_edge_newline(&after_sep[..end_pos]).to_string();

        blocks.push(ParsedBlock {
            search: search_text,
            replace: replace_text,
        });

        rest = &after_sep[end_pos + ">>>>>>> REPLACE".len()..];
    }

    if blocks.is_empty() {
        blocks = parse_unified_diff_blocks(patch);
    }

    if blocks.is_empty() {
        return Err("No SEARCH/REPLACE or unified diff blocks found in patch content".to_string());
    }

    Ok(blocks)
}

fn parse_unified_diff_blocks(patch: &str) -> Vec<ParsedBlock> {
    let mut blocks = Vec::new();
    let mut in_hunk = false;
    let mut search_lines: Vec<String> = Vec::new();
    let mut replace_lines: Vec<String> = Vec::new();

    let flush =
        |blocks: &mut Vec<ParsedBlock>, search: &mut Vec<String>, replace: &mut Vec<String>| {
            if !search.is_empty() || !replace.is_empty() {
                blocks.push(ParsedBlock {
                    search: search.join("\n"),
                    replace: replace.join("\n"),
                });
                search.clear();
                replace.clear();
            }
        };

    for raw in patch.lines() {
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        if line.starts_with("--- ")
            || line.starts_with("+++ ")
            || line.starts_with("diff ")
            || line.starts_with("index ")
        {
            continue;
        }
        if line.starts_with("@@") {
            flush(&mut blocks, &mut search_lines, &mut replace_lines);
            in_hunk = true;
            continue;
        }
        if !in_hunk {
            continue;
        }
        if let Some(removed) = line.strip_prefix('-') {
            search_lines.push(removed.to_string());
        } else if let Some(added) = line.strip_prefix('+') {
            replace_lines.push(added.to_string());
        } else if let Some(ctx) = line.strip_prefix(' ') {
            search_lines.push(ctx.to_string());
            replace_lines.push(ctx.to_string());
        }
    }
    flush(&mut blocks, &mut search_lines, &mut replace_lines);
    blocks
}

/// Attempts to locate `search_text` inside `file_content` and returns a `MatchResult`.
///
/// Matching strategy (in order of preference):
/// 1. **ExactMatch** — verbatim byte equality.
/// 2. **StrongMatch** — whitespace-normalised equality.
/// 3. **FuzzyMatch**  — trimmed lines equality (handles mixed indentation).
/// 4. **Unsafe**       — no match found.
pub fn locate_block(file_content: &str, search_text: &str) -> MatchResult {
    // --- ExactMatch ---
    if let Some(pos) = file_content.find(search_text) {
        return MatchResult {
            start: pos,
            end: pos + search_text.len(),
            confidence: PatchConfidence::ExactMatch,
        };
    }

    // --- StrongMatch: normalise whitespace (collapse runs, trim lines) ---
    let normalise = |s: &str| -> String {
        s.lines()
            .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
            .collect::<Vec<_>>()
            .join("\n")
    };

    let norm_file = normalise(file_content);
    let norm_search = normalise(search_text);

    if let Some(pos) = norm_file.find(&norm_search) {
        // Map normalised position back to the original file content.
        // We use a heuristic: find the n-th newline in the original file
        // at the same line index as in the normalised content.
        let line_index = norm_file[..pos].chars().filter(|&c| c == '\n').count();
        let original_start = file_content
            .char_indices()
            .filter(|&(_, c)| c == '\n')
            .nth(if line_index == 0 { 0 } else { line_index - 1 })
            .map(|(i, _)| i)
            .unwrap_or(0);
        let original_end = (original_start + search_text.len()).min(file_content.len());

        return MatchResult {
            start: original_start,
            end: original_end,
            confidence: PatchConfidence::StrongMatch,
        };
    }

    // --- FuzzyMatch: trim each line, ignore blank lines ---
    let fuzzy_normalise = |s: &str| -> String {
        s.lines()
            .map(|l| l.trim())
            .filter(|l| !l.is_empty())
            .collect::<Vec<_>>()
            .join("\n")
    };

    let fuzzy_file = fuzzy_normalise(file_content);
    let fuzzy_search = fuzzy_normalise(search_text);

    if fuzzy_file.contains(&fuzzy_search) {
        // Return a best-effort range (the full file as fallback) and flag as fuzzy.
        return MatchResult {
            start: 0,
            end: file_content.len(),
            confidence: PatchConfidence::FuzzyMatch,
        };
    }

    // --- Unsafe: no match ---
    MatchResult {
        start: 0,
        end: 0,
        confidence: PatchConfidence::Unsafe,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::retrieval::patch::confidence::PatchConfidence;

    #[test]
    fn test_parse_single_block() {
        let patch = "<<<<<<< SEARCH\nfoo()\n=======\nbar()\n>>>>>>> REPLACE\n";
        let blocks = parse_blocks(patch).unwrap();
        assert_eq!(blocks.len(), 1);
        assert_eq!(blocks[0].search, "foo()");
        assert_eq!(blocks[0].replace, "bar()");
    }

    #[test]
    fn test_parse_multi_block() {
        let patch = "<<<<<<< SEARCH\na\n=======\nb\n>>>>>>> REPLACE\n<<<<<<< SEARCH\nc\n=======\nd\n>>>>>>> REPLACE\n";
        let blocks = parse_blocks(patch).unwrap();
        assert_eq!(blocks.len(), 2);
    }

    #[test]
    fn test_locate_exact() {
        let file = "fn main() {\n    println!(\"hello\");\n}\n";
        let search = "println!(\"hello\");";
        let result = locate_block(file, search);
        assert_eq!(result.confidence, PatchConfidence::ExactMatch);
    }

    #[test]
    fn test_locate_unsafe() {
        let file = "fn main() {}";
        let result = locate_block(file, "this_does_not_exist_anywhere");
        assert_eq!(result.confidence, PatchConfidence::Unsafe);
    }

    #[test]
    fn test_parse_preserves_indentation_and_supports_unified_diff() {
        let indented = "<<<<<<< SEARCH\n    let a = 1;\n=======\n    let a = 2;\n>>>>>>> REPLACE\n";
        let blocks = parse_blocks(indented).unwrap();
        assert_eq!(blocks[0].search, "    let a = 1;");
        assert_eq!(blocks[0].replace, "    let a = 2;");

        let unified = "--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1,3 +1,3 @@\n fn f() {\n-    old();\n+    new();\n }\n";
        let ublocks = parse_blocks(unified).unwrap();
        assert_eq!(ublocks.len(), 1);
        assert_eq!(ublocks[0].search, "fn f() {\n    old();\n}");
        assert_eq!(ublocks[0].replace, "fn f() {\n    new();\n}");
    }
}
