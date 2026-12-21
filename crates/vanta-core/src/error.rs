//! VANTA error type.

use std::fmt;

/// Everything that can go wrong in the engine.
///
/// Deliberately coarse: the alternative - one variant per failure site - tends
/// to become a taxonomy nobody matches, and the callers that matter all want
/// the same three answers: retry, rebuild, or give up.
#[derive(Debug)]
pub enum VantaError {
    /// A grammar failed its ABI or digest check and was not activated.
    GrammarRejected { language: String, reason: String },
    /// The requested language has no grammar registered.
    UnknownLanguage { language: String },
    /// An id was expected but is not in the store.
    UnknownEntity { id: u64 },
    /// An id's local part does not fit the bitmap key space. Never truncate.
    IdOutOfRange { id: u64 },
    /// The in-memory index disagrees with the store. The fix is always the
    /// same: drop the index and rebuild from the authoritative tables.
    IndexDiverged { detail: String },
    /// A query was asked for at a revision the store has not reached.
    RevisionUnavailable { requested: u64, current: u64 },
    /// The store is present but its schema is not the one this build expects.
    SchemaMismatch { expected: u32, found: u32 },
    /// A budget was exhausted (queue, workers, memory).
    BudgetExceeded { resource: &'static str, limit: u64 },
    /// The caller asked for something bounded that the bound refused.
    LimitExceeded {
        what: &'static str,
        requested: usize,
        cap: usize,
    },
    /// Anything not covered above. Carries the source message verbatim.
    Internal(String),
}

impl VantaError {
    /// Whether retrying the same operation could plausibly succeed.
    pub fn is_transient(&self) -> bool {
        matches!(
            self,
            VantaError::BudgetExceeded { .. } | VantaError::Internal(_)
        )
    }

    /// Whether the correct response is to discard the in-memory index and
    /// rebuild it from the store.
    ///
    /// The store is always authoritative, so a diverged index is never a data
    /// loss event - which is why this is a distinct, cheap recovery rather
    /// than an error the caller has to reason about.
    pub fn needs_rebuild(&self) -> bool {
        matches!(
            self,
            VantaError::IndexDiverged { .. } | VantaError::SchemaMismatch { .. }
        )
    }

    pub fn internal(msg: impl Into<String>) -> Self {
        VantaError::Internal(msg.into())
    }
}

impl fmt::Display for VantaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            VantaError::GrammarRejected { language, reason } => {
                write!(f, "grammar for {} rejected: {}", language, reason)
            }
            VantaError::UnknownLanguage { language } => {
                write!(f, "no grammar registered for {}", language)
            }
            VantaError::UnknownEntity { id } => write!(f, "no entity with id {}", id),
            VantaError::IdOutOfRange { id } => {
                write!(f, "entity id {} exceeds the bitmap key space", id)
            }
            VantaError::IndexDiverged { detail } => {
                write!(f, "index diverged from store: {}", detail)
            }
            VantaError::RevisionUnavailable { requested, current } => {
                write!(
                    f,
                    "revision {} requested but store is at {}",
                    requested, current
                )
            }
            VantaError::SchemaMismatch { expected, found } => {
                write!(
                    f,
                    "store schema is v{}, this build expects v{}",
                    found, expected
                )
            }
            VantaError::BudgetExceeded { resource, limit } => {
                write!(f, "{} budget exhausted at {}", resource, limit)
            }
            VantaError::LimitExceeded {
                what,
                requested,
                cap,
            } => {
                write!(f, "{} requested {} exceeds cap {}", what, requested, cap)
            }
            VantaError::Internal(msg) => write!(f, "{}", msg),
        }
    }
}

impl std::error::Error for VantaError {}

pub type Result<T> = std::result::Result<T, VantaError>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_diverged_index_is_recoverable_and_a_bad_id_is_not() {
        // The distinction the recovery path depends on.
        assert!(VantaError::IndexDiverged { detail: "x".into() }.needs_rebuild());
        assert!(VantaError::SchemaMismatch {
            expected: 2,
            found: 1
        }
        .needs_rebuild());
        assert!(!VantaError::UnknownEntity { id: 5 }.needs_rebuild());
        assert!(!VantaError::IdOutOfRange { id: 5 }.needs_rebuild());
    }

    #[test]
    fn budget_pressure_is_transient_but_a_bad_request_is_not() {
        assert!(VantaError::BudgetExceeded {
            resource: "queue",
            limit: 1
        }
        .is_transient());
        assert!(!VantaError::LimitExceeded {
            what: "nodes",
            requested: 9,
            cap: 1
        }
        .is_transient());
    }

    #[test]
    fn messages_name_the_offending_values() {
        let e = VantaError::RevisionUnavailable {
            requested: 5,
            current: 9,
        };
        let s = e.to_string();
        assert!(s.contains('5') && s.contains('9'), "{}", s);
    }
}
