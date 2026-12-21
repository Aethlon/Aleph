//! Degraded-mode hardening for the HARU memory system.
//!
//! Three responsibilities:
//! 1. [`guarded_sync`] - run a synchronous memory call off the async turn
//!    path with a 1s budget so a wedged SQLite read can never stall chat.
//! 2. [`probe_and_recover`] - worker-init self-heal: a corrupt project DB is
//!    quarantined as `haru.db.corrupt-<ts>.bak` (plus WAL/SHM sidecars) and
//!    rebuilt through the existing schema init path, loudly logged.
//! 3. Health tracking consumed by the `memory_health` command: ok / degraded
//!    flags plus last error and the backup file a recovery came from.

use parking_lot::Mutex;
use serde::Serialize;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::AppHandle;
use tauri::Manager;

/// Budget for any guarded memory call on the chat/agent turn path.
pub const MEMORY_CALL_TIMEOUT: Duration = Duration::from_secs(1);

/// SQLite error fragments that mean "the file itself is corrupt" (as opposed
/// to locked/missing/busy). Matched case-insensitively against error strings.
const CORRUPTION_MARKERS: [&str; 2] =
    ["database disk image is malformed", "file is not a database"];

/// Cheap catalog read that forces SQLite to touch the file's page structure.
/// Corruption-class damage surfaces here even when opening succeeds.
const PROBE_SQL: &str = "SELECT count(*) FROM sqlite_master";

/// True when an error string indicates corruption of the DB file itself.
pub fn is_corruption_class_error(msg: &str) -> bool {
    let lower = msg.to_ascii_lowercase();
    CORRUPTION_MARKERS
        .iter()
        .any(|marker| lower.contains(marker))
}

// -- Health state (worker/global tracked) -------------------------------

#[derive(Debug, Clone, Default)]
struct HealthInner {
    degraded: bool,
    last_error: Option<String>,
    recovered_from: Option<String>,
}

static HEALTH: Mutex<HealthInner> = Mutex::new(HealthInner {
    degraded: false,
    last_error: None,
    recovered_from: None,
});

/// Health events for [`apply_event`] - kept explicit so the transitions are
/// pure and unit-testable without touching global state.
enum HealthEvent {
    Failed(String),
    Recovered { recovered_from: String },
}

fn apply_event(state: &mut HealthInner, event: HealthEvent) {
    match event {
        HealthEvent::Failed(error) => {
            state.degraded = true;
            state.last_error = Some(error);
        }
        HealthEvent::Recovered { recovered_from } => {
            // The store works again; keep last_error as history but clear the
            // degraded flag. `recovered_from` tells the UI where the old data
            // was quarantined.
            state.degraded = false;
            state.recovered_from = Some(recovered_from);
        }
    }
}

fn record_failure(error: String) {
    apply_event(&mut HEALTH.lock(), HealthEvent::Failed(error));
}

fn record_recovery(recovered_from: String) {
    apply_event(
        &mut HEALTH.lock(),
        HealthEvent::Recovered { recovered_from },
    );
}

/// Serializable health snapshot served by the `memory_health` command.
#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct MemoryHealth {
    pub ok: bool,
    pub degraded: bool,
    pub last_error: Option<String>,
    pub recovered_from: Option<String>,
}

/// Current memory-system health.
pub fn snapshot() -> MemoryHealth {
    let guard = HEALTH.lock();
    MemoryHealth {
        ok: !guard.degraded,
        degraded: guard.degraded,
        last_error: guard.last_error.clone(),
        recovered_from: guard.recovered_from.clone(),
    }
}

/// Tauri command: report memory degraded-mode health.
#[tauri::command]
pub async fn memory_health(_app: tauri::AppHandle) -> Result<MemoryHealth, String> {
    Ok(snapshot())
}

// -- Guarded memory calls (chat-path isolation) ------------------------

/// Run a synchronous memory operation on a blocking thread with a hard 1s
/// budget. Returns `None` when the call timed out or panicked - callers treat
/// that as best-effort degradation and continue. A timed-out closure cannot be
/// cancelled, but it finishes on the blocking pool without blocking the turn.
pub async fn guarded_sync<T>(
    task_name: &'static str,
    body: impl FnOnce() -> T + Send + 'static,
) -> Option<T>
where
    T: Send + 'static,
{
    match tokio::time::timeout(
        MEMORY_CALL_TIMEOUT,
        tauri::async_runtime::spawn_blocking(body),
    )
    .await
    {
        Ok(Ok(value)) => Some(value),
        Ok(Err(join_err)) => {
            tracing::warn!(
                target: "haru::memory",
                task = task_name,
                "memory task join failed: {}",
                join_err
            );
            None
        }
        Err(_) => {
            tracing::warn!(
                target: "haru::memory",
                task = task_name,
                elapsed_s = MEMORY_CALL_TIMEOUT.as_secs_f32(),
                "memory call exceeded its 1s budget - proceeding degraded"
            );
            None
        }
    }
}

// -- Corrupt-DB auto-recovery -------------------------------------------

/// Backup filename for a corrupt DB captured at `unix_ts`.
fn corrupt_db_backup_filename(stem: &str, unix_ts: u64) -> String {
    format!("{stem}.corrupt-{unix_ts}.bak")
}

/// Rename `db_path` (and its `-wal`/`-shm` sidecars) to
/// `<name>.corrupt-<ts>.bak` alongside. Best-effort per file: on Windows a
/// file held open by another connection may refuse the rename; that failure
/// is returned so the caller can log it and stay degraded. Sidecar renames
/// happen BEFORE the main file is re-created to avoid stale-WAL recovery
/// poisoning the fresh database.
fn quarantine_db_file(db_path: &Path, unix_ts: u64) -> Result<String, String> {
    let filename = corrupt_db_backup_filename(
        db_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("haru.db"),
        unix_ts,
    );
    let dest = db_path.with_file_name(&filename);

    // Sidecars first (best-effort): a -wal left behind under the original
    // name would otherwise be replayed into the freshly created DB.
    for suffix in ["-wal", "-shm"] {
        let sidecar = db_path.with_file_name(format!(
            "{}{}",
            db_path.file_name().and_then(|n| n.to_str()).unwrap_or(""),
            suffix
        ));
        if sidecar.exists() {
            let sidecar_bak = db_path.with_file_name(format!("{filename}{suffix}.bak"));
            if let Err(e) = std::fs::rename(&sidecar, &sidecar_bak) {
                tracing::warn!(
                    target: "haru::memory",
                    file = %sidecar.display(),
                    error = %e,
                    "could not quarantine DB sidecar (continuing)"
                );
            }
        }
    }

    std::fs::rename(db_path, &dest).map_err(|e| e.to_string())?;
    Ok(filename)
}

fn unix_timestamp_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Probe one project's unified DB and auto-recover it when the file is
/// corruption-damaged. Called at worker init (before any worker touches the
/// store). Healthy stores return after a cheap catalog read.
pub fn probe_and_recover(app_handle: &AppHandle, dir: &str) {
    // Fast path: pooled open + cheap catalog read both succeed ? healthy.
    if let Ok(conn) = crate::db::get_db_connection(app_handle, dir) {
        if conn
            .query_row(PROBE_SQL, [], |row| row.get::<_, i64>(0))
            .is_ok()
        {
            return;
        }
    }

    // Classify via a raw short-lived connection (no pool caching).
    let Ok(path) = crate::db::get_db_path(app_handle, dir) else {
        return;
    };
    let probe = rusqlite::Connection::open(&path)
        .and_then(|conn| conn.query_row(PROBE_SQL, [], |row| row.get::<_, i64>(0)));
    let Err(probe_err) = probe else {
        // Raw open is fine - whatever failed earlier was transient.
        return;
    };
    let probe_err = probe_err.to_string();
    if !is_corruption_class_error(&probe_err) {
        // Locked/missing/etc.: not healable by recreation, don't destroy data.
        record_failure(probe_err);
        return;
    }

    recover_db_at(app_handle, dir, &path, &probe_err);
}

/// Probe + heal the user-global DB (shared memory lives there too).
pub fn probe_global_and_recover(app_handle: &AppHandle) {
    if let Ok(conn) = crate::db::get_global_db_connection(app_handle) {
        if conn
            .query_row(PROBE_SQL, [], |row| row.get::<_, i64>(0))
            .is_ok()
        {
            return;
        }
    }
    let path = match app_handle.path().app_data_dir() {
        Ok(app_data) => app_data.join("global").join("haru.db"),
        Err(_) => return,
    };
    let probe = rusqlite::Connection::open(&path)
        .and_then(|conn| conn.query_row(PROBE_SQL, [], |row| row.get::<_, i64>(0)));
    let Err(probe_err) = probe else {
        return;
    };
    let probe_err = probe_err.to_string();
    if !is_corruption_class_error(&probe_err) {
        record_failure(probe_err);
        return;
    }
    recover_db_at(app_handle, "__global__", &path, &probe_err);
}

/// Shared recovery: quarantine ? drop poisoned pools ? rebuild via the
/// existing schema/migration init path (`initialize_all_tables` runs inside
/// `get_*_db_connection` when the fresh pool is created).
fn recover_db_at(app_handle: &AppHandle, dir: &str, path: &Path, error: &str) {
    let unix_ts = unix_timestamp_now();
    let backup = match quarantine_db_file(path, unix_ts) {
        Ok(name) => name,
        Err(rename_err) => {
            // Likely held open by another connection (Windows). Stay loud +
            // degraded rather than destroying anything.
            tracing::error!(
                target: "haru::memory",
                db = %path.display(),
                error = %error,
                rename_error = %rename_err,
                "MEMORY DB CORRUPT and could NOT be quarantined - continuing in degraded mode; \
                 close other connections and restart to allow recovery"
            );
            record_failure(format!("{} (quarantine failed: {})", error, rename_err));
            return;
        }
    };

    tracing::error!(
        target: "haru::memory",
        db = %path.display(),
        backup = %backup,
        error = %error,
        "MEMORY DB CORRUPT - quarantined as {}. Rebuilding schema from scratch (degraded until rebuilt)",
        backup
    );
    record_failure(error.to_string());

    // Pooled connections still reference the quarantined inode - evict them
    // so the rebuild creates brand-new handles against the fresh file.
    if dir == "__global__" {
        crate::db::remove_pool("__global__");
    } else {
        crate::db::remove_pool(&crate::db::project_pool_key(dir));
    }

    let reopen = if dir == "__global__" {
        crate::db::get_global_db_connection(app_handle)
    } else {
        crate::db::get_db_connection(app_handle, dir)
    };

    match reopen {
        Ok(conn) => match conn.query_row(PROBE_SQL, [], |row| row.get::<_, i64>(0)) {
            Ok(_) => {
                tracing::error!(
                    target: "haru::memory",
                    backup = %backup,
                    "MEMORY DB rebuilt successfully from empty schema - old copy preserved at backup path"
                );
                record_recovery(backup);
            }
            Err(e) => {
                tracing::error!(
                    target: "haru::memory",
                    backup = %backup,
                    probe_error = %e,
                    "MEMORY DB rebuild did not come up clean - staying degraded"
                );
                record_failure(format!("rebuild probe failed: {}", e));
            }
        },
        Err(rebuild_err) => {
            tracing::error!(
                target: "haru::memory",
                backup = %backup,
                rebuild_error = %rebuild_err,
                "MEMORY DB schema rebuild FAILED - continuing degraded"
            );
            record_failure(format!("{} (rebuild failed: {})", error, rebuild_err));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corruption_classifier_matches_known_sqlite_damage() {
        assert!(is_corruption_class_error(
            "database disk image is malformed"
        ));
        assert!(is_corruption_class_error("file is not a database"));
        // Case-insensitive + embedded in longer messages.
        assert!(is_corruption_class_error(
            "Database Disk Image Is Malformed (11)"
        ));
        assert!(is_corruption_class_error(
            "SQLite error 26: file is not a database"
        ));
    }

    #[test]
    fn corruption_classifier_rejects_transient_errors() {
        assert!(!is_corruption_class_error("database is locked"));
        assert!(!is_corruption_class_error("unable to open database file"));
        assert!(!is_corruption_class_error("no such table: knowledge_facts"));
        assert!(!is_corruption_class_error(""));
    }

    #[test]
    fn corrupt_db_backup_filename_format() {
        assert_eq!(
            corrupt_db_backup_filename("haru.db", 1724688000),
            "haru.db.corrupt-1724688000.bak"
        );
        assert_eq!(
            corrupt_db_backup_filename("haru.db", 0),
            "haru.db.corrupt-0.bak"
        );
    }

    #[test]
    fn health_transitions_fail_then_recover() {
        let mut state = HealthInner::default();
        assert!(!state.degraded);
        assert!(state.last_error.is_none());

        apply_event(
            &mut state,
            HealthEvent::Failed("database disk image is malformed".into()),
        );
        assert!(state.degraded);
        assert_eq!(
            state.last_error.as_deref(),
            Some("database disk image is malformed")
        );

        // A later unrelated failure overwrites the recorded error but stays
        // degraded.
        apply_event(&mut state, HealthEvent::Failed("locked".into()));
        assert!(state.degraded);
        assert_eq!(state.last_error.as_deref(), Some("locked"));

        apply_event(
            &mut state,
            HealthEvent::Recovered {
                recovered_from: "haru.db.corrupt-42.bak".into(),
            },
        );
        assert!(!state.degraded);
        assert_eq!(
            state.recovered_from.as_deref(),
            Some("haru.db.corrupt-42.bak")
        );
        // History is retained for diagnostics.
        assert_eq!(state.last_error.as_deref(), Some("locked"));
    }

    #[test]
    fn snapshot_reflects_transitions() {
        // Drain anything prior tests recorded, then exercise the real global.
        record_recovery("snapshot-test.bak".to_string());
        let healthy = snapshot();
        assert!(healthy.ok);
        assert!(!healthy.degraded);
        assert_eq!(healthy.recovered_from.as_deref(), Some("snapshot-test.bak"));

        record_failure("probe failure".to_string());
        let degraded = snapshot();
        assert!(!degraded.ok);
        assert!(degraded.degraded);
        assert_eq!(degraded.last_error.as_deref(), Some("probe failure"));

        // Restore a clean state so other tests observe a healthy default.
        record_recovery("snapshot-test-cleanup.bak".to_string());
    }
}
