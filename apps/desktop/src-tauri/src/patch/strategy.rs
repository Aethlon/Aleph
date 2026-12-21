use serde::{Deserialize, Serialize};

/// Describes the mechanism used to apply a code change.
///
/// - `SearchReplace`: classic SEARCH/REPLACE block matching.
/// - `FullRewrite`: overwrite the entire file with new content.
/// - `AstNode`:     future — target a specific AST node by kind/name (e.g. a function body).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum PatchStrategy {
    /// SEARCH block is found and replaced in-place.
    SearchReplace,
    /// Entire file content is replaced.
    FullRewrite,
    /// An AST node is targeted for surgical replacement (reserved for future use).
    AstNode,
}

impl std::fmt::Display for PatchStrategy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PatchStrategy::SearchReplace => write!(f, "SearchReplace"),
            PatchStrategy::FullRewrite => write!(f, "FullRewrite"),
            PatchStrategy::AstNode => write!(f, "AstNode"),
        }
    }
}
