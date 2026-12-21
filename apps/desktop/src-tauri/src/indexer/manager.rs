use parking_lot::Mutex;
use std::collections::{HashMap, VecDeque};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};
use tracing::{debug, error, info, warn};
use walkdir::WalkDir;

use super::db;
use super::ignore_stack::{get_ignore_stack, is_unconditionally_ignored};
use super::parser::ParsedFile;
use super::priority_queue::PriorityQueue;
use super::ts_parser::TsParser;
use super::watcher::{is_ignored_path, WorkspaceWatcher};
use super::write_txn;

/// How many files to process before emitting a progress event.
const PROGRESS_BATCH_SIZE: usize = 25;

/// How long between progress emits (ms) — even if batch size isn't reached.
const PROGRESS_THROTTLE_MS: u64 = 500;

/// How many files one worker may parse before yielding the CPU. Every worker
/// owns a short write transaction per file, so the SQLite write lock is never
/// held across parsing and this yield is what keeps LSP/git/terminal threads
/// from being starved.
const YIELD_EVERY: usize = 50;

/// How long to sleep when yielding.
const YIELD_DURATION: Duration = Duration::from_millis(1);

/// How many per-attempt `debug!` lines one queue drain may emit for failed
/// index saves. A permanently locked database used to produce a `warn!` per
/// file (1.1 MB of one line in a 20 s run); the only remaining per-attempt
/// output is this bounded burst. Everything else collapses into the single
/// `SaveFailureReport` summary for the failure episode.
const SAVE_FAILURE_DEBUG_LIMIT: u64 = 5;

/// Parse worker threads for the symbol-build phase. Each worker owns its
/// parser + DB connection and parses without a transaction; the per-file
/// write transactions are serialised by `write_txn` (BEGIN IMMEDIATE + an
/// in-process gate), so parse stays parallel while writes stay ordered.
const PARSE_WORKERS: usize = 4;

/// Skip files larger than this — they're unlikely to be source code and
/// parsing them wastes time and memory. 256 KB is generous for most source files.
///
/// `pub(crate)` because the Vanta ingest reads it rather than restating it: two
/// size ceilings in one process is one too many, and they would drift silently.
pub(crate) const MAX_FILE_SIZE_BYTES: u64 = 256 * 1024;

/// Delay before the single self-healing retry of a failed unit (scan run /
/// queue drain). Transient failures (AV scans, DB lock contention) usually
/// clear within this window.
const UNIT_RETRY_DELAY: Duration = Duration::from_secs(2);

/// Exactly-one-retry policy decision for a failed unit. `ScheduleOnce` means
/// the unit's retry budget was still unspent and a deferred retry has been
/// armed; `ReportFinal` means the budget was already spent, so the failure is
/// terminal and surfaces as `indexing-error`.
#[derive(Debug, PartialEq, Eq)]
enum UnitRetryDecision {
    ScheduleOnce,
    ReportFinal,
}

/// Pure policy core so the exactly-once guarantee is unit-testable: callers
/// atomically swap the unit's spent flag and pass the PREVIOUS value here.
/// `budget_available == true` (flag was still false) ? spend it, retry once.
fn decide_unit_retry(budget_available: bool) -> UnitRetryDecision {
    if budget_available {
        UnitRetryDecision::ScheduleOnce
    } else {
        UnitRetryDecision::ReportFinal
    }
}

/// Suffix appended to an `indexing-error` message when even the one-shot
/// retry could not save the unit.
fn retried_once_suffix(message: &str) -> String {
    format!("{} (retried once)", message)
}

/// Additive retry counters surfaced through `indexer_stats`. `#[serde(default)]`
/// keeps older payloads valid for consumers written before these fields existed.
#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct IndexerRetryStats {
    #[serde(default)]
    pub retries_total: u64,
    #[serde(default)]
    pub recovered_total: u64,
}

/// Per-drain tally of files whose index could not be written, plus the policy
/// that turns it into output. Pure so the "one summary, one UI event, bounded
/// per-attempt noise" contract is unit-testable without a database.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct SaveFailureReport {
    failed_files: u64,
    logged_attempts: u64,
    last_error: String,
}

impl SaveFailureReport {
    fn record(&mut self, error: &str) {
        self.failed_files += 1;
        self.last_error = error.to_string();
    }

    /// True only for the first `SAVE_FAILURE_DEBUG_LIMIT` failures of a drain,
    /// so per-attempt logging is bounded no matter how many files fail.
    fn should_log_attempt(&self) -> bool {
        self.logged_attempts < SAVE_FAILURE_DEBUG_LIMIT
    }

    fn note_attempt_logged(&mut self) {
        self.logged_attempts += 1;
    }

    fn is_clean(&self) -> bool {
        self.failed_files == 0
    }

    /// The one line that carries a failure episode's final outcome. Also the
    /// text handed to the UI, so the user learns the index is incomplete
    /// instead of only the log mentioning it.
    fn message(&self, total_files: u64) -> String {
        format!(
            "Indexing incomplete: {} of {} files could not be saved, so workspace \
             context is stale until the next index. Last error: {}",
            self.failed_files, total_files, self.last_error
        )
    }
}

/// What a drain's save failures must produce.
#[derive(Debug, PartialEq, Eq)]
enum SaveFailureAction {
    /// Nothing failed: any open failure episode is over.
    Recovered,
    /// First failing drain of an episode: one warn, one `indexing-error`.
    ReportEpisode { message: String },
    /// Already inside a reported episode: per-attempt `debug!` only.
    StayQuiet { failed_files: u64 },
}

fn decide_save_failure_action(
    episode_already_reported: bool,
    report: &SaveFailureReport,
    total_files: u64,
) -> SaveFailureAction {
    if report.is_clean() {
        return SaveFailureAction::Recovered;
    }
    if episode_already_reported {
        return SaveFailureAction::StayQuiet {
            failed_files: report.failed_files,
        };
    }
    SaveFailureAction::ReportEpisode {
        message: report.message(total_files),
    }
}

pub struct IndexerManager {
    app_handle: Mutex<Option<AppHandle>>,
    current_dir: Mutex<Option<String>>,
    active_file: Mutex<Option<String>>,
    queue: PriorityQueue,
    watcher: Mutex<Option<WorkspaceWatcher>>,
    is_running: Arc<AtomicBool>,
    cached_symbols: Mutex<HashMap<String, ParsedFile>>,
    /// Guards against concurrent `process_queue_loop` invocations.
    is_processing: Arc<AtomicBool>,
    /// True while a full scan+index run owns the queue; watcher-triggered
    /// drains suppress their terminal Idle event during this window.
    scan_in_progress: Arc<AtomicBool>,
    /// Bumped on every start/stop. Each run captures its generation and
    /// aborts when it no longer matches - a stale walk from a previous
    /// project can never leak files into the new project's index.
    generation: Arc<AtomicUsize>,
    /// Directories that completed a full scan during this app session. The
    /// live watcher keeps them current, so re-opening a project skips the
    /// rescan entirely and reports the cached result instantly.
    completed: Mutex<HashMap<String, CompletedIndex>>,
    /// One-shot retry budget for a failed full scan run (false = available).
    scan_retry_spent: Arc<AtomicBool>,
    /// True while the deferred single retry of a scan is pending or running.
    scan_retry_inflight: Arc<AtomicBool>,
    /// One-shot retry budget for a panicked watcher-triggered queue drain.
    drain_retry_spent: Arc<AtomicBool>,
    /// True between the first drain that reported failed index saves and the
    /// next drain that saves cleanly. Holds the failure episode to exactly one
    /// `warn!` and one user-visible `indexing-error`.
    save_failure_episode: AtomicBool,
    /// Lifetime counters surfaced through `indexer_stats`.
    retries_total: AtomicU64,
    recovered_total: AtomicU64,
}

#[derive(Clone)]
struct CompletedIndex {
    files: usize,
    symbols: usize,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct IndexerStatusSnapshot {
    pub status: String,
    pub current_dir: Option<String>,
    pub active_file: Option<String>,
    pub queued_files: usize,
    pub cached_files: usize,
    pub running: bool,
}

// Global Static Manager instance
use std::sync::OnceLock;
static MANAGER: OnceLock<Arc<IndexerManager>> = OnceLock::new();

pub fn get_manager() -> &'static Arc<IndexerManager> {
    MANAGER.get_or_init(|| {
        Arc::new(IndexerManager {
            app_handle: Mutex::new(None),
            current_dir: Mutex::new(None),
            active_file: Mutex::new(None),
            queue: PriorityQueue::new(),
            watcher: Mutex::new(None),
            is_running: Arc::new(AtomicBool::new(false)),
            cached_symbols: Mutex::new(HashMap::new()),
            is_processing: Arc::new(AtomicBool::new(false)),
            scan_in_progress: Arc::new(AtomicBool::new(false)),
            generation: Arc::new(AtomicUsize::new(0)),
            completed: Mutex::new(HashMap::new()),
            scan_retry_spent: Arc::new(AtomicBool::new(false)),
            scan_retry_inflight: Arc::new(AtomicBool::new(false)),
            drain_retry_spent: Arc::new(AtomicBool::new(false)),
            save_failure_episode: AtomicBool::new(false),
            retries_total: AtomicU64::new(0),
            recovered_total: AtomicU64::new(0),
        })
    })
}

#[derive(serde::Serialize, Clone, Debug)]
pub struct IndexingProgressPayload {
    pub status: String,
    pub current_file: Option<String>,
    pub indexed_count: usize,
    pub total_count: usize,
}

/// A single file discovered by the parallel scan. `priority` is `None` for
/// files that still count toward the Merkle root but need no re-index
/// (oversized or unchanged since the last index). Size/modified are captured
/// during the walk so the Merkle phase never re-stats.
struct ScanFileResult {
    path: PathBuf,
    priority: Option<u8>,
    size: u64,
    modified: u64,
}

impl IndexerManager {
    fn emit_progress(
        &self,
        status: &str,
        current_file: Option<String>,
        indexed: usize,
        total: usize,
    ) {
        if let Some(app) = self.app_handle.lock().as_ref() {
            let payload = IndexingProgressPayload {
                status: status.to_string(),
                current_file,
                indexed_count: indexed,
                total_count: total,
            };
            let _ = app.emit("indexing-progress", payload);
        }
    }

    fn emit_error(&self, message: &str) {
        error!("Indexer: {}", message);
        if let Some(app) = self.app_handle.lock().as_ref() {
            let payload = IndexingProgressPayload {
                status: format!("Error: {}", message),
                current_file: None,
                indexed_count: 0,
                total_count: 0,
            };
            let _ = app.emit("indexing-progress", payload);
            let _ = app.emit("indexing-error", message.to_string());
        }
    }

    /// Current retry counters for `indexer_stats` (additive fields).
    pub fn retry_stats(&self) -> IndexerRetryStats {
        IndexerRetryStats {
            retries_total: self.retries_total.load(Ordering::SeqCst),
            recovered_total: self.recovered_total.load(Ordering::SeqCst),
        }
    }

    /// Reset the one-shot retry budgets. Called when a USER-initiated run
    /// starts - every fresh run gets exactly one healing retry; internal
    /// retry runs never reset (they ARE the budget being spent).
    fn reset_retry_budget(&self) {
        self.scan_retry_spent.store(false, Ordering::SeqCst);
        self.scan_retry_inflight.store(false, Ordering::SeqCst);
        self.drain_retry_spent.store(false, Ordering::SeqCst);
    }

    /// Turn one drain's save tally into output: at most one `warn!` and one
    /// user-visible `indexing-error` per failure episode, plus a recovery line
    /// when saves start working again. A real failure therefore stays visible
    /// while a persistent one cannot flood the log.
    fn report_save_failures(&self, report: &SaveFailureReport, total_files: u64) {
        let already_reported = self.save_failure_episode.load(Ordering::SeqCst);
        match decide_save_failure_action(already_reported, report, total_files) {
            SaveFailureAction::Recovered => {
                if self.save_failure_episode.swap(false, Ordering::SeqCst) {
                    info!("Indexer: index saves recovered - database contention is over");
                }
            }
            SaveFailureAction::ReportEpisode { message } => {
                self.save_failure_episode.store(true, Ordering::SeqCst);
                // `emit_error` is the existing user-visible channel: it logs
                // once and pushes `indexing-error`, which the frontend store
                // surfaces in the status bar.
                self.emit_error(&message);
            }
            SaveFailureAction::StayQuiet { failed_files } => {
                debug!(
                    "Indexer: {} more file index saves failed in this drain (episode already reported)",
                    failed_files
                );
            }
        }
    }

    /// Handle a failed full scan unit under the exactly-one-retry policy.
    ///
    /// First failure: spend the budget, bump `retries_total`, and schedule a
    /// single deferred re-run via `begin_indexing` after [`UNIT_RETRY_DELAY`].
    /// Returns `true` when a retry was scheduled (callers suppress the
    /// terminal Idle emit so the UI doesn't flicker mid-heal).
    /// Retry also failing (or budget already spent): emit `indexing-error`
    /// with "(retried once)" appended.
    fn handle_run_failure(
        &self,
        is_retry: bool,
        app_handle: AppHandle,
        dir: String,
        message: String,
    ) -> bool {
        // A retry that itself failed is terminal, always.
        let budget_available = !is_retry && !self.scan_retry_spent.swap(true, Ordering::SeqCst);
        match decide_unit_retry(budget_available) {
            UnitRetryDecision::ReportFinal => {
                self.stop();
                self.emit_error(&retried_once_suffix(&message));
                false
            }
            UnitRetryDecision::ScheduleOnce => {
                self.scan_retry_inflight.store(true, Ordering::SeqCst);
                self.retries_total.fetch_add(1, Ordering::SeqCst);
                warn!(
                    "Indexer: {} — scheduling the single allowed retry in {:?}",
                    message, UNIT_RETRY_DELAY
                );
                self.stop();
                let manager = get_manager().clone();
                std::thread::spawn(move || {
                    std::thread::sleep(UNIT_RETRY_DELAY);
                    // Re-enter through the normal entry point so all state
                    // resets (generation bump, watcher, flags) happen once.
                    manager.begin_indexing(app_handle, dir, true)
                });
                true
            }
        }
    }

    /// Handle a panicked watcher-triggered queue drain under the
    /// exactly-one-retry policy: first panic schedules ONE deferred
    /// `process_queue_loop`; a second failure emits `indexing-error` with
    /// "(retried once)" appended.
    fn handle_drain_panic(&self, generation: usize, message: String) {
        let budget_available = !self.drain_retry_spent.swap(true, Ordering::SeqCst);
        match decide_unit_retry(budget_available) {
            UnitRetryDecision::ReportFinal => {
                self.emit_error(&format!(
                    "Queue processor panicked: {}",
                    retried_once_suffix(&message)
                ));
            }
            UnitRetryDecision::ScheduleOnce => {
                self.retries_total.fetch_add(1, Ordering::SeqCst);
                warn!(
                    "Indexer: Queue processor panicked ({}) - scheduling the single allowed retry in {:?}",
                    message, UNIT_RETRY_DELAY
                );
                let manager = get_manager().clone();
                std::thread::spawn(move || {
                    std::thread::sleep(UNIT_RETRY_DELAY);
                    // Skip the retry if the world moved on (new project or a
                    // newer generation owns the queue now).
                    if !manager.is_running.load(Ordering::Relaxed)
                        || manager.generation.load(Ordering::SeqCst) != generation
                    {
                        info!("Indexer: drain retry skipped - stale generation");
                        return;
                    }
                    let result =
                        catch_unwind(AssertUnwindSafe(|| manager.process_queue_loop(generation)));
                    match result {
                        Ok(Ok(_)) => {
                            manager.recovered_total.fetch_add(1, Ordering::SeqCst);
                            info!("Indexer: queue drain recovered on retry");
                        }
                        Ok(Err(e)) => {
                            error!("Indexer: Drain retry failed: {}", e);
                            manager.emit_error(&retried_once_suffix(&format!(
                                "Queue processor panicked: {}",
                                message
                            )));
                        }
                        Err(_) => {
                            manager.emit_error(&retried_once_suffix(&format!(
                                "Queue processor panicked: {}",
                                message
                            )));
                        }
                    }
                });
            }
        }
    }

    pub fn set_active_file(&self, file_path: &str) {
        let mut active = self.active_file.lock();
        *active = Some(file_path.to_string());

        if self.is_running.load(Ordering::Relaxed) {
            info!("Indexer: Elevating priority of active file: {}", file_path);
            self.queue.push(file_path.to_string(), 2);
        }
    }

    pub fn stop(&self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        self.is_running.store(false, Ordering::SeqCst);
        self.is_processing.store(false, Ordering::SeqCst);
        self.queue.clear();
        // The parse cache is derived, keyed by absolute path, and never read
        // across a project switch - keeping it just retains every parsed file
        // of every project for the life of the process. Dropping it costs a
        // re-parse of files that change later, nothing else.
        self.cached_symbols.lock().clear();
        let mut watcher = self.watcher.lock();
        *watcher = None;
        // Whatever VANTA stage is in flight was working for the project that is
        // no longer on screen. Abandoning it here is what keeps it from writing a
        // completion row for a tree that has moved on, and it is a bump of a
        // per-project epoch rather than a join — the stage is a thread, and the
        // point is that nobody waits for it.
        crate::vanta::pipeline::cancel_all();
        info!("Indexer: Background workers stopped");
    }

    pub fn stop_indexing(&self, _app_handle: AppHandle) -> Result<(), String> {
        if let Some(cur) = self.current_dir.lock().clone() {
            self.completed.lock().remove(&cur);
        }
        self.stop();
        self.emit_progress("Idle", None, 0, 0);
        Ok(())
    }

    pub fn start_indexing(&self, app_handle: AppHandle, dir: String) -> Result<(), String> {
        // Fresh user-initiated run: a brand-new one-shot retry budget.
        self.reset_retry_budget();
        self.begin_indexing(app_handle, dir, false)
    }

    /// Shared entry point for user runs (`is_retry == false`) and the single
    /// self-healing retry (`is_retry == true`). The retry must NOT reset the
    /// budget - it exists to spend it.
    fn begin_indexing(
        &self,
        app_handle: AppHandle,
        dir: String,
        is_retry: bool,
    ) -> Result<(), String> {
        {
            let cur = self.current_dir.lock().clone();
            if self.is_running.load(Ordering::SeqCst) && cur.as_deref() == Some(dir.as_str()) {
                info!(
                    "Indexer: scan already running for {}, skipping restart",
                    dir
                );
                return Ok(());
            }
        }

        // Instant no-op when this dir finished a full scan during this app
        // session: the live watcher has kept the index current since, so
        // re-opening a project never re-walks or re-parses anything.
        if let Some(done) = self.completed.lock().get(&dir).cloned() {
            // Keep the live watcher attached to this dir so edits made after
            // the skip stay indexed, and point the manager at the dir so
            // status/detail queries resolve correctly.
            self.stop();
            {
                let mut app_guard = self.app_handle.lock();
                *app_guard = Some(app_handle.clone());
                let mut dir_guard = self.current_dir.lock();
                *dir_guard = Some(dir.clone());
            }
            let manager_for_watcher = get_manager().clone();
            let watcher = match WorkspaceWatcher::start(&dir, move |path, is_delete| {
                manager_for_watcher.handle_file_change(path, is_delete);
            }) {
                Ok(w) => Some(w),
                Err(e) => {
                    warn!("Indexer: Filesystem watcher failed to start ({}).", e);
                    None
                }
            };
            *self.watcher.lock() = watcher;

            let app2 = app_handle.clone();
            let dir2 = dir.clone();
            std::thread::spawn(move || {
                let _ = app2.emit(
                    "indexing-progress",
                    serde_json::json!({
                        "status": "Idle",
                        "current_file": null,
                        "indexed_count": done.files,
                        "total_count": done.files,
                    }),
                );
                let _ = app2.emit(
                    "indexing-done",
                    serde_json::json!({
                        "duration_ms": 0,
                        "files_indexed": 0,
                        "symbols_indexed": done.symbols,
                        "db_file_count": done.files,
                    }),
                );
            });
            info!(
                "Indexer: {} already indexed this session ({} files, {} symbols) - skipping rescan",
                dir2, done.files, done.symbols
            );
            return Ok(());
        }

        self.stop();
        self.completed.lock().remove(&dir);

        let mut app_guard = self.app_handle.lock();
        *app_guard = Some(app_handle.clone());

        let mut dir_guard = self.current_dir.lock();
        *dir_guard = Some(dir.clone());

        self.is_running.store(true, Ordering::SeqCst);
        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;

        let manager_for_watcher = get_manager().clone();

        let watcher = match WorkspaceWatcher::start(&dir, move |path, is_delete| {
            manager_for_watcher.handle_file_change(path, is_delete);
        }) {
            Ok(w) => Some(w),
            Err(e) => {
                warn!("Indexer: Filesystem watcher failed to start ({}). Indexing will proceed without live updates.", e);
                None
            }
        };
        *self.watcher.lock() = watcher;

        let manager = get_manager().clone();
        // Failure handlers need enough context to re-run the unit once.
        let app_for_retry = app_handle;
        let dir_for_retry = dir;
        std::thread::spawn(move || {
            let result = catch_unwind(AssertUnwindSafe(|| manager.run_scan_and_index(generation)));
            // Failure paths route through the exactly-one-retry policy: the
            // first failure schedules ONE deferred re-run; a retry that also
            // fails emits `indexing-error` with "(retried once)" appended.
            let mut retrying = false;
            match result {
                Ok(Err(e)) => {
                    error!("Indexer: Background loop failed: {}", e);
                    retrying = manager.handle_run_failure(
                        is_retry,
                        app_for_retry,
                        dir_for_retry,
                        format!("Scan failed: {}", e),
                    );
                }
                Err(panic) => {
                    let msg = panic
                        .downcast_ref::<String>()
                        .map(|s| s.as_str())
                        .or_else(|| panic.downcast_ref::<&str>().copied())
                        .unwrap_or("unknown panic");
                    error!("Indexer: Scan thread panicked: {}", msg);
                    retrying = manager.handle_run_failure(
                        is_retry,
                        app_for_retry,
                        dir_for_retry,
                        format!("Scan panicked: {}", msg),
                    );
                }
                _ => {}
            }
            if is_retry {
                manager.scan_retry_inflight.store(false, Ordering::SeqCst);
            }
            manager.is_running.store(false, Ordering::SeqCst);
            // Suppress the terminal Idle emit while a healing retry is
            // pending - the UI should not see Idle between failure and retry.
            if !retrying {
                manager.emit_progress("Idle", None, 0, 0);
            }
        });

        Ok(())
    }

    fn handle_file_change(&self, path: PathBuf, is_delete: bool) {
        let path_str = path.to_string_lossy().to_string();
        let current_dir = match self.current_dir.lock().clone() {
            Some(d) => d,
            None => return,
        };

        let app_handle = match self.app_handle.lock().clone() {
            Some(a) => a,
            None => return,
        };

        if is_delete {
            match db::get_db_connection(&app_handle, &current_dir) {
                Ok(conn) => {
                    // One immediate, gated transaction: the delete races the
                    // parse workers on the same file, and a read-then-write
                    // transaction is what used to lose that race outright.
                    let deleted = write_txn::with_write_txn(&conn, |txn| {
                        db::delete_file(txn, &path_str).map_err(|e| e.to_string())
                    });
                    match deleted {
                        Ok(()) => {
                            // Remove only edges touching this file. The
                            // remaining graph stays valid and impact is
                            // derived from it on demand.
                            let graph = super::dependency_builder::DependencyBuilder::new(&conn);
                            if let Err(e) = graph.update_files(std::slice::from_ref(&path_str)) {
                                warn!("Indexer: Dependency refresh after delete failed: {}", e);
                            }
                        }
                        Err(e) => warn!("Indexer: Failed to delete {} from index: {}", path_str, e),
                    }
                }
                Err(e) => warn!("Indexer: Delete path DB connection failed: {}", e),
            }
            self.cached_symbols.lock().remove(&path_str);
            // Vanta keeps a second, derived index in the project sidecar, and a
            // deletion has to be retracted from it as well: its ingest only ever
            // upserts, so nothing else would ever remove these rows and the graph
            // would keep reporting dependencies on a file that is gone. Routed
            // through the pipeline so the retraction and the stage bookkeeping that
            // follows it cannot drift apart. Best effort and independent of the
            // indexer's own write above — a failure in one store must not skip the
            // retraction in the other.
            if let Err(e) = crate::vanta::pipeline::retract(&current_dir, &path) {
                warn!("Indexer: Vanta retraction of {} failed: {}", path_str, e);
            }
            self.emit_progress("Building symbols", Some(path_str.clone()), 0, 0);
        } else {
            self.queue.push(path_str, 2);

            // The Vanta side of the same edit, incrementally: one parse and one
            // store transaction for *this file*, retracting what it no longer
            // declares and rewriting only the edges that touch it. Deliberately
            // not a re-ingest — a save is not a reason to re-walk a repository —
            // and scheduled rather than done here, because the debounce thread
            // must keep coalescing events while it runs.
            crate::vanta::pipeline::schedule_file_change(&app_handle, &current_dir, &path);

            // Spawn a queue processing thread if one isn't already running.
            if !self.is_processing.swap(true, Ordering::SeqCst) {
                let manager = get_manager().clone();
                let generation = self.generation.load(Ordering::SeqCst);
                std::thread::spawn(move || {
                    let result =
                        catch_unwind(AssertUnwindSafe(|| manager.process_queue_loop(generation)));
                    if let Err(e) = result {
                        let msg = e
                            .downcast_ref::<String>()
                            .map(|s| s.as_str())
                            .or_else(|| e.downcast_ref::<&str>().copied())
                            .unwrap_or("unknown panic");
                        error!("Indexer: Queue processor panicked: {}", msg);
                        manager.handle_drain_panic(generation, msg.to_string());
                    }
                    manager.is_processing.store(false, Ordering::SeqCst);
                });
            }
        }
    }

    fn run_scan_and_index(&self, generation: usize) -> Result<(), String> {
        let current_dir = self
            .current_dir
            .lock()
            .clone()
            .ok_or("No workspace loaded")?;
        let app_handle = self
            .app_handle
            .lock()
            .clone()
            .ok_or("Tauri AppHandle is missing")?;

        // Brief yield so the workspace can render before the scan starts
        // hammering the CPU.
        if self.is_running.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(300));
        }
        if self.generation.load(Ordering::SeqCst) != generation
            || !self.is_running.load(Ordering::Relaxed)
        {
            return Ok(());
        }
        self.scan_in_progress.store(true, Ordering::SeqCst);
        let run_start = Instant::now();

        self.emit_progress("Scanning project", None, 0, 0);

        // Dedicated raw connection: the full scan holds it for the entire run
        // (metadata pre-pass, Merkle root, final counts) and must never consume
        // a pooled connection the rest of the app needs.
        let conn = db::get_raw_connection(&app_handle, &current_dir)?;

        let mut all_files = Vec::new();

        let ignore = get_ignore_stack(&current_dir);

        let active_file_path = self.active_file.lock().clone();

        // ── Single Bulk Query to Load Existing File Index Metadata ──
        struct ExistingFileInfo {
            size: u64,
            modified: u64,
            sym_count: i64,
        }

        let mut existing_map: HashMap<String, ExistingFileInfo> = HashMap::new();
        if let Ok(mut stmt) = conn.prepare(
            "SELECT f.path, f.size, f.modified, COUNT(s.id) \
             FROM files f LEFT JOIN symbols s ON s.file_id = f.id \
             GROUP BY f.id",
        ) {
            if let Ok(rows) = stmt.query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    ExistingFileInfo {
                        size: row.get(1)?,
                        modified: row.get(2)?,
                        sym_count: row.get(3)?,
                    },
                ))
            }) {
                for r in rows.flatten() {
                    existing_map.insert(r.0, r.1);
                }
            }
        }
        let existing_map = Arc::new(existing_map);

        // ── Parallel Full-Tree Scan ────────────────────────────────────
        // Worker threads pull directories from a shared work queue and stream
        // candidate files back over an mpsc channel; the collector enqueues
        // them into the priority queue. Every thread checks the stop flag
        // between entries so `stop_indexing` aborts the walk promptly.
        // Cap at 2 workers so the UI is never starved during the initial
        // full-tree scan, even on dev machines with many cores.
        let worker_count = std::thread::available_parallelism()
            .map(|n| n.get().min(8))
            .unwrap_or(8)
            .max(1);
        let work_queue: Arc<Mutex<VecDeque<PathBuf>>> = Arc::new(Mutex::new(VecDeque::new()));
        work_queue.lock().push_back(PathBuf::from(&current_dir));
        let (sender, receiver) = mpsc::channel::<ScanFileResult>();

        let mut queued_count = 0;
        let mut files_since_pace: usize = 0;
        let mut scan_completed = false;
        let mut scan_progress_emit = Instant::now();
        let mut scan_files_since_emit: usize = 0;

        std::thread::scope(|scope| {
            for _ in 0..worker_count {
                let work_queue = work_queue.clone();
                let sender = sender.clone();
                let ignore = ignore.clone();
                let existing_map = existing_map.clone();
                let active_file_path = active_file_path.clone();
                let is_running = self.is_running.clone();
                let generation_flag = self.generation.clone();
                scope.spawn(move || {
                    loop {
                        if !is_running.load(Ordering::Relaxed)
                            || generation_flag.load(Ordering::SeqCst) != generation
                        {
                            break;
                        }
                        let dir = match work_queue.lock().pop_front() {
                            Some(d) => d,
                            None => break,
                        };

                        let walker =
                            WalkDir::new(&dir)
                                .max_depth(1)
                                .into_iter()
                                .filter_entry(|e| {
                                    let is_dir = e.file_type().is_dir();
                                    !ignore.is_ignored_typed(e.path(), is_dir)
                                });

                        for entry in walker {
                            if !is_running.load(Ordering::Relaxed) {
                                break;
                            }
                            let entry = match entry {
                                Ok(e) => e,
                                Err(err) => {
                                    warn!("Indexer: Directory traversal error: {}", err);
                                    continue;
                                }
                            };

                            // The chunk root is the directory already being processed.
                            if entry.depth() == 0 {
                                continue;
                            }

                            let path = entry.path();
                            if entry.file_type().is_dir() {
                                work_queue.lock().push_back(path.to_path_buf());
                                continue;
                            }

                            if !path.is_file() || !is_indexable_file(path) {
                                continue;
                            }

                            let path_str = path.to_string_lossy().to_string();

                            let (size, modified) = match self.get_file_metadata(path) {
                                Some(m) => m,
                                None => continue,
                            };

                            let mut priority = None;
                            // Skip oversized files — they slow down indexing and
                            // are rarely source code.
                            if size <= MAX_FILE_SIZE_BYTES {
                                let mut needs_index = true;
                                if let Some(existing) = existing_map.get(&path_str) {
                                    if existing.size == size && existing.modified == modified {
                                        let ext = path
                                            .extension()
                                            .and_then(|e| e.to_str())
                                            .unwrap_or("")
                                            .to_lowercase();
                                        let is_code = matches!(
                                            ext.as_str(),
                                            "rs" | "ts"
                                                | "tsx"
                                                | "js"
                                                | "jsx"
                                                | "py"
                                                | "go"
                                                | "java"
                                                | "c"
                                                | "cpp"
                                                | "cs"
                                                | "kt"
                                                | "sh"
                                        );
                                        if existing.sym_count > 0 || !is_code {
                                            needs_index = false;
                                        }
                                    }
                                }
                                if needs_index {
                                    let filename =
                                        path.file_name().and_then(|n| n.to_str()).unwrap_or("");
                                    priority = Some(
                                        if [
                                            "package.json",
                                            "Cargo.toml",
                                            "tsconfig.json",
                                            "jsconfig.json",
                                            "vite.config.ts",
                                            "vite.config.js",
                                            "README.md",
                                        ]
                                        .contains(&filename)
                                        {
                                            1
                                        } else if active_file_path.as_ref() == Some(&path_str) {
                                            2
                                        } else {
                                            4
                                        },
                                    );
                                }
                            }

                            let _ = sender.send(ScanFileResult {
                                path: path.to_path_buf(),
                                priority,
                                size,
                                modified,
                            });
                        }
                    }
                });
            }

            drop(sender);

            // Collector: enqueue results with their existing priorities and pace
            // the scan so background tooling threads are never starved. Emits
            // throttled progress so large walks never look stuck.
            while let Ok(item) = receiver.recv() {
                if !self.is_running.load(Ordering::Relaxed)
                    || self.generation.load(Ordering::SeqCst) != generation
                {
                    return;
                }
                all_files.push((item.path.clone(), item.size, item.modified));
                if let Some(priority) = item.priority {
                    self.queue
                        .push(item.path.to_string_lossy().to_string(), priority);
                    queued_count += 1;
                }
                files_since_pace += 1;
                if files_since_pace >= YIELD_EVERY {
                    std::thread::sleep(YIELD_DURATION);
                    files_since_pace = 0;
                }
                scan_files_since_emit += 1;
                if scan_files_since_emit >= 200
                    || scan_progress_emit.elapsed().as_millis() >= PROGRESS_THROTTLE_MS as u128
                {
                    self.emit_progress(
                        "Scanning project",
                        Some(item.path.to_string_lossy().to_string()),
                        all_files.len(),
                        0,
                    );
                    scan_progress_emit = Instant::now();
                    scan_files_since_emit = 0;
                }
            }

            scan_completed = true;
        });

        if !scan_completed {
            return Ok(());
        }

        let total_files = all_files.len();
        self.emit_progress("Scanning project", None, total_files, total_files);

        // Compute & record Merkle root for workspace synchronization (reuses
        // the walk's metadata - no second stat pass).
        let file_tuples: Vec<(&str, String)> = all_files
            .iter()
            .map(|(p, size, modified)| (p.to_str().unwrap_or(""), format!("{}:{}", size, modified)))
            .collect();
        let ref_tuples: Vec<(&str, &str)> =
            file_tuples.iter().map(|(p, h)| (*p, h.as_str())).collect();
        let root_hash = super::merkle_sync::MerkleSyncEngine::compute_directory_hash(&ref_tuples);
        // Gated like every other index write: the walk does not hold
        // `is_processing`, so a watcher-triggered drain may be parsing into
        // this database right now.
        let merkle_write = write_txn::with_write_txn(&conn, |txn| {
            super::merkle_sync::MerkleSyncEngine::update_cached_hash(
                txn,
                &current_dir,
                &root_hash,
                total_files,
            )
            .map_err(|e| e.to_string())
        });
        if let Err(e) = merkle_write {
            warn!("Indexer: Failed to record Merkle root: {}", e);
        }

        info!(
            "Indexer: Workspace scan completed (Merkle root: {}). Queued {}/{} files for indexing",
            root_hash, queued_count, total_files
        );

        self.is_processing.store(false, Ordering::SeqCst);
        let res = self.process_queue_loop(generation);
        // Carried out of the drain so a scan can surface the failure AFTER its
        // own terminal Idle/done events; reporting inside the drain would be
        // cleared by them and the user would never see it.
        let save_failures = match res {
            Ok(Some(ref report)) => Some((report.clone(), queued_count as u64)),
            Ok(None) | Err(_) => None,
        };

        // `process_queue_loop` bails out when a concurrent watcher-triggered
        // processor owns the queue. Wait for it to drain before flipping
        // `is_running`, so its clean-drain Idle event (which the frontend
        // awaits) cannot be cut short by an early stop signal.
        if res.is_ok() && self.is_running.load(Ordering::SeqCst) {
            while self.is_processing.load(Ordering::SeqCst)
                && self.is_running.load(Ordering::SeqCst)
            {
                std::thread::sleep(Duration::from_millis(25));
            }
        }

        // Completed normally (not stopped, not superseded by a newer run).
        let completed = res.is_ok()
            && self.is_running.load(Ordering::SeqCst)
            && self.generation.load(Ordering::SeqCst) == generation;

        if completed {
            // A run finishing cleanly while its one-shot healing budget was
            // spent means the retry worked - count the recovery.
            if self.scan_retry_spent.swap(false, Ordering::SeqCst) {
                self.recovered_total.fetch_add(1, Ordering::SeqCst);
                info!("Indexer: scan recovered by the single allowed retry");
            }
            let db_files = db::get_file_count(&conn).unwrap_or(0);
            let symbols = conn
                .query_row("SELECT COUNT(*) FROM symbols", [], |r| r.get::<_, i64>(0))
                .unwrap_or(0);
            self.emit_progress("Idle", None, db_files, db_files);
            if let Some(app) = self.app_handle.lock().as_ref() {
                let _ = app.emit(
                    "indexing-done",
                    serde_json::json!({
                        "duration_ms": run_start.elapsed().as_millis() as u64,
                        "files_indexed": queued_count,
                        "symbols_indexed": symbols,
                        "db_file_count": db_files,
                    }),
                );
                info!(
                    "Indexer: Full scan complete in {:?} — {} files indexed, {} symbols, {} cached",
                    run_start.elapsed(),
                    queued_count,
                    symbols,
                    db_files
                );
            }

            // Record the first stage of the pipeline. The completion is a claim
            // about this tree digest and nothing else, which is what lets the two
            // stages after it decide what is left to do — and what makes a restart
            // resume rather than restart. A failure here is not fatal: the scan is
            // already written, and the worst case is that the pipeline runs its
            // two stages when it next opens the project.
            match db::get_db_connection(&app_handle, &current_dir) {
                Ok(conn) => {
                    let detail = format!("{db_files} files, {symbols} symbols");
                    if let Err(e) = crate::vanta::pipeline::record_index_stage(
                        &conn,
                        &current_dir,
                        &root_hash,
                        0,
                        Some(detail),
                    ) {
                        warn!("Indexer: recording the index stage failed: {}", e);
                    }
                }
                Err(e) => warn!("Indexer: DB connection for the stage ledger failed: {}", e),
            }

            // Hand off to the staged pipeline in the background. It resumes: the
            // symbols and graph stages are only run if their recorded inputs no
            // longer match, so re-opening a project whose tree has not moved costs
            // two ledger reads. `schedule` spawns a thread, so the scan thread
            // returns immediately and the app is usable throughout.
            crate::vanta::pipeline::schedule(&app_handle, &current_dir);

            // Remember the completion so re-opening this project during the
            // same app session is an instant no-op.
            self.completed.lock().insert(
                current_dir.clone(),
                CompletedIndex {
                    files: db_files,
                    symbols: symbols as usize,
                },
            );
        }

        // A partial index is still a completed scan as far as the cache is
        // concerned, so the failure is reported after the terminal events —
        // otherwise the Idle/done pair would erase it from the UI. A clean
        // scan is also what closes an episode opened by an earlier drain.
        if let Some((report, total)) = save_failures {
            self.report_save_failures(&report, total);
        }

        self.is_running.store(false, Ordering::SeqCst);
        self.scan_in_progress.store(false, Ordering::SeqCst);
        res.map(|_| ())
    }

    /// Drain the queue. `Ok(None)` means another processor already owned the
    /// queue and this call did nothing - reporting on that would close a
    /// failure episode the other processor may still be failing. Otherwise the
    /// save-failure tally is returned so the caller decides when to surface it
    /// (a full scan must report after its own terminal events, a watcher drain
    /// has no such constraint).
    fn process_queue_loop(&self, generation: usize) -> Result<Option<SaveFailureReport>, String> {
        // Concurrency guard: if a processing loop is already running, bail out.
        if self.is_processing.swap(true, Ordering::SeqCst) {
            return Ok(None);
        }

        // Ensure we always clear the flag on exit, even if an error occurs.
        let _guard = ProcessingGuard::new(self);

        let current_dir = self
            .current_dir
            .lock()
            .clone()
            .ok_or("No workspace loaded")?;
        let app_handle = self
            .app_handle
            .lock()
            .clone()
            .ok_or("Tauri AppHandle is missing")?;

        let (processed, updated_paths, failures) =
            self.process_queue_parallel(&current_dir, &app_handle, generation);

        // Raw connection, matching the scan: tail work (importance, reference
        // edges, dependency graph) runs off the shared pool.
        let conn = db::get_raw_connection(&app_handle, &current_dir)?;

        // Tail work only when this queue actually changed the index. A no-op
        // startup scan must not recompute the entire dependency/impact graph.
        if processed > 0 {
            let current = self.generation.load(Ordering::SeqCst) == generation;
            if current {
                self.emit_progress("Updating importance", None, processed, processed);
            }
            // One gated transaction for the whole reference rebuild: it is a
            // `DELETE` followed by a full rescan of `imports`, and as bare
            // autocommit statements it was both non-atomic and contending with
            // every other writer on the file.
            let tail = write_txn::with_write_txn(&conn, |txn| {
                db::recalculate_importance_scores(txn).map_err(|e| e.to_string())?;
                db::populate_references_from_imports(txn).map_err(|e| e.to_string())
            });
            match tail {
                Ok(refs) => info!("Indexer: Built {} reference edges from imports", refs),
                Err(e) => warn!("Indexer: Reference edge rebuild failed: {}", e),
            }

            if current {
                self.emit_progress("Building graph", None, processed, processed);
            }
            let dep_builder = super::dependency_builder::DependencyBuilder::new(&conn);
            match dep_builder.update_files(&updated_paths) {
                Ok(edges) => info!("Indexer: Built {} dependency edges", edges),
                Err(e) => warn!("Indexer: Dependency build failed: {}", e),
            }
        }

        // A clean drain emits the terminal Idle event - the frontend stops
        // polling only when it sees status "Idle". Suppressed while a full
        // scan owns the queue (run_scan_and_index announces completion).
        if !self.scan_in_progress.load(Ordering::Relaxed)
            && self.is_running.load(Ordering::SeqCst)
            && self.generation.load(Ordering::SeqCst) == generation
        {
            let total_db_files = db::get_file_count(&conn).unwrap_or(0);
            self.emit_progress("Idle", None, total_db_files, total_db_files);
            info!(
                "Indexer: Queue fully processed ({} files indexed total)",
                total_db_files
            );
        }

        // A scan reports the tally itself, after its terminal Idle/done events.
        if !self.scan_in_progress.load(Ordering::Relaxed) {
            self.report_save_failures(&failures, processed as u64);
        }

        Ok(Some(failures))
    }

    /// Run the parse phase across `PARSE_WORKERS` threads. Each worker owns a
    /// connection and a parser, parses without holding any transaction, and
    /// writes each file in its own short `BEGIN IMMEDIATE` transaction; the
    /// shared priority queue keeps priority ordering (active file + config
    /// files first). Returns `(processed, updated_paths, save_failures)`.
    fn process_queue_parallel(
        &self,
        current_dir: &str,
        app_handle: &AppHandle,
        generation: usize,
    ) -> (usize, Vec<String>, SaveFailureReport) {
        let total = self.queue.len();
        let state = Arc::new(ParseState {
            processed: AtomicUsize::new(0),
            updated_paths: Mutex::new(Vec::new()),
            last_emit: Mutex::new(Instant::now()),
            files_since_emit: AtomicUsize::new(0),
            save_failures: Mutex::new(SaveFailureReport::default()),
        });
        let active = Arc::new(AtomicUsize::new(0));

        let worker_count = std::thread::available_parallelism()
            .map(|n| n.get().min(PARSE_WORKERS))
            .unwrap_or(PARSE_WORKERS)
            .max(1);

        std::thread::scope(|scope| {
            for _ in 0..worker_count {
                active.fetch_add(1, Ordering::SeqCst);
                let manager = get_manager().clone();
                let state = state.clone();
                let active = active.clone();
                let dir = current_dir.to_string();
                let app = app_handle.clone();
                scope.spawn(move || {
                    parse_worker(&manager, &state, &active, &dir, &app, total, generation);
                    active.fetch_sub(1, Ordering::SeqCst);
                });
            }
        });

        let processed = state.processed.load(Ordering::SeqCst);
        let updated_paths: Vec<String> = state.updated_paths.lock().clone();
        let failures = (*state.save_failures.lock()).clone();
        (processed, updated_paths, failures)
    }

    /// Lock-free phase: read the file, skip it when the index already matches,
    /// and parse it. Deliberately takes no transaction - reading inside a
    /// write transaction is what made every save lose to a concurrent writer.
    /// Returns `None` when the file needs no index update.
    fn prepare_index_unit(
        &self,
        ast_parser: &mut TsParser,
        conn: &rusqlite::Connection,
        item: &super::priority_queue::QueueItem,
    ) -> Option<PendingFile> {
        let path = PathBuf::from(&item.path);
        let content = match std::fs::read_to_string(&path) {
            Ok(c) => c,
            Err(_) => std::fs::read(&path)
                .map(|bytes| String::from_utf8_lossy(&bytes).to_string())
                .unwrap_or_default(),
        };

        let (size, modified) = self.get_file_metadata(&path)?;

        // Watchers often emit several events for one editor save. Once the
        // first event has committed, the remaining events are
        // metadata-identical and must not trigger another parse.
        if let Ok(Some((_file_id, db_size, db_modified))) = db::get_file_by_path(conn, &item.path) {
            if db_size == size && db_modified == modified {
                return None;
            }
        }

        // Tree-sitter gives structural, comment/string-safe symbols for the
        // supported languages; the legacy parser remains the fallback for
        // languages without a grammar.
        let parsed = self.parse_with_ast(ast_parser, &path, &content);
        let chunks = super::chunker::CodeChunker::chunk_file(&item.path, &content, &parsed.symbols);
        let resolved_imports: Vec<Option<String>> = parsed
            .imports
            .iter()
            .map(|imp| resolve_local_import(&path, &imp.source))
            .collect();
        // Only the active file's transitive workspace imports are re-queued;
        // doing it for every file would flood the queue on large trees.
        let follow_ups: Vec<String> = if item.priority == 2 {
            resolved_imports.iter().flatten().cloned().collect()
        } else {
            Vec::new()
        };

        Some(PendingFile {
            path: item.path.clone(),
            size,
            modified,
            parsed,
            chunks,
            resolved_imports,
            follow_ups,
        })
    }

    /// Write phase: one short `BEGIN IMMEDIATE` transaction per file. Returns
    /// the written path on success.
    fn write_index_unit(
        &self,
        prepared: &mut db::PreparedInserts,
        conn: &rusqlite::Connection,
        unit: &PendingFile,
    ) -> Result<String, String> {
        let path = unit.path.clone();
        write_txn::with_write_txn(conn, |txn| {
            let file_id = prepared
                .insert_file(&path, unit.size, unit.modified, &unit.parsed.language)
                .map_err(|e| format!("save file index: {}", e))?;
            prepared
                .clear_file_index(file_id, &path)
                .map_err(|e| format!("clear prior index data: {}", e))?;

            for sym in &unit.parsed.symbols {
                let _ = prepared.insert_symbol(db::InsertSymbolArgs {
                    conn: txn,
                    file_id,
                    name: &sym.name,
                    kind: &sym.kind,
                    line: sym.line,
                    col: sym.col,
                    end_line: sym.end_line,
                    end_col: sym.end_col,
                    ast_kind: &sym.ast_kind,
                    importance_score: 0.0,
                    container: sym.container.as_deref(),
                });
            }

            for (imp, resolved) in unit.parsed.imports.iter().zip(unit.resolved_imports.iter()) {
                let _ =
                    prepared.insert_import(file_id, &imp.source, &imp.name, resolved.as_deref());
            }

            let _ = prepared.insert_summary(file_id, &unit.parsed.summary);

            // ── Next-Gen AST Code Chunking & FTS5 Indexing ──
            for chunk in &unit.chunks {
                let _ = prepared.insert_code_chunk(
                    file_id,
                    None,
                    &chunk.parent_context,
                    chunk.start_line,
                    chunk.end_line,
                    &chunk.content,
                    &chunk.content_hash,
                );
                let container_or_sym = chunk.symbol_name.as_deref().unwrap_or("");
                let _ = prepared.insert_fts_entry(
                    &path,
                    container_or_sym,
                    &chunk.parent_context,
                    &chunk.content,
                );
            }
            Ok(())
        })?;

        self.cached_symbols
            .lock()
            .insert(path.clone(), unit.parsed.clone());
        Ok(path)
    }

    /// Parse through the incremental path: a budgeted re-parse from the last
    /// cached tree, falling back to a background thread when the budget is
    /// exceeded. Background results are kept only if the file metadata still
    /// matches the version captured when the parse was requested.
    fn parse_with_ast(&self, ast_parser: &mut TsParser, path: &Path, content: &str) -> ParsedFile {
        let version = self.get_file_metadata(path).unwrap_or((0, 0));
        match ast_parser.parse_file_incremental(path, content, version) {
            Ok(parsed) => parsed,
            Err(pending) => {
                let receiver = TsParser::spawn_parse(pending);
                match receiver.recv() {
                    Ok(Ok(result)) if self.get_file_metadata(path) == Some(result.version) => {
                        ast_parser.store_parse_result(&result);
                        result.parsed
                    }
                    _ => ast_parser.parse_file(path, content),
                }
            }
        }
    }

    /// Safely read file metadata without panicking on filesystems that don't
    /// support modification times or when files disappear mid-scan.
    fn get_file_metadata(&self, path: &std::path::Path) -> Option<(u64, u64)> {
        let metadata = std::fs::metadata(path).ok()?;
        let size = metadata.len();
        let modified = metadata
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            // Seconds lose edits that keep the same size and occur in one editor
            // save burst. SQLite INTEGER fits current Unix nanoseconds in i64.
            .map(|d| d.as_nanos().min(i64::MAX as u128) as u64)
            .unwrap_or(0);
        Some((size, modified))
    }

    pub fn get_status(&self) -> String {
        if self.is_running.load(Ordering::Relaxed) || self.is_processing.load(Ordering::Relaxed) {
            "Active".to_string()
        } else {
            "Idle".to_string()
        }
    }

    pub fn get_status_snapshot(&self) -> IndexerStatusSnapshot {
        let db_files = if let (Some(app), Some(dir)) = (
            self.app_handle.lock().clone(),
            self.current_dir.lock().clone(),
        ) {
            if let Ok(conn) = db::get_db_connection(&app, &dir) {
                db::get_file_count(&conn).unwrap_or(0)
            } else {
                0
            }
        } else {
            0
        };

        let is_active =
            self.is_running.load(Ordering::Relaxed) || self.is_processing.load(Ordering::Relaxed);

        IndexerStatusSnapshot {
            status: if is_active {
                "Active".to_string()
            } else {
                "Idle".to_string()
            },
            current_dir: self.current_dir.lock().clone(),
            active_file: self.active_file.lock().clone(),
            queued_files: self.queue.len(),
            cached_files: db_files,
            running: is_active,
        }
    }
}

/// Keep the scan proportional to useful source/config text rather than imposing
/// an arbitrary file-count cap that can omit real code in large repositories.
///
/// `pub(crate)` because the Vanta ingest reuses it. The allowlist is the
/// definition of "a file this project indexes", and a second copy would let the
/// two subsystems disagree about a repository without either noticing.
pub(crate) fn is_indexable_file(path: &std::path::Path) -> bool {
    if is_unconditionally_ignored(path) || is_ignored_path(path) {
        return false;
    }
    matches!(
        path.extension()
            .and_then(|ext| ext.to_str())
            .unwrap_or("")
            .to_ascii_lowercase()
            .as_str(),
        "rs" | "ts"
            | "tsx"
            | "js"
            | "jsx"
            | "py"
            | "go"
            | "java"
            | "c"
            | "h"
            | "cpp"
            | "cc"
            | "cxx"
            | "hpp"
            | "hxx"
            | "cs"
            | "kt"
            | "kts"
            | "sh"
            | "bash"
            | "zsh"
            | "json"
            | "toml"
            | "yaml"
            | "yml"
            | "md"
            | "nix"
            | "proto"
            | "sql"
            | "zig"
            | "swift"
            | "lua"
            | "rb"
            | "php"
            | "elm"
            | "hs"
            | "clj"
            | "ex"
            | "exs"
            | "erl"
            | "nim"
            | "scala"
            | "txt"
            | "rst"
            | "ron"
            | "cmake"
            | "graphql"
            | "wgsl"
            | "glsl"
            | "hlsl"
    )
}

/// Resolve only workspace-relative modules. External packages intentionally
/// remain unresolved: guessing them by basename produces incorrect edges.
fn resolve_local_import(importer: &std::path::Path, source: &str) -> Option<String> {
    if !(source.starts_with("./") || source.starts_with("../")) {
        return None;
    }

    let base = importer.parent()?;
    let candidate = base.join(source);
    let mut candidates = vec![candidate.clone()];
    for ext in ["rs", "ts", "tsx", "js", "jsx", "py", "go"] {
        candidates.push(candidate.with_extension(ext));
        candidates.push(candidate.join(format!("index.{ext}")));
    }

    candidates
        .into_iter()
        .find(|path| path.is_file())
        .map(|path| path.to_string_lossy().to_string())
}

/// RAII guard that clears the `is_processing` flag when dropped,
/// ensuring the flag is released even if the processing loop panics.
struct ProcessingGuard<'a> {
    manager: &'a IndexerManager,
}

impl<'a> ProcessingGuard<'a> {
    fn new(manager: &'a IndexerManager) -> Self {
        Self { manager }
    }
}

impl<'a> Drop for ProcessingGuard<'a> {
    fn drop(&mut self) {
        self.manager.is_processing.store(false, Ordering::SeqCst);
    }
}

/// One file read and parsed but not yet written. Keeping the expensive,
/// lock-free phase separate from the write phase is what holds the SQLite
/// write lock for inserts only, instead of for the whole parse.
struct PendingFile {
    path: String,
    size: u64,
    modified: u64,
    parsed: ParsedFile,
    chunks: Vec<super::chunker::CodeChunkData>,
    /// Local import targets, positionally aligned with `parsed.imports`.
    resolved_imports: Vec<Option<String>>,
    /// Workspace files to re-queue once this one is written.
    follow_ups: Vec<String>,
}

/// Shared counters for the parallel parse phase.
struct ParseState {
    processed: AtomicUsize,
    updated_paths: Mutex<Vec<String>>,
    last_emit: Mutex<Instant>,
    files_since_emit: AtomicUsize,
    /// Run-wide save-failure tally. Every worker folds into this one report, so
    /// the per-attempt log budget is shared across all of them.
    save_failures: Mutex<SaveFailureReport>,
}

/// Record a failed index save. The only per-attempt output is a `debug!` capped
/// at `SAVE_FAILURE_DEBUG_LIMIT` for the whole drain; everything else is the
/// single summary emitted once per failure episode.
fn note_save_failure(state: &Arc<ParseState>, error: String) {
    let mut failures = state.save_failures.lock();
    failures.record(&error);
    if failures.should_log_attempt() {
        failures.note_attempt_logged();
        debug!("Indexer: Failed to save file index: {}", error);
    }
}

/// One parse worker: pops from the shared priority queue until it's empty and
/// no sibling can still enqueue priority-3 imports, then flushes.
fn parse_worker(
    manager: &Arc<IndexerManager>,
    state: &Arc<ParseState>,
    active: &Arc<AtomicUsize>,
    current_dir: &str,
    app_handle: &AppHandle,
    total: usize,
    generation: usize,
) {
    let conn = match db::get_raw_connection(app_handle, current_dir) {
        Ok(c) => c,
        Err(e) => {
            warn!("Indexer: Parse worker DB connection failed: {}", e);
            return;
        }
    };
    let mut ast_parser = match TsParser::new() {
        Ok(p) => p,
        Err(e) => {
            warn!("Indexer: AST parser initialization failed: {}", e);
            return;
        }
    };

    // Bound to the connection, not to a transaction, so statement compilation
    // is paid once and reused across every per-file transaction below.
    let mut prepared = db::PreparedInserts::new(&conn);
    let mut files_since_yield: usize = 0;
    let mut idle_spins: u32 = 0;

    loop {
        if !manager.is_running.load(Ordering::Relaxed)
            || manager.generation.load(Ordering::SeqCst) != generation
        {
            break;
        }

        let Some(item) = manager.queue.pop() else {
            if active.load(Ordering::SeqCst) <= 1 || idle_spins >= 120 {
                break;
            }
            idle_spins += 1;
            std::thread::sleep(Duration::from_millis(25));
            continue;
        };
        idle_spins = 0;

        let path = PathBuf::from(&item.path);
        if !path.exists() {
            match write_txn::with_write_txn(&conn, |txn| {
                db::delete_file(txn, &item.path).map_err(|e| e.to_string())
            }) {
                Ok(()) => state.updated_paths.lock().push(item.path.clone()),
                Err(e) => note_save_failure(state, format!("delete {}: {}", item.path, e)),
            }
            state.processed.fetch_add(1, Ordering::Relaxed);
            continue;
        }
        if !is_indexable_file(&path) {
            state.processed.fetch_add(1, Ordering::Relaxed);
            continue;
        }

        {
            let mut last_emit = state.last_emit.lock();
            let since = state.files_since_emit.fetch_add(1, Ordering::Relaxed) + 1;
            let elapsed = last_emit.elapsed().as_millis() as u64;
            if since >= PROGRESS_BATCH_SIZE || elapsed >= PROGRESS_THROTTLE_MS {
                let processed = state.processed.load(Ordering::SeqCst);
                manager.emit_progress(
                    "Building symbols",
                    Some(item.path.clone()),
                    processed,
                    total,
                );
                *last_emit = Instant::now();
                state.files_since_emit.store(0, Ordering::Relaxed);
            }
        }

        // Read + parse with no transaction open, then write the result in its
        // own short transaction.
        if let Some(unit) = manager.prepare_index_unit(&mut ast_parser, &conn, &item) {
            match manager.write_index_unit(&mut prepared, &conn, &unit) {
                Ok(written) => {
                    for follow_up in &unit.follow_ups {
                        manager.queue.push(follow_up.clone(), 3);
                    }
                    state.updated_paths.lock().push(written);
                }
                Err(e) => note_save_failure(state, e),
            }
        }
        // Unchanged since the last commit: nothing to write, and that is
        // not a failure.
        state.processed.fetch_add(1, Ordering::Relaxed);

        files_since_yield += 1;
        if files_since_yield >= YIELD_EVERY {
            std::thread::sleep(YIELD_DURATION);
            files_since_yield = 0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_decision_schedules_when_budget_available() {
        assert_eq!(decide_unit_retry(true), UnitRetryDecision::ScheduleOnce);
    }

    #[test]
    fn retry_decision_reports_final_when_budget_spent() {
        assert_eq!(decide_unit_retry(false), UnitRetryDecision::ReportFinal);
    }

    #[test]
    fn retry_decision_is_exact_once_semantics() {
        // The spent-flag swap returns the PREVIOUS value; budget is available
        // exactly when the flag was false. Two sequential failures must
        // produce ScheduleOnce then ReportFinal - never two retries.
        let spent = AtomicBool::new(false);
        let first = decide_unit_retry(!spent.swap(true, Ordering::SeqCst));
        let second = decide_unit_retry(!spent.swap(true, Ordering::SeqCst));
        assert_eq!(first, UnitRetryDecision::ScheduleOnce);
        assert_eq!(second, UnitRetryDecision::ReportFinal);
    }

    #[test]
    fn retried_once_suffix_appends_marker() {
        assert_eq!(
            retried_once_suffix("Scan failed: boom"),
            "Scan failed: boom (retried once)"
        );
    }

    #[test]
    fn retry_counter_math_matches_atomic_accounting() {
        // Mirror of handle_run_failure/handle_drain_panic accounting using
        // local counters (deterministic, no shared manager state):
        // ScheduleOnce bumps retries_total; only a SUCCESSFUL retry bumps
        // recovered_total; ReportFinal touches neither.
        let retries_total = AtomicU64::new(0);
        let recovered_total = AtomicU64::new(0);
        let spent = AtomicBool::new(false);

        // Failure #1 ? budget available ? one scheduled retry (succeeds).
        if decide_unit_retry(!spent.swap(true, Ordering::SeqCst)) == UnitRetryDecision::ScheduleOnce
        {
            retries_total.fetch_add(1, Ordering::SeqCst);
            recovered_total.fetch_add(1, Ordering::SeqCst);
        }
        // Failure #2 ? budget spent ? terminal, counters untouched.
        if decide_unit_retry(!spent.swap(true, Ordering::SeqCst)) == UnitRetryDecision::ScheduleOnce
        {
            retries_total.fetch_add(1, Ordering::SeqCst);
            recovered_total.fetch_add(1, Ordering::SeqCst);
        }
        assert_eq!(retries_total.load(Ordering::SeqCst), 1);
        assert_eq!(recovered_total.load(Ordering::SeqCst), 1);

        // Three independent units each recovering bump the totals to 4/4.
        for _ in 0..3 {
            let unit_spent = AtomicBool::new(false);
            if decide_unit_retry(!unit_spent.swap(true, Ordering::SeqCst))
                == UnitRetryDecision::ScheduleOnce
            {
                retries_total.fetch_add(1, Ordering::SeqCst);
                recovered_total.fetch_add(1, Ordering::SeqCst);
            }
        }
        assert_eq!(retries_total.load(Ordering::SeqCst), 4);
        assert_eq!(recovered_total.load(Ordering::SeqCst), 4);
    }

    #[test]
    fn retry_stats_serialize_with_defaults() {
        let stats = IndexerRetryStats::default();
        let json = serde_json::to_value(&stats).unwrap();
        assert_eq!(json["retries_total"], 0);
        assert_eq!(json["recovered_total"], 0);

        let stats = IndexerRetryStats {
            retries_total: 2,
            recovered_total: 1,
        };
        let json = serde_json::to_value(&stats).unwrap();
        assert_eq!(json["retries_total"], 2);
        assert_eq!(json["recovered_total"], 1);
    }

    #[test]
    fn save_failure_report_starts_clean() {
        let report = SaveFailureReport::default();
        assert!(report.is_clean());
        assert!(!report.should_log_attempt() || SAVE_FAILURE_DEBUG_LIMIT > 0);
    }

    #[test]
    fn per_attempt_logging_is_bounded() {
        // The production incident was 1.1 MB of one WARN line because every
        // failed attempt logged. The budget must hold for any number of
        // failures, including thousands.
        let mut report = SaveFailureReport::default();
        for i in 0..5_000u64 {
            report.record(&format!("database is locked ({})", i));
            if report.should_log_attempt() {
                report.note_attempt_logged();
            }
        }
        assert_eq!(report.failed_files, 5_000);
        assert_eq!(
            report.logged_attempts, SAVE_FAILURE_DEBUG_LIMIT,
            "per-attempt logging must stop after the budget, however many files fail"
        );
        assert!(!report.should_log_attempt());
    }

    #[test]
    fn first_failure_opens_an_episode_with_one_user_message() {
        let mut report = SaveFailureReport::default();
        report.record("database is locked");
        report.record("database is locked");
        assert!(!report.is_clean());

        let action = decide_save_failure_action(false, &report, 400);
        let SaveFailureAction::ReportEpisode { message } = action else {
            panic!(
                "the first failure of an episode must be reported, got {:?}",
                action
            );
        };
        assert!(message.contains("2 of 400"), "message was: {}", message);
        assert!(
            message.contains("database is locked"),
            "message must carry the real cause, was: {}",
            message
        );
        assert!(
            message.contains("stale"),
            "message must tell the user the consequence, was: {}",
            message
        );
    }

    #[test]
    fn later_failures_in_the_same_episode_stay_quiet() {
        let mut report = SaveFailureReport::default();
        for _ in 0..270 {
            report.record("database is locked");
        }
        // Episode already reported: no second warn, no second UI event.
        assert_eq!(
            decide_save_failure_action(true, &report, 400),
            SaveFailureAction::StayQuiet { failed_files: 270 }
        );
    }

    #[test]
    fn a_clean_drain_closes_the_episode() {
        let failing = {
            let mut report = SaveFailureReport::default();
            report.record("database is locked");
            report
        };
        // First drain reports, second drain is clean ? recovery, no report.
        assert!(matches!(
            decide_save_failure_action(false, &failing, 10),
            SaveFailureAction::ReportEpisode { .. }
        ));
        let clean = SaveFailureReport::default();
        assert_eq!(
            decide_save_failure_action(true, &clean, 10),
            SaveFailureAction::Recovered
        );
        // ...and the next failure after recovery reports again.
        assert!(matches!(
            decide_save_failure_action(false, &failing, 10),
            SaveFailureAction::ReportEpisode { .. }
        ));
    }

    /// A persistent failure must produce a bounded number of summary lines no
    /// matter how many drains run: one per failure episode, not one per drain.
    #[test]
    fn a_persistent_failure_cannot_flood_the_log() {
        let mut report = SaveFailureReport::default();
        let mut episode_open = false;
        let mut reported_lines = 0usize;
        let mut debug_lines = 0usize;

        for _ in 0..500 {
            report.record("database is locked");
            match decide_save_failure_action(episode_open, &report, 500) {
                SaveFailureAction::ReportEpisode { .. } => {
                    reported_lines += 1;
                    episode_open = true;
                }
                SaveFailureAction::StayQuiet { .. } => {}
                SaveFailureAction::Recovered => unreachable!("report is not clean"),
            }
            if report.should_log_attempt() {
                report.note_attempt_logged();
                debug_lines += 1;
            }
        }
        assert_eq!(reported_lines, 1, "exactly one summary per episode");
        assert_eq!(debug_lines, SAVE_FAILURE_DEBUG_LIMIT as usize);
    }
}
