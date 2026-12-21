//! Shared permission decision.
//!
//! The host approval gate and tool executor both speak this type. It replaces
//! the narrower legacy enum in `apps/desktop/src-tauri/src/agent/permission_store.rs`
//! (`Allow`/`Deny`) by adding the interactive case, and is serialized as
//! snake_case so the frontend approval card can consume it directly.

use serde::{Deserialize, Serialize};

/// The outcome of authorizing one tool call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionDecision {
    /// Proceed without asking the user.
    Allow,
    /// Refuse the call.
    Deny,
    /// Ask the user; only an explicit allow resumes the call.
    Ask,
}

impl PermissionDecision {
    pub const ALL: &'static [PermissionDecision] = &[
        PermissionDecision::Allow,
        PermissionDecision::Deny,
        PermissionDecision::Ask,
    ];

    /// True only for an unconditional allow. `Ask` is not an allow: the call
    /// must wait for the user's answer.
    pub fn allows(self) -> bool {
        matches!(self, PermissionDecision::Allow)
    }

    pub fn denies(self) -> bool {
        matches!(self, PermissionDecision::Deny)
    }

    pub fn requires_user(self) -> bool {
        matches!(self, PermissionDecision::Ask)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            PermissionDecision::Allow => "allow",
            PermissionDecision::Deny => "deny",
            PermissionDecision::Ask => "ask",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_allow_allows() {
        assert!(PermissionDecision::Allow.allows());
        assert!(!PermissionDecision::Ask.allows());
        assert!(PermissionDecision::Ask.requires_user());
        assert!(PermissionDecision::Deny.denies());
    }

    #[test]
    fn wire_names_are_stable() {
        assert_eq!(
            serde_json::to_string(&PermissionDecision::Ask).unwrap(),
            "\"ask\""
        );
        assert_eq!(
            serde_json::from_str::<PermissionDecision>("\"deny\"").unwrap(),
            PermissionDecision::Deny
        );
    }
}
