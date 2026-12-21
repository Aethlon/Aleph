//! Agent-edit snapshots and session revert.
//!
//! Before a file write, `maybe_snapshot_before_write` copies the current
//! content into `{app_data}/reverts/{session_id}/` and records the mapping in
//! `index.tsv`. `revert_session` replays that index to restore the files.
//! Everything is best-effort (sync `std::fs`) and never fails the caller.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use tauri::{AppHandle, Manager};

/// Root directory holding per-session revert snapshots.
fn reverts_root(app_handle: &AppHandle) -> PathBuf {
    app_handle
        .path()
        .app_data_dir()
        .map(|dir| dir.join("reverts"))
        .unwrap_or_else(|_| PathBuf::from(".").join("reverts"))
}

/// Resolve `path` (absolute or relative to `dir`) to an absolute path.
fn resolve_source_path(dir: &str, path: &str) -> PathBuf {
    let p = Path::new(path);
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        Path::new(dir).join(p)
    }
}

/// Turn `path` into a filesystem-safe relative name for the snapshot store:
/// strip the `dir` prefix, then replace separators and illegal characters.
fn safe_relative_name(dir: &str, path: &str) -> String {
    let p = Path::new(path);
    let rel = if p.is_absolute() {
        p.strip_prefix(dir).unwrap_or(p)
    } else {
        p
    };
    let sanitized: String = rel
        .to_string_lossy()
        .chars()
        .map(|c| match c {
            '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c => c,
        })
        .collect();
    if sanitized.is_empty() {
        "snapshot".to_string()
    } else {
        sanitized
    }
}

/// Snapshot `path` before an agent write, if the file exists. Best-effort:
/// failures are logged and never propagate to the caller.
pub fn maybe_snapshot_before_write(
    app_handle: &AppHandle,
    dir: &str,
    session_id: &str,
    path: &str,
) {
    let source = resolve_source_path(dir, path);
    if !source.is_file() {
        return;
    }

    let session_dir = reverts_root(app_handle).join(session_id);
    let snapshot_path = session_dir.join(safe_relative_name(dir, path));
    if let Some(parent) = snapshot_path.parent() {
        if let Err(e) = fs::create_dir_all(parent) {
            tracing::warn!(
                "snapshot dir create failed ({}): {}",
                snapshot_path.display(),
                e
            );
            return;
        }
    }
    if let Err(e) = fs::copy(&source, &snapshot_path) {
        tracing::warn!(
            "snapshot copy failed for {} ({}): {}",
            path,
            snapshot_path.display(),
            e
        );
        return;
    }

    // Record the mapping: original path -> snapshot absolute path.
    let index = session_dir.join("index.tsv");
    if let Ok(mut file) = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&index)
    {
        let _ = writeln!(file, "{}\t{}", path, snapshot_path.to_string_lossy());
    }
}

/// One file's before/after text for a thread that ran in the project checkout.
#[derive(serde::Serialize)]
pub struct SnapshotSource {
    pub path: String,
    pub original: Option<String>,
    pub current: Option<String>,
    pub binary: bool,
    pub too_large: bool,
}

fn display_path(dir: &str, path: &str) -> String {
    let value = Path::new(path);
    if value.is_absolute() {
        value
            .strip_prefix(dir)
            .unwrap_or(value)
            .to_string_lossy()
            .replace('\\', "/")
    } else {
        path.replace('\\', "/")
    }
}

fn looks_binary(bytes: &[u8]) -> bool {
    bytes.iter().take(8192).any(|b| *b == 0)
}

/// Snapshot pairs for an inline review: for every file the session wrote, the
/// first pre-write snapshot plus the current content. `extra_paths` covers files
/// created by the agent (there is no pre-write snapshot for those).
pub fn snapshot_sources(
    app_handle: &AppHandle,
    dir: &str,
    session_id: &str,
    extra_paths: &[String],
) -> Result<Vec<SnapshotSource>, String> {
    use std::collections::HashSet;

    let root = Path::new(dir);
    let root_canon = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let mut seen = HashSet::new();
    let mut entries: Vec<(String, Option<PathBuf>)> = Vec::new();

    let index = reverts_root(app_handle).join(session_id).join("index.tsv");
    if let Ok(content) = fs::read_to_string(&index) {
        for line in content.lines() {
            let Some((original, snapshot)) = line.split_once('\t') else {
                continue;
            };
            let display = display_path(dir, original);
            // Keep the first snapshot: a path can be snapshotted before every
            // write, and the first one is the true pre-run state.
            if seen.insert(display.clone()) {
                entries.push((display, Some(PathBuf::from(snapshot))));
            }
        }
    }

    for extra in extra_paths {
        let display = display_path(dir, extra);
        if seen.insert(display.clone()) {
            entries.push((display, None));
        }
    }

    entries.sort_by(|a, b| a.0.cmp(&b.0));
    let mut out = Vec::with_capacity(entries.len());
    for (display, snapshot) in entries {
        let current_path = resolve_source_path(dir, &display);
        let allowed = match fs::canonicalize(&current_path) {
            Ok(path) => path.starts_with(&root_canon),
            Err(_) => !current_path.exists(),
        };
        if !allowed {
            continue;
        }
        let original_bytes = snapshot.as_ref().and_then(|path| fs::read(path).ok());
        let current_bytes = fs::read(&current_path).ok();
        let binary = original_bytes
            .as_ref()
            .map(|bytes| looks_binary(bytes))
            .unwrap_or(false)
            || current_bytes
                .as_ref()
                .map(|bytes| looks_binary(bytes))
                .unwrap_or(false);
        let too_large = original_bytes
            .as_ref()
            .map(|bytes| bytes.len() > 1_000_000)
            .unwrap_or(false)
            || current_bytes
                .as_ref()
                .map(|bytes| bytes.len() > 1_000_000)
                .unwrap_or(false);
        out.push(SnapshotSource {
            path: display,
            original: original_bytes.and_then(|bytes| String::from_utf8(bytes).ok()),
            current: current_bytes.and_then(|bytes| String::from_utf8(bytes).ok()),
            binary,
            too_large,
        });
    }
    Ok(out)
}

/// Restore every snapshotted file for the session. Returns the number of
/// files restored; per-file failures are reported but do not abort.
pub fn revert_session(
    app_handle: &AppHandle,
    dir: &str,
    session_id: &str,
) -> Result<usize, String> {
    let index = reverts_root(app_handle).join(session_id).join("index.tsv");
    let content = fs::read_to_string(&index)
        .map_err(|e| format!("no revert index for session {}: {}", session_id, e))?;

    let mut restored = 0usize;
    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        let Some((original, snapshot)) = line.split_once('\t') else {
            continue;
        };
        let snapshot_path = PathBuf::from(snapshot);
        let dest = resolve_source_path(dir, original);
        if let Some(parent) = dest.parent() {
            let _ = fs::create_dir_all(parent);
        }
        match fs::copy(&snapshot_path, &dest) {
            Ok(_) => restored += 1,
            Err(e) => tracing::warn!("revert restore failed for {}: {}", original, e),
        }
    }
    Ok(restored)
}

/// Tauri commands for harness revert.
pub mod commands {
    use super::*;

    /// Revert a session's agent edits from snapshots: `{restored: n}`.
    #[tauri::command]
    pub async fn harness_revert(
        app_handle: AppHandle,
        dir: String,
        session_id: String,
    ) -> Result<serde_json::Value, String> {
        tauri::async_runtime::spawn_blocking(move || {
            let restored = revert_session(&app_handle, &dir, &session_id)?;
            Ok(serde_json::json!({ "restored": restored }))
        })
        .await
        .map_err(|e| format!("harness_revert join failed: {}", e))?
    }

    /// Before/after content for an inline review of a project-checkout thread.
    #[tauri::command]
    pub async fn harness_snapshot_sources(
        app_handle: AppHandle,
        dir: String,
        session_id: String,
        extra_paths: Option<Vec<String>>,
    ) -> Result<Vec<SnapshotSource>, String> {
        tauri::async_runtime::spawn_blocking(move || {
            snapshot_sources(
                &app_handle,
                &dir,
                &session_id,
                &extra_paths.unwrap_or_default(),
            )
        })
        .await
        .map_err(|e| format!("harness_snapshot_sources join failed: {}", e))?
    }
}
