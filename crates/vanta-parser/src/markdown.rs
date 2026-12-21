//! Deterministic Markdown extraction.
//!
//! Documentation is part of a codebase's architecture, but it is not code:
//! running a tree-sitter grammar over prose produces noise, and running a model
//! over it produces a graph that changes between runs. This module reads the
//! two structures Markdown actually has - headings and inline code - and emits
//! them as ordinary nodes and references, so a doc section can be linked to the
//! declarations it names.
//!
//! Rules, kept deliberately small:
//!
//! * An ATX heading (`#`, `##`, ...) becomes a `Class`-kind symbol whose name is
//!   the heading text and whose span runs to the next heading of the same or
//!   higher level. There is no "concept" kind in the IR, and inventing one for
//!   documents only would give the store two spellings of the same idea.
//! * Every inline code span that looks like a symbol or a path becomes a
//!   `ValueRead` reference. Fenced blocks are skipped: they are examples, not
//!   declarations, and extracting every token from them makes a doc page look
//!   like it calls the whole standard library.
//! * Links are ignored. A URL is not a repository path, and treating it as one
//!   is how a graph acquires edges to `https:`.

use vanta_core::{FileFingerprint, SymbolFingerprint, SymbolKind};

use crate::ir::{Evidence, IrReference, IrSymbol, IrUnit, ReferenceKind};

/// Extract headings and inline-code references from a Markdown document.
pub fn extract(path: &str, content: &str) -> IrUnit {
    let lines: Vec<&str> = content.lines().collect();
    let mut headings: Vec<(usize, u8, String)> = Vec::new();
    let mut references: Vec<IrReference> = Vec::new();
    let mut in_fence = false;

    for (index, raw) in lines.iter().enumerate() {
        let line = raw.trim_end();
        let trimmed = line.trim_start();

        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }

        if let Some((level, text)) = heading(trimmed) {
            if !text.is_empty() {
                headings.push((index + 1, level, text.to_string()));
            }
            continue;
        }

        for name in inline_code_names(line) {
            references.push(IrReference::new(
                name.clone(),
                index as u32 + 1,
                ReferenceKind::ValueRead,
                Evidence::NameMatch { text: name },
            ));
        }
    }

    let mut symbols: Vec<IrSymbol> = Vec::new();
    for (i, (line, level, text)) in headings.iter().enumerate() {
        let end = headings
            .iter()
            .skip(i + 1)
            .find(|(_, next_level, _)| next_level <= level)
            .map(|(next_line, _, _)| next_line.saturating_sub(1))
            .unwrap_or(lines.len())
            .max(*line);
        let mut symbol = IrSymbol::new(text.clone(), SymbolKind::Class, *line as u32, end as u32);
        symbol.interface = format!("h{level} {text}");
        symbol.structure = format!("heading:{level}");
        symbol.dependencies = references
            .iter()
            .filter(|reference| {
                (reference.line as usize) >= *line && (reference.line as usize) <= end
            })
            .map(|reference| reference.name.clone())
            .collect();
        symbol.dependencies.sort();
        symbol.dependencies.dedup();
        symbols.push(symbol);
    }
    symbols.sort_by_key(|symbol| symbol.start_line);

    references.sort_by(|a, b| a.line.cmp(&b.line).then_with(|| a.name.cmp(&b.name)));
    references.dedup_by(|a, b| a.line == b.line && a.name == b.name);

    let heading_shape = headings
        .iter()
        .map(|(_, level, text)| format!("{level}:{text}"))
        .collect::<Vec<_>>()
        .join("\n");
    let fingerprint = FileFingerprint::new(
        FileFingerprint::of_content(content.as_bytes()),
        SymbolFingerprint::hash_bytes(0, heading_shape.as_bytes()),
    );

    IrUnit::new(
        "markdown",
        path,
        symbols,
        Vec::new(),
        references,
        fingerprint,
    )
}

/// `## Title` -> (2, "Title"). Seven or more hashes is not a heading.
fn heading(line: &str) -> Option<(u8, &str)> {
    let hashes = line.chars().take_while(|c| *c == '#').count();
    if hashes == 0 || hashes > 6 {
        return None;
    }
    let rest = line[hashes..].trim_start();
    if rest.len() == line[hashes..].len() {
        return None; // `#tag` is not a heading
    }
    Some((hashes as u8, rest.trim_end_matches('#').trim()))
}

/// Inline code spans that look like an identifier or a repository path.
fn inline_code_names(line: &str) -> Vec<String> {
    let mut names = Vec::new();
    let mut open: Option<usize> = None;
    for (index, ch) in line.char_indices() {
        if ch != '`' {
            continue;
        }
        match open {
            None => open = Some(index),
            Some(start) => {
                let span = &line[start + 1..index];
                let cleaned = span.trim().trim_end_matches("()").trim();
                if is_symbol_like(cleaned) {
                    names.push(cleaned.to_string());
                }
                open = None;
            }
        }
    }
    names
}

fn is_symbol_like(text: &str) -> bool {
    if text.is_empty() || text.len() > 96 {
        return false;
    }
    let mut chars = text.chars();
    match chars.next() {
        Some(first) if first.is_alphabetic() || first == '_' => {}
        _ => return false,
    }
    text.chars()
        .all(|c| c.is_alphanumeric() || matches!(c, '_' | '.' | ':' | '/' | '-' | '#'))
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOC: &str = "# Pipeline\n\nThe extractor calls `build_from_json` in `graphify/build.py`.\n\n```rust\nfn ignored() {}\n```\n\n## Cache\n\nSee `detect`.\n";

    #[test]
    fn headings_become_symbols_with_spans() {
        let unit = extract("docs/design.md", DOC);
        let names: Vec<&str> = unit.symbols.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, vec!["Pipeline", "Cache"]);
        assert_eq!(unit.symbols[0].start_line, 1);
        assert_eq!(
            unit.symbols[0].end_line, 11,
            "a section includes its subsections"
        );
        assert_eq!(unit.symbols[1].start_line, 9);
    }

    #[test]
    fn inline_code_becomes_references_but_fences_do_not() {
        let unit = extract("docs/design.md", DOC);
        let names: Vec<&str> = unit.references.iter().map(|r| r.name.as_str()).collect();
        assert!(names.contains(&"build_from_json"));
        assert!(names.contains(&"graphify/build.py"));
        assert!(names.contains(&"detect"));
        assert!(
            !names.contains(&"ignored"),
            "a fenced example is not a reference"
        );
    }

    #[test]
    fn a_hashtag_is_not_a_heading() {
        let unit = extract("docs/x.md", "#not-a-heading\n");
        assert!(unit.symbols.is_empty());
    }
}
