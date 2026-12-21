//! Workspace file listing for the explorer tree / quick-open.
//!
//! Exposed Tauri commands:
//!   • `workspace_files` — every visible file, relative, forward-slash, sorted
//!
//! Walking reuses the indexer's ignore stack (`.haru/index.ignore` +
//! `.gitignore` + hardcoded artifact dirs) and prunes ignored directories
//! during descent. Shared with `ws_search` so tree, search, and replace all
//! see the exact same file set.

use std::path::{Path, PathBuf};

use tauri::command;
use walkdir::WalkDir;

use super::ignore_stack::get_ignore_stack;

/// Hard ceiling so a runaway workspace can't freeze the UI.
pub const MAX_WALK_FILES: usize = 50_000;

#[command]
pub async fn workspace_files(project_root: String) -> Result<Vec<String>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let root = crate::shell::strip_unc_prefix(PathBuf::from(&project_root));
        if !root.is_dir() {
            return Err(format!("Project root is not a directory: {}", project_root));
        }
        Ok(collect_candidate_files(&root, MAX_WALK_FILES)
            .iter()
            .map(|p| to_rel_forward(&root, p))
            .collect())
    })
    .await
    .map_err(|e| format!("workspace_files join failed: {}", e))?
}

/// Ignore-aware walk shared by the tree listing and ws_search. Directories
/// matching the ignore stack are never descended into; results are sorted.
pub fn collect_candidate_files(root: &Path, cap: usize) -> Vec<PathBuf> {
    let stack = get_ignore_stack(&root.to_string_lossy());
    let mut out: Vec<PathBuf> = Vec::with_capacity(1024);
    for entry in WalkDir::new(root)
        .follow_links(false)
        .into_iter()
        .filter_entry(|e| {
            e.depth() == 0 || !stack.is_ignored_typed(e.path(), e.file_type().is_dir())
        })
    {
        let Ok(entry) = entry else { continue };
        if entry.file_type().is_dir() {
            continue;
        }
        out.push(entry.into_path());
        if out.len() >= cap {
            break;
        }
    }
    out.sort();
    out
}

/// Relative path with forward slashes (UI contract).
pub fn to_rel_forward(root: &Path, p: &Path) -> String {
    let rel = p.strip_prefix(root).unwrap_or(p);
    rel.to_string_lossy().replace('\\', "/")
}
