//! Deterministic text extraction for non-code documents.
//!
//! PDFs are the one format where "read the text" is a real operation: the bytes
//! are compressed streams, not text. `pdf-extract` decodes those streams; this
//! module then applies the same rule as Markdown - a document is a node, and
//! the identifiers it names are references. No model, no OCR, no images.

use vanta_core::{FileFingerprint, SymbolFingerprint, SymbolKind};

use crate::ir::{Evidence, IrReference, IrSymbol, IrUnit, ReferenceKind};

/// Decode a PDF's text layer. `None` for an encrypted or scanned document,
/// which has no text to read; that is a scoped limitation, not an error.
pub fn pdf_text(bytes: &[u8]) -> Option<String> {
    let text = pdf_extract::extract_text_from_mem(bytes).ok()?;
    if text.trim().is_empty() {
        None
    } else {
        Some(text)
    }
}

/// Build a document unit from extracted text.
///
/// The title is the first non-empty line, falling back to the file stem. The
/// body is not stored as nodes: every paragraph becoming a symbol would double
/// the graph for no navigational gain. What is kept is the title node and the
/// identifier-like tokens the text names, so a paper about `build_from_json`
/// links to the function.
pub fn extract_text_document(path: &str, text: &str, language: &str) -> IrUnit {
    let line_count = text.lines().count().max(1) as u32;
    let title = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(|line| line.chars().take(100).collect::<String>())
        .unwrap_or_else(|| file_stem(path));

    let references: Vec<IrReference> = tokens(text)
        .into_iter()
        .map(|name| {
            IrReference::new(
                name.clone(),
                1,
                ReferenceKind::ValueRead,
                Evidence::NameMatch { text: name },
            )
        })
        .collect();

    let mut symbol = IrSymbol::new(title.clone(), SymbolKind::Class, 1, line_count);
    symbol.interface = format!("{language} · {line_count} lines");
    symbol.structure = format!("document:{language}");
    symbol.dependencies = references.iter().map(|r| r.name.clone()).collect();
    symbol.dependencies.sort();
    symbol.dependencies.dedup();

    let fingerprint = FileFingerprint::new(
        FileFingerprint::of_content(text.as_bytes()),
        SymbolFingerprint::hash_bytes(0, title.as_bytes()),
    );

    IrUnit::new(
        language,
        path,
        vec![symbol],
        Vec::new(),
        references,
        fingerprint,
    )
}

fn file_stem(path: &str) -> String {
    path.rsplit('/')
        .next()
        .unwrap_or(path)
        .rsplit_once('.')
        .map(|(stem, _)| stem)
        .unwrap_or(path)
        .to_string()
}

/// Identifier-like tokens worth linking. A plain English word is not a symbol;
/// a name with an underscore, a path, a dotted member or internal capitals is.
fn tokens(text: &str) -> Vec<String> {
    let mut out: Vec<String> = text
        .split(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | ':' | '.' | '/' | '-')))
        .map(str::trim)
        .filter(|token| {
            token.len() >= 3
                && token.len() <= 96
                && token
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_alphabetic() || c == '_')
                && (token.contains('_')
                    || token.contains("::")
                    || token.contains('.')
                    || token.chars().skip(1).any(|c| c.is_uppercase()))
        })
        .map(str::to_string)
        .collect();
    out.sort();
    out.dedup();
    out.truncate(400);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAPER: &str = "Incremental Indexing with Merkle Roots\n\nWe call build_from_json and detect_incremental on every run.\n";

    #[test]
    fn a_document_becomes_one_title_node_with_identifier_references() {
        let unit = extract_text_document("papers/merkle.pdf", PAPER, "pdf");
        assert_eq!(unit.symbols.len(), 1);
        assert!(unit.symbols[0].name.starts_with("Incremental Indexing"));
        let names: Vec<&str> = unit.references.iter().map(|r| r.name.as_str()).collect();
        assert!(names.contains(&"build_from_json"));
        assert!(names.contains(&"detect_incremental"));
        assert!(!names.contains(&"the"), "plain prose is not a reference");
    }

    #[test]
    fn an_empty_document_falls_back_to_the_stem() {
        let unit = extract_text_document("papers/notes.pdf", "", "pdf");
        assert_eq!(unit.symbols[0].name, "notes");
    }
}
