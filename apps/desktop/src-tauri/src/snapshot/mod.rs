pub mod fs;
pub mod git;

use serde::{Deserialize, Serialize};

// ── Snapshot Types ────────────────────────────────────────────────────────────

/// Uniquely identifies a workspace snapshot so it can be restored later.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SnapshotHandle {
    /// Human-readable label (e.g. "before_apply_patch").
    pub label: String,
    /// Internal key used by the backend (git stash ref or backup directory path).
    pub key: String,
    /// Which backend created this handle.
    pub backend: SnapshotBackend,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum SnapshotBackend {
    /// Git stash — fast and integrates with version history.
    Git,
    /// File-system copy into `.haru/backups/` — works in any repo.
    FileSystem,
}

// ── Snapshot Manager ──────────────────────────────────────────────────────────

/// Saves a snapshot before a risky operation and restores it on failure.
///
/// Strategy:
/// 1. Attempt Git backend first (preferred — zero disk overhead for unchanged files).
/// 2. Fall back to the filesystem backend if Git is unavailable or returns an error.
pub struct SnapshotManager {
    project_root: String,
    /// Directory for filesystem backups. `None` keeps the legacy in-project
    /// location (only used by non-production paths); production callers pass
    /// `{app_data}/snapshots` via `with_backup_base`.
    backup_base: Option<std::path::PathBuf>,
}

impl SnapshotManager {
    pub fn new(project_root: &str) -> Self {
        SnapshotManager {
            project_root: project_root.to_string(),
            backup_base: None,
        }
    }

    /// Production entry point: filesystem backups go under `backup_base`
    /// (the OS appdata dir), never into the project root.
    pub fn with_backup_base(project_root: &str, backup_base: std::path::PathBuf) -> Self {
        SnapshotManager {
            project_root: project_root.to_string(),
            backup_base: Some(backup_base),
        }
    }

    /// Creates a snapshot and returns a handle that can later be passed to `restore`.
    pub fn save(&self, label: &str) -> Result<SnapshotHandle, String> {
        // Try Git first.
        match git::stash_save(&self.project_root, label) {
            Ok(key) => {
                return Ok(SnapshotHandle {
                    label: label.to_string(),
                    key,
                    backend: SnapshotBackend::Git,
                });
            }
            Err(e) => {
                tracing::warn!(
                    "Git snapshot failed ({}), falling back to filesystem backup.",
                    e
                );
            }
        }

        // Fallback: file-system copy.
        let backup_base = match &self.backup_base {
            Some(base) => base.clone(),
            None => std::path::Path::new(&self.project_root)
                .join(".haru")
                .join("backups"),
        };
        let key = fs::backup_files(&self.project_root, &backup_base, label)?;
        Ok(SnapshotHandle {
            label: label.to_string(),
            key,
            backend: SnapshotBackend::FileSystem,
        })
    }

    /// Restores the workspace to the state recorded in `handle`.
    pub fn restore(&self, handle: &SnapshotHandle) -> Result<(), String> {
        match handle.backend {
            SnapshotBackend::Git => git::stash_pop(&self.project_root, &handle.key),
            SnapshotBackend::FileSystem => fs::restore_backup(&self.project_root, &handle.key),
        }
    }

    /// Discards a snapshot (e.g. after successful validation — no rollback needed).
    pub fn discard(&self, handle: &SnapshotHandle) -> Result<(), String> {
        match handle.backend {
            SnapshotBackend::Git => git::stash_drop(&self.project_root, &handle.key),
            SnapshotBackend::FileSystem => fs::delete_backup(&handle.key),
        }
    }
}
