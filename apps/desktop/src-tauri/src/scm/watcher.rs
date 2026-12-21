//! Debounced multi-repository filesystem watcher for SCM status updates.
//!
//! Watches tracked repository working trees (ignoring heavy build artifacts)
//! and emits `scm:repo-updated` to the frontend so repository counts, dirty
//! badges, and open workspace tabs update incrementally without polling.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use lazy_static::lazy_static;
use notify::RecursiveMode;
use notify_debouncer_full::{new_debouncer, DebounceEventResult, Debouncer, FileIdMap};
use parking_lot::Mutex;
use tauri::{AppHandle, Emitter};

lazy_static! {
    static ref WATCHER: Mutex<Option<ScmWatcherHandle>> = Mutex::new(None);
}

struct ScmWatcherHandle {
    _debouncer: Debouncer<notify::RecommendedWatcher, FileIdMap>,
    watched_paths: HashMap<String, PathBuf>,
}

const IGNORED_COMPONENTS: &[&str] = &[
    "node_modules",
    "target",
    "dist",
    "build",
    ".next",
    ".turbo",
    ".venv",
    ".git/objects",
];

fn should_emit_path(path: &Path) -> bool {
    let s = path.to_string_lossy().replace('\\', "/");
    !IGNORED_COMPONENTS
        .iter()
        .any(|skip| s.contains(&format!("/{skip}/")) || s.ends_with(&format!("/{skip}")))
}

pub fn sync_watched_repositories(app: &AppHandle, repo_paths: &[String]) {
    let desired: HashMap<String, PathBuf> = repo_paths
        .iter()
        .filter_map(|p| {
            let pb = PathBuf::from(p);
            if pb.is_dir() {
                Some((p.clone(), pb))
            } else {
                None
            }
        })
        .collect();

    let mut guard = WATCHER.lock();
    if let Some(ref handle) = *guard {
        let same_keys: HashSet<&String> = handle.watched_paths.keys().collect();
        let next_keys: HashSet<&String> = desired.keys().collect();
        if same_keys == next_keys {
            return;
        }
    }

    // Rebuild debouncer cleanly with the current tracked repo set
    let app_clone = app.clone();
    let repo_list: Vec<String> = desired.keys().cloned().collect();
    let shared_repos = Arc::new(repo_list);

    let debouncer_res = new_debouncer(
        Duration::from_millis(450),
        None,
        move |res: DebounceEventResult| {
            if let Ok(events) = res {
                let mut dirty_repos = HashSet::new();
                for ev in events {
                    if !ev.paths.iter().any(|p| should_emit_path(p)) {
                        continue;
                    }
                    for p in &ev.paths {
                        let p_str = p.to_string_lossy().replace('\\', "/");
                        for repo_root in shared_repos.iter() {
                            let norm = repo_root.replace('\\', "/");
                            if p_str.starts_with(&norm) {
                                dirty_repos.insert(repo_root.clone());
                            }
                        }
                    }
                }
                for repo_path in dirty_repos {
                    let _ = app_clone.emit(
                        "scm:repo-updated",
                        serde_json::json!({ "repoPath": repo_path }),
                    );
                }
            }
        },
    );

    if let Ok(mut debouncer) = debouncer_res {
        use notify_debouncer_full::notify::Watcher;
        for pb in desired.values() {
            let _ = debouncer.watcher().watch(pb, RecursiveMode::Recursive);
        }
        *guard = Some(ScmWatcherHandle {
            _debouncer: debouncer,
            watched_paths: desired,
        });
    }
}
