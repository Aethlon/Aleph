//! Workspace scope: the set of directories an agent may touch.
//!
//! The harness historically confined every path to one `sandbox_root`. A scope
//! keeps that root as the primary workspace and adds explicit, user-granted
//! roots with an access level, plus an optional full-filesystem mode. The type
//! is pure (no I/O, no Tauri, no database): hosts decide where grants come from
//! and call [`WorkspaceScope::check`] at their boundary.

use std::fmt;
use std::path::{Component, Path, PathBuf};

/// What a granted root permits. Ordered: `Exec` implies `Write`, `Write`
/// implies `Read`.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum RootAccess {
    Read,
    Write,
    Exec,
}

impl RootAccess {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "read" => Some(Self::Read),
            "write" => Some(Self::Write),
            "exec" => Some(Self::Exec),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Write => "write",
            Self::Exec => "exec",
        }
    }

    /// Whether holding `self` satisfies a request for `need`.
    pub fn allows(self, need: Self) -> bool {
        self >= need
    }
}

/// One directory the user granted, with its access level.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RootGrant {
    pub id: String,
    pub path: PathBuf,
    pub access: RootAccess,
}

impl RootGrant {
    pub fn new(id: impl Into<String>, path: impl Into<PathBuf>, access: RootAccess) -> Self {
        Self {
            id: id.into(),
            path: path.into(),
            access,
        }
    }
}

/// Why a path was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopeDenied {
    pub path: PathBuf,
    pub need: RootAccess,
    pub roots: Vec<PathBuf>,
}

impl fmt::Display for ScopeDenied {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Path '{}' is outside the workspace scope (needed {} access; roots: {})",
            self.path.display(),
            self.need.as_str(),
            if self.roots.is_empty() {
                "none".to_string()
            } else {
                self.roots
                    .iter()
                    .map(|root| root.display().to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            }
        )
    }
}

impl std::error::Error for ScopeDenied {}

/// Primary workspace plus granted roots.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceScope {
    primary: PathBuf,
    grants: Vec<RootGrant>,
    full_access: bool,
}

impl WorkspaceScope {
    pub fn new(primary: impl Into<PathBuf>) -> Self {
        Self {
            primary: primary.into(),
            grants: Vec::new(),
            full_access: false,
        }
    }

    pub fn with_grants(mut self, grants: impl IntoIterator<Item = RootGrant>) -> Self {
        self.grants = grants.into_iter().collect();
        self
    }

    pub fn with_full_access(mut self, full_access: bool) -> Self {
        self.full_access = full_access;
        self
    }

    pub fn primary(&self) -> &Path {
        &self.primary
    }

    pub fn grants(&self) -> &[RootGrant] {
        &self.grants
    }

    pub fn full_access(&self) -> bool {
        self.full_access
    }

    /// Every root with the strongest access available at it.
    pub fn roots(&self) -> Vec<(PathBuf, RootAccess)> {
        let mut roots: Vec<(PathBuf, RootAccess)> = vec![(self.primary.clone(), RootAccess::Write)];
        for grant in &self.grants {
            match roots
                .iter_mut()
                .find(|(path, _)| path.as_path() == grant.path.as_path())
            {
                Some((_, access)) => *access = (*access).max(grant.access),
                None => roots.push((grant.path.clone(), grant.access)),
            }
        }
        roots
    }

    /// Strongest access this scope has at `path`, if the path is under a root.
    pub fn access_at(&self, path: &Path) -> Option<RootAccess> {
        if self.full_access {
            return Some(RootAccess::Exec);
        }
        let target = self.absolute(path);
        let target = normalize(&target);
        self.roots().into_iter().fold(None, |best, (root, access)| {
            if within(&target, &normalize(&root)) {
                Some(best.map_or(access, |current: RootAccess| current.max(access)))
            } else {
                best
            }
        })
    }

    /// Require `need` access at `path`.
    pub fn check(&self, path: &Path, need: RootAccess) -> Result<(), ScopeDenied> {
        if self.full_access {
            return Ok(());
        }
        match self.access_at(path) {
            Some(access) if access.allows(need) => Ok(()),
            _ => Err(ScopeDenied {
                path: self.absolute(path),
                need,
                roots: self.roots().into_iter().map(|(path, _)| path).collect(),
            }),
        }
    }

    fn absolute(&self, path: &Path) -> PathBuf {
        if path.is_absolute() {
            path.to_path_buf()
        } else {
            self.primary.join(path)
        }
    }
}

/// Lexical normalization: drop `.`, resolve `..`, lowercase every component on
/// Windows (its paths are case-insensitive).
pub fn normalize(path: &Path) -> Vec<String> {
    let mut parts: Vec<String> = Vec::new();
    for component in path.components() {
        match component {
            Component::Prefix(prefix) => {
                parts.push(fold(prefix.as_os_str().to_string_lossy().as_ref()))
            }
            Component::RootDir => parts.push("/".to_string()),
            Component::CurDir => {}
            Component::ParentDir => {
                if parts.last().map(|part| part != "/").unwrap_or(false) {
                    parts.pop();
                }
            }
            Component::Normal(segment) => parts.push(fold(segment.to_string_lossy().as_ref())),
        }
    }
    parts
}

/// `target` is `root` or sits inside it.
pub fn within(target: &[String], root: &[String]) -> bool {
    if root.is_empty() || target.len() < root.len() {
        return false;
    }
    target.iter().zip(root.iter()).all(|(a, b)| a == b)
}

fn fold(segment: &str) -> String {
    if cfg!(windows) {
        segment.to_ascii_lowercase()
    } else {
        segment.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo() -> PathBuf {
        if cfg!(windows) {
            PathBuf::from("C:/work/repo")
        } else {
            PathBuf::from("/work/repo")
        }
    }

    fn sibling() -> PathBuf {
        if cfg!(windows) {
            PathBuf::from("C:/work/other")
        } else {
            PathBuf::from("/work/other")
        }
    }

    #[test]
    fn primary_allows_itself_and_children() {
        let scope = WorkspaceScope::new(repo());
        assert!(scope.check(&repo(), RootAccess::Write).is_ok());
        assert!(scope
            .check(&repo().join("src").join("main.rs"), RootAccess::Write)
            .is_ok());
    }

    #[test]
    fn a_sibling_is_denied_without_a_grant() {
        let scope = WorkspaceScope::new(repo());
        let error = scope
            .check(&sibling().join("file.txt"), RootAccess::Read)
            .unwrap_err();
        assert!(error.to_string().contains("outside the workspace scope"));
    }

    #[test]
    fn parent_dir_cannot_escape_the_primary() {
        let scope = WorkspaceScope::new(repo().join("nested"));
        assert!(scope
            .check(Path::new("../../other/file.txt"), RootAccess::Read)
            .is_err());
    }

    #[test]
    fn a_grant_allows_only_its_access_level() {
        let scope = WorkspaceScope::new(repo()).with_grants([RootGrant::new(
            "g1",
            sibling(),
            RootAccess::Read,
        )]);
        let target = sibling().join("notes.md");
        assert!(scope.check(&target, RootAccess::Read).is_ok());
        assert!(scope.check(&target, RootAccess::Write).is_err());
        assert!(scope.check(&target, RootAccess::Exec).is_err());
    }

    #[test]
    fn write_and_exec_grants_imply_read() {
        let write = WorkspaceScope::new(repo()).with_grants([RootGrant::new(
            "w",
            sibling(),
            RootAccess::Write,
        )]);
        assert!(write.check(&sibling().join("a"), RootAccess::Read).is_ok());
        assert!(write.check(&sibling().join("a"), RootAccess::Write).is_ok());
        assert!(write.check(&sibling().join("a"), RootAccess::Exec).is_err());

        let exec = WorkspaceScope::new(repo()).with_grants([RootGrant::new(
            "x",
            sibling(),
            RootAccess::Exec,
        )]);
        assert!(exec.check(&sibling().join("a"), RootAccess::Exec).is_ok());
    }

    #[test]
    fn overlapping_grants_take_the_strongest() {
        let scope = WorkspaceScope::new(repo()).with_grants([
            RootGrant::new("r", sibling(), RootAccess::Read),
            RootGrant::new("w", sibling().join("sub"), RootAccess::Write),
        ]);
        assert_eq!(
            scope.access_at(&sibling().join("sub").join("x")),
            Some(RootAccess::Write)
        );
        assert_eq!(
            scope.access_at(&sibling().join("x")),
            Some(RootAccess::Read)
        );
    }

    #[test]
    fn full_access_allows_anything() {
        let scope = WorkspaceScope::new(repo()).with_full_access(true);
        assert!(scope
            .check(Path::new("/etc/hosts"), RootAccess::Exec)
            .is_ok());
        assert!(scope.check(&sibling(), RootAccess::Exec).is_ok());
    }

    #[test]
    fn relative_paths_resolve_against_the_primary() {
        let scope = WorkspaceScope::new(repo());
        assert!(scope
            .check(Path::new("src/lib.rs"), RootAccess::Read)
            .is_ok());
        assert!(scope
            .check(Path::new("../other/x"), RootAccess::Read)
            .is_err());
    }

    #[cfg(windows)]
    #[test]
    fn windows_paths_compare_case_insensitively() {
        let scope = WorkspaceScope::new("C:/Work/Repo");
        assert!(scope
            .check(Path::new("c:\\work\\repo\\SRC\\Main.rs"), RootAccess::Read)
            .is_ok());
    }

    #[test]
    fn parse_and_display_access() {
        assert_eq!(RootAccess::parse("WRITE"), Some(RootAccess::Write));
        assert_eq!(RootAccess::parse("nope"), None);
        assert_eq!(RootAccess::Exec.as_str(), "exec");
        assert!(RootAccess::Exec.allows(RootAccess::Read));
    }
}
