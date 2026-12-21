use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CodeAction {
    pub title: String,
    pub kind: Option<String>,
    pub diagnostics: Vec<String>,
    pub is_preferred: bool,
    pub command: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompletionItem {
    pub label: String,
    pub kind: Option<u32>,
    pub detail: Option<String>,
    pub documentation: Option<String>,
    pub insert_text: Option<String>,
    /// The server's own replacement range. Without it the editor has to guess a
    /// range from the word before the cursor, which puts snippet placeholders
    /// at the wrong offsets and makes a mid-word completion overwrite text the
    /// server never meant to touch.
    pub text_edit: Option<CompletionTextEdit>,
    /// Edits the server wants applied alongside the insert - this is how
    /// auto-import suggestions arrive. Dropping them silently discards the
    /// suggestion's other half.
    pub additional_text_edits: Option<Vec<serde_json::Value>>,
    /// Server-computed ranking. Losing it makes the editor's own fuzzy ordering
    /// win over the server's, which for a large project is the wrong one.
    pub sort_text: Option<String>,
    /// The substring the server wants matched, when it differs from `label`
    /// (e.g. a short alias that should not widen the filter set).
    pub filter_text: Option<String>,
    /// `insertTextFormat: 2` marks a snippet. The editor already sniffs `${n}`
    /// placeholders, but the server saying so explicitly is authoritative.
    pub insert_text_format: Option<u32>,
    /// Marked as the item to accept on `acceptCompletionOnCommitCharacter`.
    pub preselect: Option<bool>,
}

/// The `textEdit` half of a completion item.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompletionTextEdit {
    pub new_text: String,
    /// LSP allows either a bare range or `insert`/`replace`. The editor
    /// validates the shape, so it is carried through as-is.
    pub range: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SignatureHelp {
    pub signatures: Vec<SignatureInfo>,
    pub active_signature: Option<u32>,
    pub active_parameter: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SignatureInfo {
    pub label: String,
    pub documentation: Option<String>,
    pub parameters: Vec<ParameterInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParameterInfo {
    pub label: String,
    pub documentation: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TextEdit {
    pub range: Range,
    pub new_text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Range {
    pub start: Position,
    pub end: Position,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Position {
    pub line: u32,
    pub character: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceEdit {
    pub changes: HashMap<String, Vec<TextEdit>>,
}
