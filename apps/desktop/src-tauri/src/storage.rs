//! Local storage accounting and cleanup for the Settings → Storage tab.
//!
//! Everything HARU writes lives in three places: the app-data directory (per
//! project databases, the global DB, and isolated worktrees), `~/.haru`
//! (configuration, extensions, and rotated logs), and `<project>/.haru`
//! (attachments, components, prototypes, and notes). The report returns those
//! buckets separately so the bar can explain what is actually large.

use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::Manager;

#[derive(Debug, Clone, Serialize)]
pub struct StorageEntry {
    pub id: String,
    pub label: String,
    pub bytes: u64,
    pub path: String,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct StorageReport {
    pub total_bytes: u64,
    pub entries: Vec<StorageEntry>,
    pub log_path: String,
    pub app_data_path: String,
    /// Wall-clock time of the scan. Cached responses keep the original time.
    pub measured_at_ms: i64,
    /// True when this was served from the short-lived report cache.
    pub from_cache: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct StorageCleanResult {
    pub freed_bytes: u64,
    pub removed_logs: usize,
    pub vacuumed_databases: usize,
}

// Settings can be opened/closed repeatedly; a short cache keeps that cheap
// without making Refresh or cleanup lie. The key includes the project list, and
// storage_clean clears the entry.
const REPORT_CACHE_TTL: Duration = Duration::from_secs(60);

#[derive(Clone)]
struct CachedReport {
    at: Instant,
    key: String,
    report: StorageReport,
}

static REPORT_CACHE: Mutex<Option<CachedReport>> = Mutex::new(None);

fn invalidate_report_cache() {
    if let Ok(mut cache) = REPORT_CACHE.lock() {
        *cache = None;
    }
}

fn report_cache_key(project_dirs: &[String]) -> String {
    let mut dirs: Vec<&str> = project_dirs.iter().map(String::as_str).collect();
    dirs.sort_unstable();
    dirs.dedup();
    dirs.join("\n")
}

#[derive(Debug, Clone)]
struct StoragePaths {
    data: PathBuf,
    haru: PathBuf,
    logs: PathBuf,
}

impl StoragePaths {
    fn from_app(app: &tauri::AppHandle) -> Result<Self, String> {
        Ok(Self {
            data: app.path().app_data_dir().map_err(|e| e.to_string())?,
            haru: crate::first_run::haru_dir(),
            logs: crate::logging::log_directory(),
        })
    }
}

/// Recursive size with explicit errors. A missing path is a known "0 bytes";
/// an unreadable existing path is an error, never a silent zero.
fn directory_size(path: &Path) -> Result<u64, String> {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(format!("measure {}: {error}", path.display())),
    };
    if meta.file_type().is_symlink() {
        return Ok(0);
    }
    if meta.is_file() {
        return Ok(meta.len());
    }
    if !meta.is_dir() {
        return Ok(0);
    }
    let entries = std::fs::read_dir(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    let mut total = 0u64;
    for entry in entries {
        let entry = entry.map_err(|e| format!("read {}: {e}", path.display()))?;
        // Worktrees share node_modules/.venv by junction. Following those would
        // charge the same dependency tree to every checkout.
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if matches!(name.as_ref(), "node_modules" | ".venv" | "venv") {
            continue;
        }
        total = total.saturating_add(directory_size(&entry.path())?);
    }
    Ok(total)
}

fn entry(id: &str, label: &str, path: &Path, bytes: u64, detail: String) -> StorageEntry {
    StorageEntry {
        id: id.to_string(),
        label: label.to_string(),
        bytes,
        path: path.to_string_lossy().to_string(),
        detail,
    }
}

fn projects_artifacts(project_dirs: &[String]) -> Result<(u64, usize, PathBuf), String> {
    let mut total = 0u64;
    let mut counted = 0;
    let mut first: Option<PathBuf> = None;
    let mut dirs: Vec<&String> = project_dirs.iter().collect();
    dirs.sort_unstable();
    dirs.dedup();
    for dir in dirs {
        let haru = Path::new(dir).join(".haru");
        if !haru.is_dir() {
            continue;
        }
        counted += 1;
        if first.is_none() {
            first = Some(haru.clone());
        }
        total = total.saturating_add(directory_size(&haru)?);
    }
    Ok((total, counted, first.unwrap_or_default()))
}

/// `~/.haru` minus the logs directory. When logs live under `~/.haru`, scan the
/// sibling entries once instead of scanning all of `~/.haru` and subtracting a
/// second scan of the logs tree.
fn haru_config_size(haru: &Path, logs: &Path) -> Result<u64, String> {
    if !logs.starts_with(haru) || logs == haru {
        return directory_size(haru);
    }
    let entries = match std::fs::read_dir(haru) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(format!("read {}: {error}", haru.display())),
    };
    let mut total = 0u64;
    for entry in entries {
        let entry = entry.map_err(|e| format!("read {}: {e}", haru.display()))?;
        if entry.path() == logs {
            continue;
        }
        total = total.saturating_add(directory_size(&entry.path())?);
    }
    Ok(total)
}

/// Everything in app-data that is not one of the three known DB/worktree roots.
/// This avoids walking projects/ and worktrees twice just to subtract them from
/// a whole-directory total.
fn other_app_data_size(data: &Path) -> Result<u64, String> {
    let entries = match std::fs::read_dir(data) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(format!("read {}: {error}", data.display())),
    };
    let mut total = 0u64;
    for entry in entries {
        let entry = entry.map_err(|e| format!("read {}: {e}", data.display()))?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if matches!(name.as_ref(), "projects" | "global" | "worktrees") {
            continue;
        }
        total = total.saturating_add(directory_size(&entry.path())?);
    }
    Ok(total)
}

fn build_report(paths: &StoragePaths, project_dirs: &[String]) -> Result<StorageReport, String> {
    let project_databases = directory_size(&paths.data.join("projects"))?;
    let global_database = directory_size(&paths.data.join("global"))?;
    let worktrees = directory_size(&paths.data.join("worktrees"))?;
    let cache = other_app_data_size(&paths.data)?;

    let logs_bytes = directory_size(&paths.logs)?;
    let config = haru_config_size(&paths.haru, &paths.logs)?;

    let (project_bytes, project_count, project_artifact_path) = projects_artifacts(project_dirs)?;
    let project_artifact_path = if project_artifact_path.as_os_str().is_empty() {
        paths.haru.clone()
    } else {
        project_artifact_path
    };

    let entries = vec![
        entry(
            "project-databases",
            "Project databases",
            &paths.data.join("projects"),
            project_databases,
            "Per-project SQLite, not the global settings DB: chat_history and agent_events (turns/transcripts), execution/turn-claim and summary tables, index caches such as files/symbols/code_chunks, and memory/Vanta tables. File size only; table contents are not read or logged."
                .to_string(),
        ),
        entry(
            "global-database",
            "Global database",
            &paths.data.join("global"),
            global_database,
            "Cross-project SQLite, distinct from per-project data: harness_runs/harness_turn_items projections, thread/worktree/checkpoint metadata, scheduled_tasks, supervision, shared_memories, permission_rules, and credential records (provider/SCM/remote tokens are stored encrypted). File size only; secrets are not read or logged."
                .to_string(),
        ),
        entry(
            "logs",
            "Logs",
            &paths.logs,
            logs_bytes,
            "Rotated haru-*.log files from the app and agent runtime. Retention cleanup removes old files here.".to_string(),
        ),
        entry(
            "project-artifacts",
            "Project artifacts",
            &project_artifact_path,
            project_bytes,
            if project_count == 0 {
                "No project .haru folders yet".to_string()
            } else {
                format!(
                    "{project_count} project .haru folder(s): attachments, components, prototypes, and notes. Not part of the SQLite databases."
                )
            },
        ),
        entry(
            "worktrees",
            "Worktrees",
            &paths.data.join("worktrees"),
            worktrees,
            "Isolated thread checkouts. Shared dependency folders (node_modules/.venv) are skipped in this measurement; closing or deleting a thread does not remove its worktree."
                .to_string(),
        ),
        entry(
            "app-data",
            "App data & cache",
            &paths.data,
            cache,
            "Non-database app data outside projects/global/worktrees: tool-output files, browser screenshots, revert snapshots, fonts, telemetry.sqlite, and any other app-data files."
                .to_string(),
        ),
        entry(
            "config",
            "Settings & extensions",
            &paths.haru,
            config,
            "~/.haru config, extension installs, and the language-server registry. Logs are counted separately.".to_string(),
        ),
    ];

    let total_bytes = entries.iter().map(|entry| entry.bytes).sum();
    Ok(StorageReport {
        total_bytes,
        entries,
        log_path: paths.logs.to_string_lossy().to_string(),
        app_data_path: paths.data.to_string_lossy().to_string(),
        measured_at_ms: chrono::Utc::now().timestamp_millis(),
        from_cache: false,
    })
}

#[tauri::command]
pub async fn storage_report(
    app: tauri::AppHandle,
    project_dirs: Vec<String>,
    refresh: Option<bool>,
) -> Result<StorageReport, String> {
    let key = report_cache_key(&project_dirs);
    if refresh.unwrap_or(false) {
        // A forced refresh must not leave a pre-refresh report available if the
        // new scan fails.
        invalidate_report_cache();
    } else if let Ok(cache) = REPORT_CACHE.lock() {
        if let Some(cached) = cache.as_ref() {
            if cached.key == key && cached.at.elapsed() < REPORT_CACHE_TTL {
                let mut report = cached.report.clone();
                report.from_cache = true;
                return Ok(report);
            }
        }
    }

    let paths = StoragePaths::from_app(&app)?;
    let dirs = project_dirs.clone();
    let report = tauri::async_runtime::spawn_blocking(move || build_report(&paths, &dirs))
        .await
        .map_err(|e| format!("storage_report join failed: {e}"))??;

    if let Ok(mut cache) = REPORT_CACHE.lock() {
        *cache = Some(CachedReport {
            at: Instant::now(),
            key,
            report: report.clone(),
        });
    }
    Ok(report)
}

fn log_files_older_than(logs: &Path, cutoff: chrono::DateTime<chrono::Local>) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(logs) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        // The logs directory is ours, but only rotated HARU logs are disposable;
        // a file the user dropped there is not.
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        if !name.starts_with("haru") && !name.ends_with(".log") {
            continue;
        }
        let Ok(modified) = meta.modified() else {
            continue;
        };
        let modified: chrono::DateTime<chrono::Local> = modified.into();
        if modified < cutoff {
            out.push(entry.path());
        }
    }
    out
}

#[tauri::command]
pub async fn storage_clean(
    app: tauri::AppHandle,
    project_dirs: Vec<String>,
    retention_days: u32,
) -> Result<StorageCleanResult, String> {
    let result = tauri::async_runtime::spawn_blocking(move || {
        let logs = crate::logging::log_directory();
        let cutoff = chrono::Local::now() - chrono::Duration::days(retention_days.max(1) as i64);
        let log_before = directory_size(&logs)?;
        let old_logs = log_files_older_than(&logs, cutoff);
        let mut removed_logs = 0;
        for path in old_logs {
            if std::fs::remove_file(&path).is_ok() {
                removed_logs += 1;
            }
        }
        let log_after = directory_size(&logs)?;

        let mut vacuumed_databases = 0;
        let mut db_before = 0u64;
        let mut db_after = 0u64;

        let mut db_paths: Vec<PathBuf> = Vec::new();
        if let Ok(path) = crate::db::get_global_db_path(&app) {
            db_paths.push(path);
        }
        for dir in &project_dirs {
            if let Ok(path) = crate::db::get_db_path(&app, dir) {
                if path.exists() {
                    db_paths.push(path);
                }
            }
        }

        for path in &db_paths {
            if let Ok(meta) = std::fs::metadata(path) {
                db_before = db_before.saturating_add(meta.len());
            }
            for suffix in ["-wal", "-shm"] {
                let sidecar = PathBuf::from(format!("{}{suffix}", path.display()));
                if let Ok(meta) = std::fs::metadata(&sidecar) {
                    db_before = db_before.saturating_add(meta.len());
                }
            }
        }

        for path in &db_paths {
            let Ok(conn) = rusqlite::Connection::open(path) else {
                continue;
            };
            // A WAL file can be larger than the database itself after a long
            // run. Check it in before VACUUM and truncate it after, so the
            // reported freed bytes include it instead of hiding it in the
            // app-data total.
            let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)");
            let vacuumed = conn.execute_batch("VACUUM").is_ok();
            let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)");
            if vacuumed {
                vacuumed_databases += 1;
            }
            if let Ok(meta) = std::fs::metadata(path) {
                db_after = db_after.saturating_add(meta.len());
            }
            // `db_before`/`db_after` only measured the main file. Include the
            // sidecar sizes so the result is not "freed 0 B" while a WAL shrank.
            for suffix in ["-wal", "-shm"] {
                let sidecar = PathBuf::from(format!("{}{suffix}", path.display()));
                if let Ok(meta) = std::fs::metadata(&sidecar) {
                    db_after = db_after.saturating_add(meta.len());
                }
            }
        }

        let freed_logs = log_before.saturating_sub(log_after);
        let freed_db = db_before.saturating_sub(db_after);
        Ok(StorageCleanResult {
            freed_bytes: freed_logs.saturating_add(freed_db),
            removed_logs,
            vacuumed_databases,
        })
    })
    .await
    .map_err(|e| format!("storage_clean join failed: {e}"))?;
    // Cleanup changes both logs and DB sizes; never serve the pre-clean report.
    invalidate_report_cache();
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A disposable directory under the OS temp root; never the user's app data.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(tag: &str) -> Self {
            let path = std::env::temp_dir()
                .join(format!("haru-storage-test-{tag}-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn file(&self, relative: &str, bytes: usize) -> PathBuf {
            let path = self.0.join(relative);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).unwrap();
            }
            std::fs::write(&path, vec![b'x'; bytes]).unwrap();
            path
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn directory_size_counts_files_but_not_shared_dependency_trees() {
        let scratch = Scratch::new("size");
        scratch.file("haru.db", 120);
        scratch.file("attachments/a.png", 80);
        scratch.file("node_modules/pkg/index.js", 10_000);
        assert_eq!(directory_size(&scratch.0).unwrap(), 200);
        // A missing path is a true zero, not an unreadable-path zero.
        assert_eq!(directory_size(&scratch.0.join("missing")).unwrap(), 0);
    }

    #[test]
    fn report_fixture_has_exact_categories_and_distinct_database_buckets() {
        let scratch = Scratch::new("report");
        let data = scratch.0.join("appdata");
        let haru = scratch.0.join("home-haru");
        let logs = haru.join("logs");
        let project = scratch.0.join("project");
        std::fs::create_dir_all(project.join(".haru").join("attachments")).unwrap();

        let project_db = data.join("projects").join("hash").join("haru.db");
        std::fs::create_dir_all(project_db.parent().unwrap()).unwrap();
        let conn = rusqlite::Connection::open(&project_db).unwrap();
        conn.execute_batch("CREATE TABLE agent_events (id INTEGER PRIMARY KEY, payload TEXT);")
            .unwrap();
        drop(conn);

        let global_db = data.join("global").join("haru.db");
        std::fs::create_dir_all(global_db.parent().unwrap()).unwrap();
        let conn = rusqlite::Connection::open(&global_db).unwrap();
        conn.execute_batch("CREATE TABLE provider_credentials (provider TEXT PRIMARY KEY);")
            .unwrap();
        drop(conn);

        scratch.file("appdata/worktrees/thread/src.bin", 100);
        scratch.file("appdata/tool-output/job.log", 50);
        scratch.file("appdata/telemetry.sqlite", 10);
        scratch.file("home-haru/logs/haru-2025-01-01.log", 20);
        scratch.file("home-haru/extensions/ext.js", 30);
        scratch.file("project/.haru/attachments/image.bin", 40);

        let report = build_report(
            &StoragePaths {
                data: data.clone(),
                haru: haru.clone(),
                logs: logs.clone(),
            },
            &[project.to_string_lossy().to_string()],
        )
        .unwrap();

        let bytes = |id: &str| {
            report
                .entries
                .iter()
                .find(|entry| entry.id == id)
                .map(|entry| entry.bytes)
                .unwrap_or_else(|| panic!("missing category {id}"))
        };
        assert_eq!(
            bytes("project-databases"),
            directory_size(&data.join("projects")).unwrap()
        );
        assert_eq!(
            bytes("global-database"),
            directory_size(&data.join("global")).unwrap()
        );
        assert_eq!(bytes("worktrees"), 100);
        assert_eq!(bytes("logs"), 20);
        assert_eq!(bytes("config"), 30);
        assert_eq!(bytes("project-artifacts"), 40);
        assert_eq!(bytes("app-data"), 60);
        assert_eq!(
            report.total_bytes,
            report.entries.iter().map(|entry| entry.bytes).sum::<u64>()
        );
        assert!(report.measured_at_ms > 0);
        assert!(!report.from_cache);
    }

    #[test]
    fn cache_key_ignores_order_and_duplicates() {
        assert_eq!(
            report_cache_key(&["b".to_string(), "a".to_string(), "a".to_string()]),
            "a\nb"
        );
    }

    #[test]
    fn log_cleanup_only_selects_haru_logs() {
        let scratch = Scratch::new("logs");
        let haru_log = scratch.file("haru-2025-01-01.log", 10);
        let other_log = scratch.file("notes.txt", 10);
        let cutoff = chrono::Local::now() + chrono::Duration::days(1);
        let selected = log_files_older_than(&scratch.0, cutoff);
        assert!(selected.contains(&haru_log));
        assert!(!selected.contains(&other_log));
    }
}
