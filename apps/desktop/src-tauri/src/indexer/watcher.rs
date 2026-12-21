use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use parking_lot::Mutex;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tracing::{info, warn};

use super::ignore_stack::{get_ignore_stack, invalidate};

pub fn is_ignored_path(path: &Path) -> bool {
    let ignored_names: &[&str] = &[
        "node_modules",
        ".git",
        ".haru",
        "target",
        "dist",
        "vendor",
        "third_party",
        "thirdparty",
        "build",
        "bin",
        "obj",
        ".idea",
        ".vscode",
        "package-lock.json",
        "cargo.lock",
        // JS/TS ecosystem
        ".next",
        ".nuxt",
        ".svelte-kit",
        ".turbo",
        ".astro",
        ".remix",
        ".vercel",
        // Python
        "__pycache__",
        ".pytest_cache",
        "venv",
        ".venv",
        ".mypy_cache",
        ".ruff_cache",
        // Go
        "go.sum",
        // Rust
        ".cargo",
        // Misc
        "coverage",
        ".cache",
        ".parcel-cache",
        ".terraform",
        ".gradle",
        ".mvn",
        ".angular",
        "yarn-error.log",
        ".eslintcache",
    ];

    for component in path.components() {
        if let std::path::Component::Normal(name) = component {
            if let Some(name_str) = name.to_str() {
                let name_lower = name_str.to_lowercase();
                if ignored_names.iter().any(|&ignored| name_lower == ignored) {
                    return true;
                }
            }
        }
    }

    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        let ignored_exts = [
            "png", "jpg", "jpeg", "gif", "svg", "ico", "webp", "avif", "mp4", "mp3", "wav", "avi",
            "mov", "webm", "pdf", "zip", "tar", "gz", "rar", "7z", "tgz", "exe", "dll", "so",
            "dylib", "bin", "class", "jar", "war", "woff", "woff2", "ttf", "otf", "eot", "db",
            "sqlite", "sqlite3", "pyc", "pyo", "pyd", "min.js", "min.css", "map", "lock",
        ];
        let ext_lower = ext.to_lowercase();
        if ignored_exts.contains(&ext_lower.as_str()) {
            return true;
        }
    }

    false
}

pub fn is_ignored_path_hardcoded(path: &Path) -> bool {
    is_ignored_path(path)
}

/// Debounced file watcher — coalesces rapid bursts of filesystem events
/// (e.g. git checkout, build tool output) into a single callback per file
/// after a quiet period, preventing thread storms in the indexer.
pub struct WorkspaceWatcher {
    _watcher: RecommendedWatcher,
    _debounce_thread: std::thread::JoinHandle<()>,
    shutdown: Arc<AtomicBool>,
}

/// Maximum time to wait for additional events before firing the callback
/// for a given path. This coalesces burst writes.
const DEBOUNCE_MS: u64 = 300;

impl WorkspaceWatcher {
    pub fn start<F>(dir: &str, on_change: F) -> Result<Self, String>
    where
        F: FnMut(PathBuf, bool) + Send + 'static + Clone,
    {
        let path_to_watch = PathBuf::from(dir);
        if !path_to_watch.exists() {
            return Err(format!("Watch directory does not exist: {}", dir));
        }

        // ── Debounce state ──────────────────────────────────────────────
        // pending paths → (is_delete, last_seen_time)
        let pending: Arc<Mutex<HashMap<PathBuf, (bool, Instant)>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let shutdown = Arc::new(AtomicBool::new(false));

        let pending_for_watcher = pending.clone();
        let _shutdown_for_watcher = shutdown.clone();
        let watched_root = dir.to_string();

        let mut watcher = RecommendedWatcher::new(
            move |res: Result<Event, notify::Error>| match res {
                Ok(event) => {
                    let mut ignore = get_ignore_stack(&watched_root);
                    for path in event.paths {
                        if path
                            .file_name()
                            .map(|n| n.eq_ignore_ascii_case(".gitignore"))
                            .unwrap_or(false)
                        {
                            invalidate(&watched_root);
                            ignore = get_ignore_stack(&watched_root);
                        }

                        if ignore.is_ignored(&path) {
                            continue;
                        }

                        match event.kind {
                            EventKind::Remove(_) => {
                                let mut p = pending_for_watcher.lock();
                                p.insert(path, (true, Instant::now()));
                            }
                            EventKind::Modify(_) | EventKind::Create(_) => {
                                let mut p = pending_for_watcher.lock();
                                p.insert(path, (false, Instant::now()));
                            }
                            _ => {}
                        }
                    }
                }
                Err(e) => {
                    warn!("Watcher error: {:?}", e);
                }
            },
            notify::Config::default(),
        )
        .map_err(|e| format!("Failed to initialize recommended watcher: {}", e))?;

        watcher
            .watch(&path_to_watch, RecursiveMode::Recursive)
            .map_err(|e| format!("Failed to watch directory: {}", e))?;

        // ── Debounce thread ─────────────────────────────────────────────
        // Polls the pending map every 50ms and fires callbacks for entries
        // that haven't been touched in DEBOUNCE_MS. This coalesces burst
        // events (e.g. a build tool writing 200 files) into staggered calls.
        let pending_for_thread = pending.clone();
        let shutdown_for_thread = shutdown.clone();
        let mut on_change_thread = on_change.clone();

        let debounce_thread = std::thread::spawn(move || {
            let check_interval = Duration::from_millis(50);
            let debounce = Duration::from_millis(DEBOUNCE_MS);

            while !shutdown_for_thread.load(Ordering::Relaxed) {
                std::thread::sleep(check_interval);

                let ready: Vec<(PathBuf, bool)> = {
                    let mut p = pending_for_thread.lock();
                    let now = Instant::now();
                    let ready_keys: Vec<PathBuf> = p
                        .iter()
                        .filter(|(_, (_, last_seen))| now.duration_since(*last_seen) >= debounce)
                        .map(|(path, _)| path.clone())
                        .collect();

                    ready_keys
                        .iter()
                        .filter_map(|k| p.remove(k).map(|(is_del, _)| (k.clone(), is_del)))
                        .collect()
                };

                for (path, is_delete) in ready {
                    on_change_thread(path, is_delete);
                }
            }

            // Final flush on shutdown
            let remaining: Vec<(PathBuf, bool)> = {
                let mut p = pending_for_thread.lock();
                p.drain()
                    .map(|(path, (is_del, _))| (path, is_del))
                    .collect()
            };
            for (path, is_delete) in remaining {
                on_change_thread(path, is_delete);
            }
        });

        info!(
            "Watcher successfully started for workspace: {} (debounced)",
            dir
        );

        Ok(Self {
            _watcher: watcher,
            _debounce_thread: debounce_thread,
            shutdown,
        })
    }
}

impl Drop for WorkspaceWatcher {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::SeqCst);
    }
}
