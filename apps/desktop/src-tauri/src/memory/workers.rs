//! Real background workers for the HARU memory system.
//!
//! Each worker is an isolated tokio task with a fixed interval. A panic or
//! error inside one tick is contained (logged, never propagated) and the loop
//! resumes on its next tick. Every loop polls `crate::shutdown::is_shutting_down()`
//! for a graceful exit, and `shutdown()` aborts all handles for a hard stop.

use std::path::Path;
use std::time::Duration;
use tauri::async_runtime::JoinHandle;
use tauri::AppHandle;
use tauri::Manager;

const REFLECTION_INTERVAL_SECS: u64 = 120;
const GRAPH_OPTIMIZER_INTERVAL_SECS: u64 = 300;
const CACHE_CLEANUP_INTERVAL_SECS: u64 = 600;
const RANKING_OPTIMIZER_INTERVAL_SECS: u64 = 900;

/// Repo snapshots older than this are refreshed by the reflection worker.
const SNAPSHOT_STALE_MS: i64 = 30 * 60 * 1000;
/// Temp files under `{app_data}/tool-output` older than this are removed.
const TOOL_OUTPUT_MAX_AGE: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// Owns the handle of every spawned worker task.
pub struct BackgroundWorkerSupervisor {
    pub handles: Vec<JoinHandle<()>>,
}

impl BackgroundWorkerSupervisor {
    /// Spawn all background workers. Each worker gets its own clone of the
    /// app handle for DB access and exits when the global shutdown flag flips.
    pub fn start_all(app_handle: AppHandle) -> Self {
        tracing::info!("Starting HARU background workers");

        // Degraded-mode self-heal: probe every known project DB (plus the
        // user-global DB) once so corruption is quarantined as
        // `haru.db.corrupt-<ts>.bak` and the schema rebuilt through the
        // existing init path. Failures here leave the system in tracked
        // degraded mode (`memory_health` command).
        //
        // This used to run inline on the Tauri setup thread, so first paint
        // waited for every project's DB to be probed. The workers below sleep
        // for minutes before their first tick, which leaves ample time for the
        // probe to win the race, so it now runs detached on the blocking pool.
        // The task is deliberately not stored in `handles`: the supervisor's
        // lifetime (and `shutdown()`) covers the periodic workers, while this
        // is a one-shot that finishes on its own.
        {
            let app = app_handle.clone();
            tauri::async_runtime::spawn_blocking(move || {
                let started = std::time::Instant::now();
                let dirs = project_dirs();
                let project_count = dirs.len();
                let mut probed = 0usize;
                for dir in &dirs {
                    if crate::shutdown::is_shutting_down() {
                        break;
                    }
                    // One bad project must never stop the probe for the rest.
                    // `probe_and_recover` reports its own errors, so the only
                    // failure left to surface here is a panic.
                    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        super::health::probe_and_recover(&app, dir);
                    }));
                    if outcome.is_err() {
                        tracing::warn!(
                            target: "haru::memory",
                            project = %dir,
                            "background DB probe panicked; continuing with remaining projects"
                        );
                        continue;
                    }
                    probed += 1;
                }
                if !crate::shutdown::is_shutting_down() {
                    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        super::health::probe_global_and_recover(&app);
                    }));
                    if outcome.is_err() {
                        tracing::warn!(
                            target: "haru::memory",
                            "background user-global DB probe panicked"
                        );
                    }
                }
                // The probe needed one connection per project, not a pool per
                // project for the rest of the session: a pooled connection
                // carries a large page cache and mmap window. Keep the pools of
                // projects that are open right now; everything else is rebuilt
                // on demand. Checked-out connections keep working until they
                // are returned, so this cannot close one under a caller.
                let keep: Vec<String> = crate::vanta::service::global_registry()
                    .dirs()
                    .iter()
                    .map(|dir| crate::db::project_pool_key(dir))
                    .collect();
                let evicted = crate::db::evict_project_pools_except(&keep);
                tracing::info!(
                    projects = project_count,
                    probed,
                    evicted_pools = evicted,
                    elapsed_ms = started.elapsed().as_millis() as u64,
                    "Background DB probe/recover finished"
                );
            });
        }

        let mut handles = Vec::new();

        // 1. Reflection worker — idle-time repo snapshot + graph refresh.
        let app = app_handle.clone();
        handles.push(tauri::async_runtime::spawn(async move {
            loop {
                if crate::shutdown::is_shutting_down() {
                    break;
                }
                tokio::time::sleep(Duration::from_secs(REFLECTION_INTERVAL_SECS)).await;
                if crate::shutdown::is_shutting_down() {
                    break;
                }
                run_tick("reflection", || reflection_tick(&app));
            }
        }));

        // 2. Graph optimizer worker — rebuild empty knowledge graphs.
        let app = app_handle.clone();
        handles.push(tauri::async_runtime::spawn(async move {
            loop {
                if crate::shutdown::is_shutting_down() {
                    break;
                }
                tokio::time::sleep(Duration::from_secs(GRAPH_OPTIMIZER_INTERVAL_SECS)).await;
                if crate::shutdown::is_shutting_down() {
                    break;
                }
                run_tick("graph_optimizer", || graph_optimizer_tick(&app));
            }
        }));

        // 3. Cache cleanup worker — old logs + stale tool-output temp files.
        let app = app_handle.clone();
        handles.push(tauri::async_runtime::spawn(async move {
            loop {
                if crate::shutdown::is_shutting_down() {
                    break;
                }
                tokio::time::sleep(Duration::from_secs(CACHE_CLEANUP_INTERVAL_SECS)).await;
                if crate::shutdown::is_shutting_down() {
                    break;
                }
                run_tick("cache_cleanup", || cache_cleanup_tick(&app));
            }
        }));

        // 4. Ranking optimizer worker — keeps per-repo ranking weights warm.
        let app = app_handle.clone();
        handles.push(tauri::async_runtime::spawn(async move {
            loop {
                if crate::shutdown::is_shutting_down() {
                    break;
                }
                tokio::time::sleep(Duration::from_secs(RANKING_OPTIMIZER_INTERVAL_SECS)).await;
                if crate::shutdown::is_shutting_down() {
                    break;
                }
                run_tick("ranking_optimizer", || ranking_optimizer_tick(&app));
            }
        }));

        tracing::info!("All {} HARU background workers spawned", handles.len());
        Self { handles }
    }

    /// Abort every worker task.
    pub fn shutdown(self) {
        for handle in self.handles {
            handle.abort();
        }
    }
}

/// Run a worker tick inside a catch so a panic kills the tick — not the loop
/// or the app. Worker bodies are synchronous (rusqlite / std::fs), so
/// `catch_unwind` reliably contains them.
fn run_tick(name: &str, body: impl FnOnce()) {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(body));
    if let Err(payload) = result {
        let msg = payload
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| payload.downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "unknown panic".to_string());
        tracing::error!(worker = name, "tick panicked (loop continues): {}", msg);
    }
}

/// Load all known project dirs; returns empty on any failure. Reads the
/// projects JSON synchronously - worker ticks run on tokio runtime threads
/// where `block_on` is not allowed.
fn project_dirs() -> Vec<String> {
    crate::projects::load_all()
        .into_iter()
        .map(|p| p.path)
        .collect()
}

/// The projects the user actually has open: those with a live Vanta service.
///
/// Background maintenance (repo snapshots, Vanta ingest, digests, ranking)
/// used to run for every project ever added. That re-opened a whole Vanta
/// service and a SQLite pool per project on a timer, which is exactly the
/// retention the eviction on project switch is trying to remove. A project
/// that is not open is caught up on the next tick after it is opened; nothing
/// here is user-visible state, only warm caches.
fn active_project_dirs() -> Vec<String> {
    let registry = crate::vanta::service::global_registry();
    let dirs = project_dirs();
    filter_active(dirs, |dir| registry.get(Path::new(dir)).is_some())
}

/// Keep only the project dirs for which `is_active` holds.
fn filter_active(dirs: Vec<String>, is_active: impl Fn(&str) -> bool) -> Vec<String> {
    dirs.into_iter().filter(|dir| is_active(dir)).collect()
}

/// 1. Reflection worker tick: refresh stale repo snapshots and rebuild the
///    knowledge graph in the background so future context builds are fresh.
fn reflection_tick(app: &AppHandle) {
    for dir in active_project_dirs() {
        if crate::shutdown::is_shutting_down() {
            return;
        }
        if let Err(e) = refresh_stale_snapshot(app, &dir) {
            tracing::debug!(project = %dir, "reflection tick: {}", e);
        }
        episode_digest_tick(app, &dir);
    }
}

/// Compact recent task episodes into a long-horizon project digest stored in
/// `conversation_summaries` (session_id = `digest-<dir-hash>`), refreshed at
/// most weekly. Runs every reflection tick but is a cheap DB read when the
/// digest is fresh or few episodes exist.
fn episode_digest_tick(app: &AppHandle, dir: &str) {
    let episodes = crate::agent::harness::list_episodes(app, dir, 30);
    if episodes.len() < 8 {
        return;
    }
    let Ok(conn) = crate::db::get_db_connection(app, dir) else {
        return;
    };
    let digest_session = format!("digest-{}", crate::db::hash_path(dir));
    let now = chrono::Utc::now().timestamp_millis();
    let fresh = conn
        .query_row(
            "SELECT 1 FROM conversation_summaries WHERE session_id = ?1 AND compressed_at > ?2",
            rusqlite::params![digest_session, now - 7 * 24 * 60 * 60 * 1000],
            |_| Ok(1),
        )
        .is_ok();
    if fresh {
        return;
    }

    let mut goals: Vec<String> = Vec::new();
    let mut files: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    let mut lessons: Vec<String> = Vec::new();
    for ep in &episodes {
        if let Some(g) = ep.get("goal").and_then(|v| v.as_str()) {
            goals.push(g.chars().take(160).collect());
        }
        if let Some(fs) = ep.get("files_changed").and_then(|v| v.as_array()) {
            for f in fs {
                if let Some(p) = f.get("path").and_then(|v| v.as_str()) {
                    files.insert(p.to_string());
                }
            }
        }
        if let Some(ls) = ep.get("lessons").and_then(|v| v.as_array()) {
            for l in ls {
                if let Some(s) = l.as_str() {
                    lessons.push(s.chars().take(200).collect());
                }
            }
        }
    }
    if goals.is_empty() {
        return;
    }

    let mut summary = format!("Project digest of {} recent tasks:\n", episodes.len());
    for (i, g) in goals.iter().enumerate().take(15) {
        summary.push_str(&format!("- Task {}: {}\n", i + 1, g));
    }
    if !files.is_empty() {
        let file_list = files.iter().cloned().collect::<Vec<String>>().join(", ");
        summary.push_str(&format!(
            "\nFiles touched ({}): {}\n",
            files.len(),
            file_list
        ));
    }
    if !lessons.is_empty() {
        summary.push_str("\nLessons:\n");
        for l in lessons.iter().take(10) {
            summary.push_str(&format!("- {}\n", l));
        }
    }
    let id = uuid::Uuid::new_v4().to_string();
    let _ = conn.execute(
        "INSERT OR REPLACE INTO conversation_summaries (id, session_id, summary, key_topics, message_count, compressed_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        rusqlite::params![
            id,
            digest_session,
            summary,
            "episodes,digest".to_string(),
            episodes.len() as i64,
            now
        ],
    );
    tracing::info!(project = %dir, "reflection worker: episode digest written ({} episodes)", episodes.len());
}

/// Invalidate a repo snapshot older than 30 minutes and re-ingest the project.
fn refresh_stale_snapshot(app: &AppHandle, dir: &str) -> Result<(), String> {
    let now = chrono::Utc::now().timestamp_millis();
    let stale = match crate::retrieval::repo_snapshot::get_repo_snapshot(app, dir)? {
        Some(snap) => now - snap.built_at >= SNAPSHOT_STALE_MS,
        None => true,
    };
    if !stale {
        return Ok(());
    }
    let _ = crate::retrieval::repo_snapshot::invalidate_repo_snapshot(app, dir);
    let report = crate::vanta::ingest::reindex_project(app, dir)?;
    tracing::info!(
        project = %dir,
        files = report.files_indexed,
        "reflection worker: refreshed stale repo snapshot + vanta index"
    );
    Ok(())
}

/// 2. Vanta optimizer tick: ingest projects whose index is still empty.
///
/// This replaced a tick that built a `graphify` graph and then asked the digest
/// whether the graph had any nodes. The question is the same one — "is there
/// anything here?" — and now it is answered by the index's own shape rather than
/// by a whole extra extraction pass.
fn graph_optimizer_tick(app: &AppHandle) {
    for dir in active_project_dirs() {
        if crate::shutdown::is_shutting_down() {
            return;
        }
        let populated =
            match crate::vanta::service::global_registry().get(std::path::Path::new(&dir)) {
                Some(shared) => shared.lock().index_stats().symbols > 0,
                // Never opened. `reindex_project` opens it, and an unopened service is
                // the same situation as an empty index from here.
                None => false,
            };
        if populated {
            continue;
        }
        match crate::vanta::ingest::reindex_project(app, &dir) {
            Ok(report) => tracing::info!(
                project = %dir,
                files = report.files_indexed,
                "vanta optimizer: ingested an empty index"
            ),
            Err(e) => tracing::debug!(project = %dir, "vanta optimizer: ingest failed: {}", e),
        }
    }
}

/// 3. Cache cleanup tick: purge old log files and stale tool-output temp files.
///    Never touches DB files.
fn cache_cleanup_tick(app: &AppHandle) {
    {
        let log_dir = crate::logging::log_directory();
        let cutoff = chrono::Local::now() - chrono::Duration::days(7);
        let mut removed = 0;
        if let Ok(entries) = std::fs::read_dir(&log_dir) {
            for entry in entries.flatten() {
                if let Ok(metadata) = entry.metadata() {
                    if let Ok(modified) = metadata.modified() {
                        let modified_time: chrono::DateTime<chrono::Local> = modified.into();
                        if modified_time < cutoff && std::fs::remove_file(entry.path()).is_ok() {
                            removed += 1;
                        }
                    }
                }
            }
        }
        if removed > 0 {
            tracing::info!("cache cleanup: removed {} old log files", removed);
        }
    }

    if let Ok(app_data) = app.path().app_data_dir() {
        let tool_output = app_data.join("tool-output");
        if tool_output.is_dir() {
            cleanup_old_temp_files(&tool_output);
        }
    }
}

/// Remove files (and empty dirs) under `dir` older than 7 days, best-effort.
fn cleanup_old_temp_files(dir: &Path) {
    let cutoff = std::time::SystemTime::now() - TOOL_OUTPUT_MAX_AGE;
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut removed = 0;
    for entry in entries.flatten() {
        let path = entry.path();
        let is_old = entry
            .metadata()
            .ok()
            .and_then(|m| m.modified().ok())
            .map(|t| t < cutoff)
            .unwrap_or(false);
        if is_old {
            if path.is_dir() {
                let _ = std::fs::remove_dir_all(&path);
            } else {
                let _ = std::fs::remove_file(&path);
            }
            removed += 1;
        }
    }
    if removed > 0 {
        tracing::info!(
            "cache cleanup: removed {} temp files under tool-output",
            removed
        );
    }
}

/// 4. Ranking optimizer tick: keep per-repo ranking weights present in the DB.
///    Lightweight by design — with no helpful factors it just (re)persists the
///    current (or default) weights so the table stays warm.
fn ranking_optimizer_tick(app: &AppHandle) {
    // Active projects only, for the same reason as the reflection tick: a pool
    // opened for every known project on a timer is the retention the switch
    // eviction removes, re-created behind it.
    for dir in active_project_dirs() {
        if crate::shutdown::is_shutting_down() {
            return;
        }
        if let Ok(conn) = crate::db::get_db_connection(app, &dir) {
            if let Err(e) =
                crate::memory::ranking::TenFactorRanker::tune_weights_for_repo(&conn, &dir, &[])
            {
                tracing::debug!(project = %dir, "ranking optimizer: {}", e);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn background_ticks_only_visit_open_projects() {
        let dirs = vec!["C:/work/open".to_string(), "C:/work/closed".to_string()];
        let active = filter_active(dirs.clone(), |dir| dir == "C:/work/open");
        assert_eq!(active, vec!["C:/work/open".to_string()]);
        // Nothing open: the ticks do nothing instead of touching every project.
        assert!(filter_active(dirs, |_| false).is_empty());
    }
}
