//! Kernel profiles: the configuration one kernel instance runs under.
//!
//! Primary, child and delegated runs differ in capabilities, context scope,
//! permissions, write scope and budget - never in execution semantics
//! (`docs/ARK_ARCHITECTURE.md`, decision 07). This module is the typed form of
//! that difference; the engine reads it, the runner builds it.

use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};

/// Which tools a kernel instance may call.
///
/// A child inherits the parent's reach and may only narrow it. `allowed` is
/// `None` when every tool the parent could call is still reachable.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PermissionSubset {
    allowed: Option<BTreeSet<String>>,
    read_only: bool,
}

impl PermissionSubset {
    /// Inherit everything.
    pub fn all() -> Self {
        Self::default()
    }

    /// Only these tool names, and only the effects they have.
    pub fn only<I, S>(tools: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self {
            allowed: Some(tools.into_iter().map(Into::into).collect()),
            read_only: false,
        }
    }

    /// Every tool name, but no mutating effect.
    pub fn read_only() -> Self {
        Self {
            allowed: None,
            read_only: true,
        }
    }

    /// Add the read-only restriction to an existing subset.
    pub fn with_read_only(mut self) -> Self {
        self.read_only = true;
        self
    }

    /// True when this subset narrows nothing (the root kernel).
    pub fn is_unrestricted(&self) -> bool {
        self.allowed.is_none() && !self.read_only
    }

    pub fn allows_tool(&self, name: &str) -> bool {
        self.allowed
            .as_ref()
            .is_none_or(|tools| tools.contains(name))
    }

    /// Whether an effect of this kind is permitted. A read-only subset refuses
    /// every mutating call even when the tool name is allowed.
    pub fn allows_effect(&self, mutates: bool) -> bool {
        !(self.read_only && mutates)
    }

    /// The whole decision for one call.
    pub fn permits(&self, name: &str, mutates: bool) -> bool {
        self.allows_tool(name) && self.allows_effect(mutates)
    }

    pub fn is_read_only(&self) -> bool {
        self.read_only
    }

    pub fn allowed_tools(&self) -> Option<&BTreeSet<String>> {
        self.allowed.as_ref()
    }
}

/// The filesystem region a kernel instance may write to.
///
/// An empty scope is unrestricted: the host still decides, and the root kernel
/// keeps its existing behaviour. A child gets a scope rooted at its checkout,
/// so a write that escapes it is refused before any tool runs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WriteScope {
    roots: Vec<PathBuf>,
}

impl WriteScope {
    pub fn unrestricted() -> Self {
        Self::default()
    }

    pub fn under(root: impl Into<PathBuf>) -> Self {
        Self {
            roots: vec![root.into()],
        }
    }

    pub fn is_unrestricted(&self) -> bool {
        self.roots.is_empty()
    }

    pub fn roots(&self) -> &[PathBuf] {
        &self.roots
    }

    /// Whether `path` (absolute, or relative to one of the roots) stays inside
    /// the scope. `.`/`..` are resolved lexically; a relative path that climbs
    /// out of its root is refused.
    pub fn permits(&self, path: &str) -> bool {
        if self.roots.is_empty() {
            return true;
        }
        if path.trim().is_empty() {
            return true;
        }
        let path = Path::new(path);
        self.roots.iter().any(|root| {
            let root = normalize_lexically(root);
            let candidate = if path.is_absolute() {
                normalize_lexically(path)
            } else {
                normalize_lexically(&root.join(path))
            };
            path_within(&candidate, &root)
        })
    }
}

/// Resolve `.` and `..` without touching the filesystem.
fn normalize_lexically(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn path_within(candidate: &Path, root: &Path) -> bool {
    if cfg!(windows) {
        let candidate = candidate
            .to_string_lossy()
            .replace('\\', "/")
            .to_ascii_lowercase();
        let root = root
            .to_string_lossy()
            .replace('\\', "/")
            .to_ascii_lowercase();
        let root = root.trim_end_matches('/');
        candidate == root || candidate.starts_with(&format!("{root}/"))
    } else {
        candidate.starts_with(root)
    }
}

/// The turn budget a kernel instance runs under.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct KernelBudget {
    pub max_turns: Option<u64>,
}

impl KernelBudget {
    pub fn unlimited() -> Self {
        Self::default()
    }

    pub fn turns(max: u64) -> Self {
        Self {
            max_turns: Some(max),
        }
    }

    pub fn max_turns(&self) -> Option<u64> {
        self.max_turns
    }
}

/// One kernel instance's configuration.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KernelProfile {
    /// What this instance is trying to do, in its own words.
    pub objective: String,
    pub permissions: PermissionSubset,
    pub write_scope: WriteScope,
    pub budget: KernelBudget,
    /// The mailbox this instance owns (a sub-agent id, a session id).
    pub mailbox_id: Option<String>,
    /// The mailbox of the run that spawned it, for child results.
    pub parent_mailbox_id: Option<String>,
}

impl KernelProfile {
    /// The primary run: no narrowing, optional explicit turn cap.
    pub fn root(max_turns: Option<u64>) -> Self {
        Self {
            budget: KernelBudget { max_turns },
            ..Self::default()
        }
    }

    /// A child run: its objective, mailbox and budget, inheriting the rest
    /// until the parent narrows it.
    pub fn child(
        objective: impl Into<String>,
        mailbox_id: impl Into<String>,
        budget: KernelBudget,
    ) -> Self {
        Self {
            objective: objective.into(),
            mailbox_id: Some(mailbox_id.into()),
            budget,
            ..Self::default()
        }
    }

    pub fn with_permissions(mut self, permissions: PermissionSubset) -> Self {
        self.permissions = permissions;
        self
    }

    pub fn with_write_scope(mut self, write_scope: WriteScope) -> Self {
        self.write_scope = write_scope;
        self
    }

    pub fn with_parent(mut self, parent_mailbox_id: impl Into<String>) -> Self {
        self.parent_mailbox_id = Some(parent_mailbox_id.into());
        self
    }

    pub fn max_turns(&self) -> Option<u64> {
        self.budget.max_turns()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root() -> PathBuf {
        std::env::temp_dir().join("haru-kernel-profile-test")
    }

    #[test]
    fn a_root_profile_is_unrestricted() {
        let profile = KernelProfile::root(Some(5));
        assert!(profile.permissions.is_unrestricted());
        assert!(profile.write_scope.is_unrestricted());
        assert!(profile.permissions.permits("run_command", true));
        assert_eq!(profile.max_turns(), Some(5));
        assert!(profile.objective.is_empty());
        assert!(profile.mailbox_id.is_none());
    }

    #[test]
    fn a_child_profile_carries_its_identity_and_budget() {
        let profile = KernelProfile::child("fix the parser", "sub-agent-1", KernelBudget::turns(7))
            .with_parent("session-9");
        assert_eq!(profile.objective, "fix the parser");
        assert_eq!(profile.mailbox_id.as_deref(), Some("sub-agent-1"));
        assert_eq!(profile.parent_mailbox_id.as_deref(), Some("session-9"));
        assert_eq!(profile.max_turns(), Some(7));
        // Narrowing is opt-in: an unconfigured child still inherits.
        assert!(profile.permissions.is_unrestricted());
        assert!(profile.write_scope.is_unrestricted());
    }

    #[test]
    fn a_tool_allowlist_refuses_everything_else() {
        let permissions = PermissionSubset::only(["view_file", "grep_search"]);
        assert!(permissions.permits("view_file", false));
        assert!(permissions.permits("grep_search", false));
        assert!(!permissions.permits("write_to_file", true));
        assert!(!permissions.allows_tool("run_command"));
        assert!(!permissions.is_unrestricted());
    }

    #[test]
    fn a_read_only_subset_refuses_mutating_effects_but_keeps_reads() {
        let permissions = PermissionSubset::read_only();
        assert!(permissions.permits("view_file", false));
        assert!(!permissions.permits("write_to_file", true));
        assert!(!permissions.permits("run_command", true));
        assert!(permissions.is_read_only());
    }

    #[test]
    fn a_write_scope_permits_inside_and_refuses_escape() {
        let scope = WriteScope::under(root());
        assert!(scope.permits("src/main.rs"));
        assert!(scope.permits("src\\nested\\mod.rs"));
        assert!(scope.permits(&root().join("lib.rs").to_string_lossy()));
        assert!(!scope.permits("../../outside.txt"));
        assert!(!scope.permits("src/../../escape.rs"));
        assert!(!scope.permits(&std::env::temp_dir().join("elsewhere.rs").to_string_lossy()));
    }

    #[test]
    fn an_unrestricted_scope_never_blocks() {
        let scope = WriteScope::unrestricted();
        assert!(scope.is_unrestricted());
        assert!(scope.permits("anything/at/all.rs"));
        assert!(scope.permits(""));
    }
}
