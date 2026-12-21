use serde::{Deserialize, Serialize};

/// Reflects how safely the SEARCH block was located inside the target file.
///
/// Used by the executor to decide whether to apply automatically, require
/// a dry-run, or escalate to the user.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum PatchConfidence {
    /// The SEARCH block matched the file content byte-for-byte.
    ExactMatch,
    /// Match succeeded after normalising whitespace / line endings.
    StrongMatch,
    /// Multiple candidate locations were found; the best one was picked heuristically.
    FuzzyMatch,
    /// Could not locate the SEARCH block reliably. Do NOT apply without user review.
    Unsafe,
}

impl PatchConfidence {
    /// Returns true when applying without user confirmation is acceptable.
    pub fn is_auto_appliable(&self) -> bool {
        matches!(
            self,
            PatchConfidence::ExactMatch | PatchConfidence::StrongMatch
        )
    }

    /// Returns true when the patch should be blocked or shown to the user for review.
    pub fn requires_review(&self) -> bool {
        matches!(self, PatchConfidence::FuzzyMatch | PatchConfidence::Unsafe)
    }
}

impl std::fmt::Display for PatchConfidence {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PatchConfidence::ExactMatch => write!(f, "ExactMatch"),
            PatchConfidence::StrongMatch => write!(f, "StrongMatch"),
            PatchConfidence::FuzzyMatch => write!(f, "FuzzyMatch"),
            PatchConfidence::Unsafe => write!(f, "Unsafe"),
        }
    }
}
