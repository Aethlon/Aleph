//! The staged, resumable, background indexing pipeline.
//!
//! ## What was wrong before
//!
//! A cold start did everything before the app was useful, and a single changed
//! node risked redoing all of it. Concretely, three pieces of work — walking and
//! parsing the tree, ingesting it into the VANTA index, and deriving the graph
//! the memory panel draws — ran with no record of what had already been done,
//! with no boundary between them, and (for the graph) with no output written
//! anywhere at all: [`super::graph::Snapshot`] was recomputed from the whole
//! index on the first read of every session, under the per-project service lock.
//!
//! ## The pipeline
//!
//! Three stages, in order, each with a durable completion record:
//!
//! | stage | what it does | what marks it complete | recorded `input` |
//! |---|---|---|---|
//! | [`Stage::Index`] | the indexer's walk + parse into `haru.db` | a full scan that ran to the end of the queue | the tree digest (`directory_merkle_cache`) |
//! | [`Stage::Symbols`] | [`super::ingest`] into the VANTA store | an ingest that ran to convergence | `index:<tree digest>` |
//! | [`Stage::Graph`] | [`super::graph`]'s whole-index derivation | a record persisted for the current index shape | `shape:<files>/<symbols>/<edges>` |
//!
//! The `input` column is the resume rule, and it is deliberately a different fact
//! per stage: a completion is only a claim about one specific input, and the only
//! way to know whether the claim still holds is to compare the input. So the
//! Index and Symbols stages are pinned to the tree digest and the Graph stage to
//! the index shape — and the graph stage is the one that must be pinned to the
//! shape rather than the digest, because a one-file edit moves the graph without
//! moving the tree digest.
//!
//! ## A `running` row is never trusted
//!
//! Every stage writes `running` before it starts and `complete` (or `failed`)
//! after. A row left `running` is what a crash, a panic, or a cancelled project
//! switch leaves behind, and it is **not** evidence of work: the resume rule
//! requires `complete` *and* a matching input, so an abandoned stage is simply
//! redone. Nothing else has to be careful about half-written state, because the
//! two things a stage writes are each atomic on their own:
//!
//! * the index store writes one [`vanta_index::StoreBatch`] per transaction, so
//!   a batch is all-or-nothing and a crash mid-batch leaves the previous state;
//! * the ledger row and the graph record are each a single statement.
//!
//! ## Nothing here blocks the UI
//!
//! * Stages are submitted to [`crate::memory::scheduler::MemoryScheduler`], the
//!   lane-based background runner the memory subsystem already uses. Nothing in
//!   this module is called from a Tauri command on the main thread.
//! * The walk and the file reads happen with no lock held, as they always did.
//! * The service lock is taken per ingest batch (existing behaviour) and, for
//!   the graph, **only long enough to read its inputs**: the record is derived
//!   from a cloned [`vanta_index::Index`] with the lock released, and only the
//!   tiny process-wide cache is touched to install the result. The alternative —
//!   deriving under the lock — is the "one global mutex stalls everything" failure
//!   the brief warns about, and `vanta_index_stats` polls on a timer.
//!
//! ## Incremental updates do not go through a rebuild
//!
//! A file that changes is not a reason to re-walk a repository. The watcher calls
//! [`apply_file_change`], which updates **that file's slice only** through
//! [`VantaService::reindex_source`] — one parse, one transaction, that file's
//! retractions and the edges that touch them — and then reschedules only the
//! graph stage. A deletion is the same idea via [`retract_path`]. A change that
//! cannot be made correct that way, a *rename*, still goes down the full path, and
//! [`retract_path`]+`apply_file_change` is what it amounts to.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use lazy_static::lazy_static;
use parking_lot::Mutex;
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use tauri::Manager;

use super::graph::{self, SnapshotRecord};
use super::ingest::{self, IngestReport};
use super::service::VantaService;

/// How many stage transitions the in-process ring keeps.
///
/// The same bargain `event_bus` makes: enough to reconstruct what a session did,
/// bounded so a long-lived process cannot grow a list without limit.
const STAGE_RING: usize = 512;

// -- The three stages ---------------------------------------------------------

/// One step of the pipeline.
///
/// Ordered, and the order is load-bearing: symbols need the index, and the graph
/// needs the symbols. There is deliberately no fourth stage — the pieces that
/// exist today (impact analysis, dependency refresh, the digest) are *reads* of
/// what these three produce, not stages of their own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    /// The indexer's walk and parse into the project database.
    Index,
    /// Parsing the tree into the VANTA index store.
    Symbols,
    /// The whole-index graph derivation the memory panel draws.
    Graph,
}

impl Stage {
    /// Every stage, in pipeline order.
    pub const ALL: [Stage; 3] = [Stage::Index, Stage::Symbols, Stage::Graph];

    /// The ledger's key for this stage. Stable, because a row written by one build
    /// has to be readable by the next.
    pub fn as_str(self) -> &'static str {
        match self {
            Stage::Index => "index",
            Stage::Symbols => "symbols",
            Stage::Graph => "graph",
        }
    }

    pub fn parse(name: &str) -> Option<Stage> {
        Stage::ALL.into_iter().find(|s| s.as_str() == name)
    }
}

/// Where a stage got to.
///
/// `Running` exists so an abandoned stage is *visible* as abandoned rather than
/// as absent — but it is never read as done. See the module docs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StageStatus {
    Running,
    Complete,
    Failed,
}

impl StageStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            StageStatus::Running => "running",
            StageStatus::Complete => "complete",
            StageStatus::Failed => "failed",
        }
    }

    fn parse(name: &str) -> Option<StageStatus> {
        match name {
            "running" => Some(StageStatus::Running),
            "complete" => Some(StageStatus::Complete),
            "failed" => Some(StageStatus::Failed),
            _ => None,
        }
    }
}

/// One stage's durable record.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StageRecord {
    pub stage: Stage,
    pub status: StageStatus,
    /// The fingerprint the completion is a claim about. See the module docs.
    pub input: String,
    /// The revision the stage left the store at.
    pub revision: u64,
    pub started_ms: i64,
    pub updated_ms: i64,
    /// Free-form: file counts, the reason a stage failed, what a rebuild cost.
    pub detail: Option<String>,
}

impl StageRecord {
    /// Whether this record is evidence that the stage is done **for `input`**.
    ///
    /// The only definition of "done" in the pipeline, and the only place the
    /// `running`-is-not-trustworthy rule is written down.
    pub fn is_complete_for(&self, input: &str) -> bool {
        self.status == StageStatus::Complete && self.input == input
    }
}

// -- Stage events -------------------------------------------------------------

/// One stage transition.
///
/// Emitted as `indexing-stage`, alongside the existing `indexing-progress` /
/// `indexing-done` / `indexing-error` family rather than replacing any of it: a
/// panel that was reading `indexing-progress` keeps working, and the stage
/// vocabulary is strictly additive.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StageEvent {
    pub dir: String,
    pub stage: Stage,
    /// `running`, `complete`, `failed` or `skipped`.
    pub status: String,
    /// Files or nodes handled, when the stage counts something.
    pub done: usize,
    /// Files or nodes in the stage's scope, when it counts something. `0` means
    /// "not countable", which the frontend renders as a spinner rather than 0%.
    pub total: usize,
    pub revision: u64,
    /// Why, for a `skipped` or a `failed`.
    pub detail: Option<String>,
    pub ts_ms: u64,
}

lazy_static! {
    /// The in-process ring of stage transitions.
    ///
    /// Bounded, and cleared per project on demand. It exists for two reasons that
    /// are the same reason: "what did the pipeline actually do" is a question the
    /// daemon's replay and the tests both want answered, and answering it by
    /// instrumenting call sites is how instrumentation drifts from behaviour.
    static ref STAGE_LOG: Mutex<Vec<StageEvent>> = Mutex::new(Vec::new());
}

/// Publish a stage transition, and append it to the ring.
pub fn publish(event: StageEvent) {
    {
        let mut ring = STAGE_LOG.lock();
        ring.push(event.clone());
        if ring.len() > STAGE_RING {
            let excess = ring.len() - STAGE_RING;
            ring.drain(..excess);
        }
    }
    crate::event_bus::publish(
        crate::events::INDEXING_STAGE,
        serde_json::to_value(&event).unwrap_or_default(),
    );
}

/// The stage transitions recorded so far, oldest first.
pub fn recorded_events() -> Vec<StageEvent> {
    STAGE_LOG.lock().clone()
}

/// Forget a project's transitions.
pub fn forget_events(dir: &str) {
    STAGE_LOG.lock().retain(|e| e.dir != dir);
}

fn emit(
    dir: &str,
    stage: Stage,
    status: &str,
    done: usize,
    total: usize,
    revision: u64,
    detail: Option<String>,
) {
    publish(StageEvent {
        dir: dir.to_string(),
        stage,
        status: status.to_string(),
        done,
        total,
        revision,
        detail,
        ts_ms: chrono::Utc::now().timestamp_millis() as u64,
    });
}

// -- Scheduling ---------------------------------------------------------------

/// Submit a full pass to the background runner.
///
/// [`crate::memory::scheduler::MemoryScheduler`] is the lane-based runner the
/// memory subsystem already uses, and this reuses it rather than adding a second
/// job system: the `Workspace` lane is exactly "a long job that must not delay
/// what the user is looking at right now".
///
/// The submitted action **spawns a thread** rather than running inline, and that
/// is not decoration. The scheduler runs one action at a time on its own worker,
/// so an action that blocked for the length of a repository ingest would hold up
/// every other queued task in every lane — memory compression, a digest rebuild —
/// behind it. Spawning keeps lane admission and ordering with the scheduler and
/// keeps the long tail off the lane's thread. A run per pass is also what makes
/// cancellation meaningful: a pass is a thread that can be abandoned.
pub fn schedule(app_handle: &tauri::AppHandle, dir: &str) {
    let Some(scheduler) = app_handle.try_state::<crate::memory::scheduler::MemoryScheduler>()
    else {
        return;
    };
    let app = app_handle.clone();
    let dir = dir.to_string();
    tauri::async_runtime::block_on(scheduler.submit(
        crate::memory::scheduler::PriorityLane::Workspace,
        format!("vanta_pipeline_resume:{dir}"),
        move || {
            std::thread::Builder::new()
                .name("haru-vanta-pipeline".to_string())
                .spawn(move || run_in_background(&app, &dir))
                .ok();
        },
    ));
}

/// Submit one file's incremental update.
///
/// The `Workspace` lane for the same reason, and the same spawn. The work is one
/// parse and one store transaction rather than a repository walk, but it happens
/// per debounced watcher event, and a burst of saves is exactly when the UI must
/// not be waiting behind anything.
///
/// **A dropped submission is not lost work.** `MemoryScheduler::submit` ignores a
/// send that would block on a full lane, so a checkout touching ten thousand files
/// can lose the tail of its incremental updates. What catches it is the
/// [`retract`] path on the other side and, ultimately, the next full ingest: the
/// store is a cache of the tree, and the tree is the source. Losing an update
/// therefore degrades to "stale until the next pass", not to a corrupt index —
/// which is the whole reason a dropped update is survivable at all.
pub fn schedule_file_change(app_handle: &tauri::AppHandle, dir: &str, path: &Path) {
    let Some(scheduler) = app_handle.try_state::<crate::memory::scheduler::MemoryScheduler>()
    else {
        return;
    };
    let app = app_handle.clone();
    let dir = dir.to_string();
    let path = path.to_path_buf();
    tauri::async_runtime::block_on(scheduler.submit(
        crate::memory::scheduler::PriorityLane::Workspace,
        format!("vanta_incremental:{}", path.display()),
        move || {
            let app = app.clone();
            let dir = dir.clone();
            let path = path.clone();
            std::thread::Builder::new()
                .name("haru-vanta-incremental".to_string())
                .spawn(move || {
                    if let Err(e) = update_file_and_reschedule(&app, &dir, &path) {
                        tracing::warn!(dir, path = %path.display(), "vanta incremental update failed: {e}");
                    }
                })
                .ok();
        },
    ));
}

/// One incremental update, then whatever the change invalidated.
///
/// The graph reschedule is the whole reason this is a function: a changed file
/// moves the index shape, so the persisted graph record is stale, and re-deriving
/// it is a background job rather than something the file change should wait for.
fn update_file_and_reschedule(
    app_handle: &tauri::AppHandle,
    dir: &str,
    path: &Path,
) -> Result<(), String> {
    let Some(shared) = super::service::global_registry().get(&PathBuf::from(dir)) else {
        // No open service means no index to keep current. The next ingest or
        // pipeline pass will read the file, so this is not lost work.
        return Ok(());
    };
    let outcome = apply_file_change(&shared, dir, path)?;
    match outcome {
        FileOutcome::Unchanged | FileOutcome::NotIndexable => Ok(()),
        FileOutcome::Reindexed { retracted, .. } => {
            tracing::debug!(dir, path = %path.display(), retracted, "vanta: incrementally reindexed");
            schedule(app_handle, dir);
            Ok(())
        }
    }
}

/// Retract a deleted file, and reschedule whatever the deletion invalidated.
///
/// The whole-file half of the incremental path, and the same shape as
/// [`update_file_and_reschedule`]: the store is corrected immediately and the
/// graph is rebuilt in the background.
pub fn retract(dir: &str, path: &Path) -> Result<bool, String> {
    let removed = super::ingest::retract_path(dir, path)?;
    if removed {
        // The index shape moved, so the persisted graph record no longer describes
        // it. A pass will find the graph stage pending and nothing else.
        graph::invalidate(dir);
    }
    Ok(removed)
}

/// A pass, from a background thread, with every failure contained.
///
/// Nothing here may panic into the caller's thread: this runs inside a tokio
/// worker spawned by the scheduler, and a panic there takes down every later task
/// in the loop. So each fallible step is caught and logged, and the world is
/// saved best-effort exactly as it was before the pipeline existed.
fn run_in_background(app_handle: &tauri::AppHandle, dir: &str) {
    let conn = match crate::db::get_db_connection(app_handle, dir) {
        Ok(conn) => conn,
        Err(e) => {
            tracing::warn!(dir, "vanta pipeline: opening the project database: {e}");
            return;
        }
    };
    let Some(shared) = super::service::global_registry().get(&PathBuf::from(dir)) else {
        tracing::debug!(
            dir,
            "vanta pipeline: no open service; the project is not bootstrapped"
        );
        return;
    };
    match run(&conn, &shared, dir) {
        Ok(report) => {
            tracing::info!(
                dir,
                ran = ?report.ran,
                resumed = report.resumed.len(),
                abandoned = ?report.abandoned,
                failed = ?report.failed,
                graph_nodes = report.graph_nodes,
                from_store = report.graph_from_store,
                "vanta pipeline pass finished"
            );
        }
        Err(e) => tracing::warn!(dir, "vanta pipeline pass failed: {e}"),
    }
    // The world the stages produced is saved last and best-effort: the index is
    // already durable, and losing this only loses agents, claims, rules and the
    // event log.
    if let Err(e) = super::commands::persist_world(app_handle, dir) {
        tracing::debug!(
            dir,
            "vanta pipeline: saving the world afterwards failed: {e}"
        );
    }
}

// -- The ledger ---------------------------------------------------------------

/// Create the ledger and the graph-record tables if they are absent.
///
/// `db::schema` already does this for every pooled connection, so this is only
/// reached by a caller that opened its own connection — and by the tests, which
/// is exactly the point: a stage record is not testable if the only way to get a
/// table into existence is to boot the whole app.
pub fn ensure_tables(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS haru_pipeline_stages (
             stage      TEXT PRIMARY KEY,
             status     TEXT NOT NULL,
             input      TEXT NOT NULL DEFAULT '',
             revision   INTEGER NOT NULL DEFAULT 0,
             started_ms INTEGER NOT NULL DEFAULT 0,
             updated_ms INTEGER NOT NULL DEFAULT 0,
             detail     TEXT
         );
         CREATE INDEX IF NOT EXISTS idx_haru_pipeline_stages_status
             ON haru_pipeline_stages(status);
         CREATE TABLE IF NOT EXISTS haru_graph_snapshots (
             dir_key      TEXT PRIMARY KEY,
             files        INTEGER NOT NULL,
             symbols      INTEGER NOT NULL,
             edges        INTEGER NOT NULL,
             revision     INTEGER NOT NULL,
             built_ms     INTEGER NOT NULL,
             payload_json TEXT NOT NULL
         );",
    )
}

/// Every stage record, keyed by stage. A stage with no row is absent rather than
/// unknown — "we have never run this" is the correct reading and is what makes a
/// cold start run everything.
pub fn read_ledger(conn: &Connection) -> rusqlite::Result<BTreeMap<Stage, StageRecord>> {
    let mut stmt = conn.prepare(
        "SELECT stage, status, input, revision, started_ms, updated_ms, detail
         FROM haru_pipeline_stages",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, i64>(3)?,
            row.get::<_, i64>(4)?,
            row.get::<_, i64>(5)?,
            row.get::<_, Option<String>>(6)?,
        ))
    })?;
    let mut out = BTreeMap::new();
    for row in rows {
        let (stage, status, input, revision, started, updated, detail) = row?;
        // A row naming a stage or a status this build does not know is skipped
        // rather than guessed at: it came from a different build, and treating it
        // as "not done" is the safe reading.
        let (Some(stage), Some(status)) = (Stage::parse(&stage), StageStatus::parse(&status))
        else {
            continue;
        };
        out.insert(
            stage,
            StageRecord {
                stage,
                status,
                input,
                revision: revision.max(0) as u64,
                started_ms: started,
                updated_ms: updated,
                detail,
            },
        );
    }
    Ok(out)
}

/// Mark a stage as in flight.
///
/// Written **before** the work starts, and that ordering is the crash-safety: a
/// process that dies during a stage leaves a `running` row, which the resume rule
/// refuses to count. A stage that wrote its completion first and crashed after
/// would leave a `complete` row describing work that may not have happened.
pub fn begin_stage(conn: &Connection, stage: Stage, input: &str) -> Result<(), String> {
    let now = chrono::Utc::now().timestamp_millis();
    conn.execute(
        "INSERT INTO haru_pipeline_stages (stage, status, input, revision, started_ms, updated_ms, detail)
         VALUES (?1, 'running', ?2, 0, ?3, ?3, NULL)
         ON CONFLICT(stage) DO UPDATE SET status = 'running', input = ?2,
             started_ms = ?3, updated_ms = ?3, detail = NULL",
        params![stage.as_str(), input, now],
    )
    .map_err(|e| format!("vanta pipeline: recording {} as running: {e}", stage.as_str()))?;
    Ok(())
}

/// Mark a stage complete for `input`, at `revision`.
pub fn complete_stage(
    conn: &Connection,
    stage: Stage,
    input: &str,
    revision: u64,
    detail: Option<String>,
) -> Result<(), String> {
    let now = chrono::Utc::now().timestamp_millis();
    conn.execute(
        "INSERT INTO haru_pipeline_stages (stage, status, input, revision, started_ms, updated_ms, detail)
         VALUES (?1, 'complete', ?2, ?3, ?4, ?4, ?5)
         ON CONFLICT(stage) DO UPDATE SET status = 'complete', input = ?2, revision = ?3,
             updated_ms = ?4, detail = ?5",
        params![stage.as_str(), input, revision, now, detail],
    )
    .map_err(|e| format!("vanta pipeline: recording {} as complete: {e}", stage.as_str()))?;
    Ok(())
}

/// Mark a stage failed.
///
/// Distinct from `running` so a stage that keeps failing is visible as failing
/// rather than as never attempted — and it is *not* trusted either: the resume
/// rule only ever counts `complete`.
pub fn fail_stage(
    conn: &Connection,
    stage: Stage,
    input: &str,
    detail: &str,
) -> Result<(), String> {
    let now = chrono::Utc::now().timestamp_millis();
    conn.execute(
        "INSERT INTO haru_pipeline_stages (stage, status, input, revision, started_ms, updated_ms, detail)
         VALUES (?1, 'failed', ?2, 0, ?3, ?3, ?4)
         ON CONFLICT(stage) DO UPDATE SET status = 'failed', input = ?2, updated_ms = ?3, detail = ?4",
        params![stage.as_str(), input, now, detail],
    )
    .map_err(|e| format!("vanta pipeline: recording {} as failed: {e}", stage.as_str()))?;
    Ok(())
}

/// Drop a stage's record, so the next run treats it as never attempted.
///
/// Used when something invalidates a stage *outright* rather than moving its
/// input — a full re-index, where the tree digest is about to change and no
/// completion can be claimed about the new tree yet.
pub fn clear_stage(conn: &Connection, stage: Stage) -> Result<(), String> {
    conn.execute(
        "DELETE FROM haru_pipeline_stages WHERE stage = ?1",
        params![stage.as_str()],
    )
    .map_err(|e| format!("vanta pipeline: clearing {}: {e}", stage.as_str()))?;
    Ok(())
}

// -- The graph record ---------------------------------------------------------

/// Persist a graph record for a project. One statement, so it is atomic.
pub fn persist_record(conn: &Connection, dir: &str, record: &SnapshotRecord) -> Result<(), String> {
    let payload = serde_json::to_string(record)
        .map_err(|e| format!("vanta pipeline: encoding the graph record: {e}"))?;
    conn.execute(
        "INSERT INTO haru_graph_snapshots (dir_key, files, symbols, edges, revision, built_ms, payload_json)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT(dir_key) DO UPDATE SET files = ?2, symbols = ?3, edges = ?4,
             revision = ?5, built_ms = ?6, payload_json = ?7",
        params![
            super::service::normalise_dir(Path::new(dir)),
            record.files as i64,
            record.symbols as i64,
            record.edges as i64,
            record.revision as i64,
            chrono::Utc::now().timestamp_millis(),
            payload,
        ],
    )
    .map_err(|e| format!("vanta pipeline: persisting the graph record: {e}"))?;
    Ok(())
}

/// The record for a project **if** it still describes an index of shape `shape`.
///
/// The shape is checked against the row *and* against the payload, because the
/// row is what a query planner can use and the payload is what a reader trusts;
/// a row that disagrees with its own payload is not a cache hit.
pub fn load_record(
    conn: &Connection,
    dir: &str,
    shape: (usize, u64, usize),
) -> Option<SnapshotRecord> {
    let row: Option<(i64, i64, i64, String)> = conn
        .query_row(
            "SELECT files, symbols, edges, payload_json FROM haru_graph_snapshots
             WHERE dir_key = ?1",
            params![super::service::normalise_dir(Path::new(dir))],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()
        .ok()?;
    let (files, symbols, edges, payload) = row?;
    if files != shape.0 as i64 || symbols != shape.1 as i64 || edges != shape.2 as i64 {
        return None;
    }
    let record: SnapshotRecord = serde_json::from_str(&payload).ok()?;
    if record.shape() != shape {
        return None;
    }
    Some(record)
}

// -- Cancellation -------------------------------------------------------------

/// Per-project cancellation, one epoch per project.
///
/// A stage captures the epoch when it starts and re-reads it before it commits
/// anything. `IndexerManager::stop` — which runs on every project switch and on
/// every fresh full re-index — bumps every project's epoch, so a stage that was
/// mid-flight finds a different number and abandons itself instead of writing a
/// completion row for a tree that is no longer the one on screen.
///
/// The alternative, and the reason this is not just a `bool`: a boolean cannot
/// distinguish "cancelled before I started" from "cancelled while I was working",
/// so a stage that had already begun would happily finish and write a row saying
/// it had completed for an input that is now historical.
struct Epochs {
    map: Mutex<BTreeMap<String, Arc<AtomicU64>>>,
}

lazy_static! {
    static ref EPOCHS: Epochs = Epochs {
        map: Mutex::new(BTreeMap::new()),
    };
}

fn epoch_for(dir: &str) -> Arc<AtomicU64> {
    let key = super::service::normalise_dir(Path::new(dir));
    let mut map = EPOCHS.map.lock();
    Arc::clone(
        map.entry(key)
            .or_insert_with(|| Arc::new(AtomicU64::new(0))),
    )
}

/// The current epoch for a project. A stage holds the value it started at and
/// compares it with [`still_current`].
pub fn current_epoch(dir: &str) -> u64 {
    epoch_for(dir).load(Ordering::SeqCst)
}

/// Abandon every in-flight stage, in every project.
pub fn cancel_all() {
    let map = EPOCHS.map.lock();
    for epoch in map.values() {
        epoch.fetch_add(1, Ordering::SeqCst);
    }
}

/// Abandon the in-flight stages of one project.
pub fn cancel(dir: &str) {
    epoch_for(dir).fetch_add(1, Ordering::SeqCst);
}

/// Whether a stage that started at `epoch` may still commit.
pub fn still_current(dir: &str, epoch: u64) -> bool {
    current_epoch(dir) == epoch
}

// -- Inputs -------------------------------------------------------------------

/// The fingerprint a stage's completion is a claim about.
pub struct StageInputs {
    /// The tree digest, as recorded by the indexer in `directory_merkle_cache`.
    /// Empty when no scan has ever completed, which makes every stage incomplete
    /// — the right answer for a project that has never been indexed.
    pub tree: String,
    /// The index shape the graph stage must describe.
    pub shape: (usize, u64, usize),
    /// The store revision the symbols stage left the index at.
    pub revision: u64,
}

impl StageInputs {
    /// What the Index stage's completion refers to.
    pub fn index_input(&self) -> String {
        format!("tree:{}", self.tree)
    }

    /// What the Symbols stage's completion refers to.
    ///
    /// Pinned to the tree the ingest was asked to describe, so a scan that finds
    /// the tree has moved invalidates it. An *incremental* update does not: it
    /// keeps the claim true by construction, because after it the store describes
    /// the file as it is on disk, which is all the claim ever was.
    pub fn symbols_input(&self) -> String {
        format!("index:{}", self.tree)
    }

    /// What the Graph stage's completion refers to.
    pub fn graph_input(&self) -> String {
        format!("shape:{}/{}/{}", self.shape.0, self.shape.1, self.shape.2)
    }
}

/// The tree digest the indexer last recorded for a project, or `""`.
pub fn tree_digest(conn: &Connection, dir: &str) -> String {
    conn.query_row(
        "SELECT merkle_hash FROM directory_merkle_cache WHERE dir_path = ?1",
        params![dir],
        |row| row.get::<_, String>(0),
    )
    .optional()
    .ok()
    .flatten()
    .unwrap_or_default()
}

/// The inputs for a project, read from the ledger, the Merkle cache and the live
/// index shape.
///
/// The shape is passed in rather than read here, because the caller has to hold
/// the service lock to ask for it and this function is called with that lock
/// already released.
pub fn read_inputs(
    conn: &Connection,
    dir: &str,
    shape: (usize, u64, usize),
    revision: u64,
) -> StageInputs {
    StageInputs {
        tree: tree_digest(conn, dir),
        shape,
        revision,
    }
}

/// The stages that are **not** done for these inputs, in pipeline order.
///
/// The whole resume rule, in one function and one place: `complete` *and* a
/// matching input. A `running` or `failed` row, a missing row, and a row pinned
/// to a different input are all the same answer — run it.
///
/// `dir` is needed for the graph stage's extra check, because a stage's claim is
/// two things: the ledger row *and*, for the graph, the record it wrote.
pub fn pending_stages(
    conn: &Connection,
    dir: &str,
    inputs: &StageInputs,
) -> Result<Vec<Stage>, String> {
    let ledger =
        read_ledger(conn).map_err(|e| format!("vanta pipeline: reading the ledger: {e}"))?;
    let mut out = Vec::new();
    for stage in Stage::ALL {
        let input = stage_input(inputs, stage);
        let done = ledger
            .get(&stage)
            .is_some_and(|record| record.is_complete_for(&input));
        // The graph stage additionally needs its *output*: a complete ledger row
        // with no record on disk is a stage whose payload went missing, and
        // serving a graph panel an empty graph because the ledger said so would
        // be the worst of both.
        let has_payload = stage != Stage::Graph || load_record(conn, dir, inputs.shape).is_some();
        if !done || !has_payload {
            out.push(stage);
        }
    }
    Ok(out)
}

// -- Running the pipeline -----------------------------------------------------

/// What one pass over the pipeline did.
#[derive(Debug, Clone, Default, Serialize)]
pub struct PipelineReport {
    pub dir: String,
    /// Stages that were already complete for the current input and were not run.
    pub resumed: Vec<Stage>,
    /// Stages this pass ran, in the order they ran.
    pub ran: Vec<Stage>,
    /// Stages the indexer owns, which this pass did not and could not run.
    pub deferred: Vec<Stage>,
    /// Stages that started and were abandoned because the project was cancelled.
    pub abandoned: Vec<Stage>,
    /// Stages that failed. The pass continues past a failure, because a project
    /// with a broken graph still has a usable index.
    pub failed: Vec<Stage>,
    pub ingest: Option<IngestReport>,
    /// Nodes and edges in the graph the run left behind.
    pub graph_nodes: usize,
    pub graph_edges: usize,
    /// Whether the graph came from the persisted record rather than a rebuild.
    pub graph_from_store: bool,
    /// The revision the index is at.
    pub revision: u64,
}

/// Run the pipeline for a project, doing only the stages that are not done.
///
/// Safe to call as often as you like: it is the resume path, so a call that finds
/// everything complete does nothing but read the ledger. Safe to call
/// concurrently with itself, too — a second pass finds the first pass's `running`
/// rows, decides they are not done, and does the same work. That is wasteful and
/// harmless, which is a better failure mode than a lock every read has to take.
pub fn run(
    conn: &Connection,
    shared: &parking_lot::Mutex<VantaService>,
    dir: &str,
) -> Result<PipelineReport, String> {
    run_from(conn, shared, dir, current_epoch(dir))
}

/// [`run`], from an explicit epoch.
///
/// The seam the cancellation tests use, and the reason cancellation is *testable*
/// rather than merely claimed: an epoch is the only thing standing between "a
/// stage finished" and "a stage finished for a project that is still on screen",
/// so a caller that supplies a stale one must get a pass that writes nothing.
pub fn run_from(
    conn: &Connection,
    shared: &parking_lot::Mutex<VantaService>,
    dir: &str,
    epoch: u64,
) -> Result<PipelineReport, String> {
    let mut report = PipelineReport {
        dir: dir.to_string(),
        ..Default::default()
    };

    // The shape and revision are read under the lock and copied out; everything
    // after this point runs with the lock released.
    let (shape, revision) = {
        let svc = shared.lock();
        (svc.graph_shape(), svc.revision().value())
    };
    let mut inputs = read_inputs(conn, dir, shape, revision);
    let mut pending = pending_stages(conn, dir, &inputs)?;
    report.revision = revision;

    for stage in Stage::ALL {
        if !pending.contains(&stage) {
            report.resumed.push(stage);
            let input = stage_input(&inputs, stage);
            emit(
                dir,
                stage,
                "skipped",
                0,
                0,
                revision,
                Some(format!("already complete for {input}")),
            );
            continue;
        }
        // The index stage is not this module's to run. The indexer owns the walk,
        // the parse workers and the Merkle root, and re-implementing it here would
        // be a second scanner with a second set of ignore rules and a second
        // answer for "is this file indexed". It is *recorded* here
        // ([`record_index_stage`]) and reported as deferred when it has not run.
        if stage == Stage::Index {
            report.deferred.push(stage);
            emit(
                dir,
                stage,
                "deferred",
                0,
                0,
                revision,
                Some("owned by the indexer; recorded when its scan completes".to_string()),
            );
            continue;
        }
        if !still_current(dir, epoch) {
            report.abandoned.push(stage);
            emit(
                dir,
                stage,
                "abandoned",
                0,
                0,
                revision,
                Some("the project was closed or superseded".to_string()),
            );
            continue;
        }
        match run_stage(conn, shared, dir, stage, &inputs, epoch) {
            Ok(StageResult {
                ran,
                ingest,
                nodes,
                edges,
                from_store,
                revision,
            }) => {
                // The completion is written only after the work, and only if the
                // project is still the one on screen. A stage that was cancelled
                // in flight leaves its `running` row, which the resume rule
                // refuses to count — so the next run redoes it rather than
                // inheriting a claim nothing vouched for.
                if !still_current(dir, epoch) {
                    report.abandoned.push(stage);
                    emit(
                        dir,
                        stage,
                        "abandoned",
                        nodes,
                        edges,
                        revision,
                        Some("the project was closed or superseded".to_string()),
                    );
                    continue;
                }
                let input = stage_input(&inputs, stage);
                let detail = match ran {
                    Stage::Symbols => ingest.as_ref().map(|ingest| {
                        format!(
                            "indexed {} of {} files, {} symbols, {} edges, {} skipped unchanged",
                            ingest.files_indexed,
                            ingest.files_considered,
                            ingest.symbols,
                            ingest.edges,
                            ingest.skipped_unchanged
                        )
                    }),
                    Stage::Graph => Some(format!(
                        "{nodes} nodes, {edges} edges{}",
                        if from_store { ", restored" } else { ", built" }
                    )),
                    Stage::Index => None,
                };
                if let Err(e) = complete_stage(conn, stage, &input, revision, detail.clone()) {
                    report.failed.push(stage);
                    emit(dir, stage, "failed", nodes, edges, revision, Some(e));
                    continue;
                }
                report.ran.push(stage);
                if let Some(ingest) = ingest {
                    report.ingest = Some(ingest);
                }
                if ran == Stage::Graph {
                    report.graph_nodes = nodes;
                    report.graph_edges = edges;
                    report.graph_from_store = from_store;
                }
                report.revision = revision;
                emit(dir, stage, "complete", nodes, edges, revision, detail);
                // The symbols stage moved the index, so the shape the graph
                // stage's completion refers to has moved with it. Recomputed
                // rather than carried forward, or the graph stage would be
                // recorded complete for a shape the index is no longer in — a
                // claim that is false in exactly the way this whole design is
                // meant to prevent, and one that only the next run would discover.
                if stage == Stage::Symbols {
                    let (shape, revision) = {
                        let svc = shared.lock();
                        (svc.graph_shape(), svc.revision().value())
                    };
                    inputs = read_inputs(conn, dir, shape, revision);
                    pending = pending_stages(conn, dir, &inputs)?;
                }
            }
            Err(message) if message == ABANDONED => {
                report.abandoned.push(stage);
                emit(
                    dir,
                    stage,
                    "abandoned",
                    0,
                    0,
                    revision,
                    Some("the project was closed or superseded".to_string()),
                );
            }
            Err(message) => {
                report.failed.push(stage);
                tracing::warn!(
                    dir,
                    stage = stage.as_str(),
                    "vanta pipeline stage failed: {message}"
                );
                let input = stage_input(&inputs, stage);
                // Recorded as `failed` and not left as `running`: both are "not
                // done", but only one of them says the attempt was made and why,
                // and that difference is the whole value of a ledger.
                let _ = fail_stage(conn, stage, &input, &message);
                emit(dir, stage, "failed", 0, 0, revision, Some(message));
            }
        }
    }
    Ok(report)
}

/// A stage that found its project cancelled. Distinct from a failure, and the
/// difference matters: nothing is wrong, and the next run is expected to redo it.
const ABANDONED: &str = "abandoned";

struct StageResult {
    ran: Stage,
    ingest: Option<IngestReport>,
    nodes: usize,
    edges: usize,
    from_store: bool,
    revision: u64,
}

fn stage_input(inputs: &StageInputs, stage: Stage) -> String {
    match stage {
        Stage::Index => inputs.index_input(),
        Stage::Symbols => inputs.symbols_input(),
        Stage::Graph => inputs.graph_input(),
    }
}

/// Run one stage. `begin` is written before the work, never after.
fn run_stage(
    conn: &Connection,
    shared: &parking_lot::Mutex<VantaService>,
    dir: &str,
    stage: Stage,
    inputs: &StageInputs,
    epoch: u64,
) -> Result<StageResult, String> {
    let input = stage_input(inputs, stage);
    begin_stage(conn, stage, &input)?;
    emit(dir, stage, "running", 0, 0, inputs.revision, None);
    // `Index` is unreachable here — `run_from` reports it as deferred before this
    // is called — and it is listed as a panic rather than a wildcard arm so that
    // adding a fourth stage is a compile error here rather than a stage that
    // silently does nothing.
    let out = match stage {
        Stage::Index => panic!("the index stage is the indexer's; run_from defers it"),
        Stage::Symbols => {
            let (ingest, revision) = run_symbols_stage(shared, dir, epoch)?;
            StageResult {
                ran: stage,
                ingest: Some(ingest),
                nodes: 0,
                edges: 0,
                from_store: false,
                revision,
            }
        }
        Stage::Graph => {
            let (nodes, edges, from_store, revision) = run_graph_stage(conn, shared, dir, epoch)?;
            StageResult {
                ran: stage,
                ingest: None,
                nodes,
                edges,
                from_store,
                revision,
            }
        }
    };
    Ok(out)
}

/// The symbols stage: one ingest over the tree.
///
/// The ingest itself takes the service lock one batch at a time (see
/// [`ingest::ingest_shared`]), so a UI poll interleaves; the pipeline adds no
/// lock of its own here.
///
/// Convergence is what completes the stage, not "the walk finished": the ingest
/// runs up to [`ingest::MAX_INGEST_PASSES`] because a reference resolves against
/// the direct index, which only learns a file once that file's batch is written,
/// so a first pass over a repository sees in-file references and a second sees
/// all of them. A stage that stopped after one pass would be claiming a graph
/// that is missing every cross-file edge.
fn run_symbols_stage(
    shared: &parking_lot::Mutex<VantaService>,
    dir: &str,
    epoch: u64,
) -> Result<(IngestReport, u64), String> {
    let report = ingest::ingest_shared(shared, Path::new(dir))?;
    if !still_current(dir, epoch) {
        return Err(ABANDONED.to_string());
    }
    let revision = shared.lock().revision().value();
    Ok((report, revision))
}

/// The graph stage: hydrate from the persisted record, or derive and persist.
///
/// The derivation is the expensive part — three whole-index passes — and it
/// happens with **no lock held**, on a clone of the index. The lock is taken
/// twice, for two cheap reads: the shape, and then the revision to stamp. The
/// result is installed into the process cache, which is a different lock held for
/// a map insert.
fn run_graph_stage(
    conn: &Connection,
    shared: &parking_lot::Mutex<VantaService>,
    dir: &str,
    epoch: u64,
) -> Result<(usize, usize, bool, u64), String> {
    let (inputs, shape, revision) = {
        let svc = shared.lock();
        let inputs = svc
            .index()
            .graph_inputs()
            .map_err(|e| format!("vanta pipeline: reading the index for the graph: {e}"))?;
        (inputs, svc.graph_shape(), svc.revision().value())
    };

    if let Some(record) = load_record(conn, dir, shape) {
        if !graph::install(dir, &record) {
            return Err("the persisted graph record did not install".to_string());
        }
        return Ok((record.symbols as usize, record.edges, true, revision));
    }

    // No lock is held from here. Three whole-index passes run on a detached copy.
    let record = graph::record_from(&inputs)?;
    if !still_current(dir, epoch) {
        return Err(ABANDONED.to_string());
    }
    persist_record(conn, dir, &record)?;
    // Installed after the write, so the cache never holds a graph the database
    // does not have: an abandoned install is a rebuild, which is slow, and the
    // alternative is a graph that disappears on the next restart.
    graph::install(dir, &record);
    Ok((record.symbols as usize, record.edges, false, revision))
}

/// Record the Index stage as complete. Called by the indexer, which owns the scan.
///
/// `dir` is not read: the ledger lives in the project database, so the row's
/// project scope is the database it was written to. It is taken anyway so a
/// caller cannot record the index stage without also naming the project it is
/// about — the mistake this function exists to prevent is a scan of A recorded as
/// a scan of B, and a signature without `dir` makes that easy to write.
pub fn record_index_stage(
    conn: &Connection,
    dir: &str,
    tree: &str,
    revision: u64,
    detail: Option<String>,
) -> Result<(), String> {
    complete_stage(
        conn,
        Stage::Index,
        &format!("tree:{tree}"),
        revision,
        detail.or_else(|| Some(format!("{dir}: {tree}"))),
    )
}

// -- Incremental updates ------------------------------------------------------

/// What one file's incremental update did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileOutcome {
    /// The bytes are what the store already had; nothing was written.
    Unchanged,
    /// The file was parsed, its slice rewritten, and the retired declarations
    /// counted.
    Reindexed {
        symbols: usize,
        edges: usize,
        retracted: usize,
    },
    /// The path is not one this project indexes (no grammar, oversized, ignored,
    /// or gone by the time the bytes were read).
    NotIndexable,
}

/// Update one file's slice of the index, without touching anything else.
///
/// **The exact path a changed file takes.** The indexer's debounced watcher calls
/// this for every create and modify; nothing here re-walks the tree, and nothing
/// here calls [`ingest::reindex_project`].
///
/// 1. Translate the absolute path to the repository-relative key the store keys
///    files by. Outside the root is an error, not a skip — the store would
///    otherwise have to guess which row to retire.
/// 2. Ask the indexer whether the file is one it indexes at all, and the
///    parser whether a grammar claims it. A file neither accepts is
///    [`FileOutcome::NotIndexable`] and nothing is written.
/// 3. Read the bytes and compare them with the fingerprint the store recorded
///    ([`vanta_index::store::is_stale`]). Identical bytes mean a touched file, a
///    formatter run, or a `git checkout`, and cost one read and one hash.
/// 4. [`VantaService::reindex_source`] — one parse, one store transaction: the
///    file's symbols at their existing ids, the declarations it no longer makes
///    retracted, the out-edges of its own symbols rewritten, and the in-edges of
///    anything retracted removed even where the other end is a different file.
/// 5. One [`ChangeSet`](vanta_incremental::changeset::ChangeSet) commit, so the
///    world's revision line moves by one and readers are told.
/// 6. The graph stage is rescheduled — the index shape has moved, so the
///    persisted record is stale. It runs in the background, off-lock.
pub fn apply_file_change(
    shared: &parking_lot::Mutex<VantaService>,
    dir: &str,
    path: &Path,
) -> Result<FileOutcome, String> {
    let root = PathBuf::from(dir);
    let Some(key) = relative_key(&root, path) else {
        return Err(format!(
            "{} is not under {}, so the index cannot name it",
            path.display(),
            root.display()
        ));
    };
    if !crate::indexer::manager::is_indexable_file(path) {
        return Ok(FileOutcome::NotIndexable);
    }
    if !ingest::parser_accepts(path) {
        return Ok(FileOutcome::NotIndexable);
    }

    let absolute = root.join(&key);
    let content = match std::fs::read_to_string(&absolute) {
        Ok(content) => content,
        // A file the watcher saw change and which is no longer there is a
        // deletion that arrived as a modify; `retract_path` is the answer for it
        // and it is the caller's business to make that call, not ours.
        Err(_) => return Ok(FileOutcome::NotIndexable),
    };

    let known = shared
        .lock()
        .index()
        .content_fingerprints()
        .unwrap_or_default();
    if !vanta_index::store::is_stale(&known, &key, &content) {
        return Ok(FileOutcome::Unchanged);
    }

    let mut svc = shared.lock();
    let base = svc.revision();
    let file = svc
        .reindex_source(&key, &content)
        .map_err(|e| format!("vanta incremental: {e}"))?;
    let changeset = vanta_incremental::changeset::ChangeSet {
        batch_id: base.value().saturating_add(1),
        base_revision: base,
        files: vec![vanta_incremental::changeset::FileChange::new(
            key.clone(),
            vanta_incremental::changeset::FileEvent::Modified,
        )],
    };
    svc.commit_batch(&changeset)
        .map_err(|e| format!("vanta incremental commit: {e}"))?;
    // The graph cache is keyed on the index shape, which just moved, so the
    // snapshot is already a miss — dropping it explicitly is what stops a stale
    // one being handed out if the shape happens to land back on the same counts.
    graph::invalidate(dir);
    Ok(FileOutcome::Reindexed {
        symbols: file.symbols,
        edges: file.edges,
        retracted: file.retracted,
    })
}

/// Repository-relative, forward-slashed form of `path` under `root`.
///
/// The same spelling [`ingest`] keys the store by. Duplicated rather than shared
/// because `ingest`'s is private and a two-line key derivation is not worth a
/// `pub(crate)` on a module that would then have to justify it; the two must stay
/// in step and a test asserts the spellings agree.
fn relative_key(root: &Path, path: &Path) -> Option<String> {
    path.strip_prefix(root)
        .ok()
        .map(|rel| rel.to_string_lossy().replace('\\', "/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn memory() -> Connection {
        let conn = Connection::open_in_memory().expect("in-memory connection");
        ensure_tables(&conn).expect("tables");
        conn
    }

    fn inputs(tree: &str, shape: (usize, u64, usize)) -> StageInputs {
        StageInputs {
            tree: tree.to_string(),
            shape,
            revision: 7,
        }
    }

    #[test]
    fn the_three_stages_are_ordered_and_parse_back() {
        assert_eq!(Stage::ALL, [Stage::Index, Stage::Symbols, Stage::Graph]);
        for stage in Stage::ALL {
            assert_eq!(Stage::parse(stage.as_str()), Some(stage));
        }
        assert_eq!(Stage::parse("nonsense"), None);
    }

    #[test]
    fn a_stage_with_no_record_is_pending() {
        let conn = memory();
        let inputs = inputs("abc", (3, 9, 4));
        assert_eq!(
            pending_stages(&conn, "/tmp/p", &inputs).expect("pending"),
            Stage::ALL.to_vec()
        );
    }

    #[test]
    fn a_complete_stage_is_resumed_and_the_others_still_run() {
        let conn = memory();
        let inputs = inputs("abc", (3, 9, 4));
        complete_stage(&conn, Stage::Symbols, &inputs.symbols_input(), 7, None).expect("complete");

        assert_eq!(
            pending_stages(&conn, "/tmp/p", &inputs).expect("pending"),
            vec![Stage::Index, Stage::Graph]
        );
    }

    #[test]
    fn a_stage_pinned_to_a_different_input_is_not_resumed() {
        // The load-bearing resume test: a completion is a claim about one input,
        // and the tree moving is exactly what makes it false.
        let conn = memory();
        let before = inputs("abc", (3, 9, 4));
        complete_stage(&conn, Stage::Symbols, &before.symbols_input(), 7, None).expect("complete");
        assert!(!pending_stages(&conn, "/tmp/p", &before)
            .expect("before")
            .contains(&Stage::Symbols));

        let after = inputs("def", (3, 9, 4));
        assert!(
            pending_stages(&conn, "/tmp/p", &after)
                .expect("after")
                .contains(&Stage::Symbols),
            "the tree moved, so the ingest must run again"
        );
    }

    #[test]
    fn a_running_stage_is_never_trusted() {
        // The abandoned-mid-work case, and the one a crash leaves. `begin` is
        // written before the work precisely so this row exists: a stage that
        // wrote its completion first and crashed after would leave a `complete`
        // row describing work that may not have happened.
        let conn = memory();
        let inputs = inputs("abc", (3, 9, 4));
        begin_stage(&conn, Stage::Symbols, &inputs.symbols_input()).expect("begin");
        let record = read_ledger(&conn)
            .expect("ledger")
            .get(&Stage::Symbols)
            .cloned()
            .expect("the row is there");
        assert_eq!(record.status, StageStatus::Running);
        assert!(!record.is_complete_for(&inputs.symbols_input()));
        assert!(
            pending_stages(&conn, "/tmp/p", &inputs)
                .expect("pending")
                .contains(&Stage::Symbols),
            "an in-flight stage must be redone, not assumed done"
        );
    }

    #[test]
    fn a_stage_abandoned_mid_work_leaves_a_row_nobody_trusts() {
        // The end-to-end version: begin, lose the project, and check that what is
        // on disk is indistinguishable from never having started.
        let project = sample_project("mid-work");
        let dir = project.dir();
        let conn = project.connect();
        let inputs = StageInputs {
            tree: tree_digest(&conn, &dir),
            shape: (0, 0, 0),
            revision: 0,
        };
        begin_stage(&conn, Stage::Symbols, &inputs.symbols_input()).expect("begin");
        // The project is closed while the ingest is running.
        cancel(&dir);

        let ledger = read_ledger(&conn).expect("ledger");
        let record = ledger.get(&Stage::Symbols).expect("the row is there");
        assert_eq!(record.status, StageStatus::Running);
        assert!(
            pending_stages(&conn, &dir, &inputs)
                .expect("pending")
                .contains(&Stage::Symbols),
            "a later run inherited a claim it should have redone"
        );
        assert_eq!(
            load_record(&conn, &dir, (0, 0, 0)),
            None,
            "an abandoned graph stage left a record behind"
        );
    }

    // -- The pipeline, end to end -------------------------------------------

    /// A throwaway project directory and its two databases, removed on drop.
    ///
    /// Both databases are **files**, deliberately: "survives a restart" can only
    /// be asserted against something a restart would re-open. An in-memory
    /// connection and an in-memory service would make every resume test pass
    /// vacuously.
    struct Project {
        root: PathBuf,
        store: PathBuf,
        ledger: PathBuf,
    }

    impl Project {
        fn new(tag: &str) -> Self {
            let base = std::env::temp_dir().join(format!(
                "haru-pipeline-{tag}-{}-{:?}",
                std::process::id(),
                std::thread::current().id()
            ));
            let _ = std::fs::remove_dir_all(&base);
            std::fs::create_dir_all(&base).expect("project root");
            let project = Project {
                root: base.clone(),
                store: base.join("vanta.db"),
                ledger: base.join("haru.db"),
            };
            // The ledger lives in the project database, which carries the tree
            // digest as well; that is the schema the app uses.
            let conn = project.connect();
            crate::db::schema::initialize_all_tables(&conn).expect("project schema");
            project.record_tree("tree-v1");
            project
        }

        fn dir(&self) -> String {
            self.root.to_string_lossy().to_string()
        }

        /// A fresh connection to the project database — the "reopen" a restart is.
        fn connect(&self) -> Connection {
            let conn = Connection::open(&self.ledger).expect("open the project database");
            ensure_tables(&conn).expect("pipeline tables");
            conn
        }

        fn write(&self, rel: &str, content: &str) {
            let path = self.root.join(rel);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).expect("parent directory");
            }
            std::fs::write(&path, content).expect("write the fixture file");
        }

        /// Record the index stage the way the indexer does when its scan ends.
        fn record_tree(&self, digest: &str) {
            let conn = self.connect();
            crate::db::schema::initialize_all_tables(&conn).expect("project schema");
            conn.execute(
                "INSERT OR REPLACE INTO directory_merkle_cache (dir_path, merkle_hash, file_count, updated_at)
                 VALUES (?1, ?2, 0, 0)",
                rusqlite::params![self.dir(), digest],
            )
            .expect("record the tree digest");
            record_index_stage(&conn, &self.dir(), digest, 0, None)
                .expect("record the index stage");
        }

        /// A service over the on-disk store, which is what a restart re-opens.
        fn service(&self) -> Arc<parking_lot::Mutex<VantaService>> {
            Arc::new(parking_lot::Mutex::new(
                VantaService::open_in(&self.root, &self.store).expect("open the index store"),
            ))
        }
    }

    impl Drop for Project {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    /// A small project: a callee, a caller that calls it, and a bystander.
    fn sample_project(tag: &str) -> Project {
        let project = Project::new(tag);
        project.write("src/callee.rs", "pub fn callee() -> u32 {\n    1\n}\n");
        project.write(
            "src/caller.rs",
            "pub fn caller() -> u32 {\n    callee()\n}\n",
        );
        project.write(
            "src/bystander.rs",
            "pub fn bystander() -> u32 {\n    0\n}\n",
        );
        project
    }

    fn stage_events(dir: &str) -> Vec<(String, String)> {
        recorded_events()
            .into_iter()
            .filter(|e| e.dir == dir)
            .map(|e| (e.stage.as_str().to_string(), e.status))
            .collect()
    }

    #[test]
    fn a_full_run_completes_every_stage_and_survives_a_restart() {
        // The two halves of the requirement, in one test because they are the same
        // claim: a run that marks the stages done, and a second process that
        // re-opens both databases and does none of it again.
        let project = sample_project("full-run");
        let dir = project.dir();
        forget_events(&dir);

        let conn = project.connect();
        let shared = project.service();
        let first = run(&conn, &shared, &dir).expect("the first run");

        assert_eq!(
            first.ran,
            vec![Stage::Symbols, Stage::Graph],
            "the two stages the pipeline owns: {first:?}"
        );
        assert_eq!(
            first.resumed,
            vec![Stage::Index],
            "the indexer recorded its scan, so the index stage is resumed: {first:?}"
        );
        assert!(first.deferred.is_empty(), "{first:?}");
        assert!(first.failed.is_empty(), "{first:?}");
        assert!(!first.graph_from_store, "nothing was persisted yet");
        assert!(
            first.graph_nodes >= 3,
            "the graph has the tree's nodes: {first:?}"
        );

        let ledger = read_ledger(&conn).expect("ledger");
        for stage in Stage::ALL {
            let record = ledger
                .get(&stage)
                .unwrap_or_else(|| panic!("{stage:?} recorded"));
            assert_eq!(
                record.status,
                StageStatus::Complete,
                "{stage:?} is not complete: {record:?}"
            );
        }

        // --- the restart -------------------------------------------------
        drop(shared);
        drop(conn);
        let conn = project.connect();
        let shared = project.service();

        // The index store itself came back: this is not a resume of an in-memory
        // object, it is a fresh service over a file.
        let stats = shared.lock().index_stats();
        assert_eq!(
            stats.files, 3,
            "the reopened store still holds the tree: {stats:?}"
        );
        assert_eq!(stats.symbols, 3, "and its symbols: {stats:?}");
        assert_eq!(stats.edges, 1, "and its edge: {stats:?}");

        forget_events(&dir);
        let second = run(&conn, &shared, &dir).expect("the second run");

        assert!(
            second.ran.is_empty(),
            "a restart must not redo completed work: {second:?}"
        );
        assert_eq!(
            second.resumed,
            Stage::ALL.to_vec(),
            "every stage was already complete: {second:?}"
        );
        assert_eq!(
            stage_events(&dir)
                .iter()
                .map(|(_, status)| status.as_str())
                .collect::<Vec<_>>(),
            vec!["skipped", "skipped", "skipped"],
            "each stage reported itself resumed, in order"
        );
    }

    #[test]
    fn the_graph_stage_is_restored_from_the_store_rather_than_rebuilt() {
        // The point of persisting the record. A rebuild re-runs Louvain and Tarjan
        // over the whole index, which is the cost a cold start should not pay.
        let project = sample_project("graph-store");
        let dir = project.dir();
        let conn = project.connect();
        let shared = project.service();

        let built = run(&conn, &shared, &dir).expect("first run");
        assert!(!built.graph_from_store);
        let shape = {
            let svc = shared.lock();
            svc.graph_shape()
        };
        let stored = load_record(&conn, &dir, shape).expect("a record was persisted");
        drop(shared);
        drop(conn);

        let conn = project.connect();
        let shared = project.service();
        clear_stage(&conn, Stage::Graph).expect("force the stage to run again");
        let second = run(&conn, &shared, &dir).expect("second run");

        assert_eq!(second.ran, vec![Stage::Graph], "{second:?}");
        assert!(second.graph_from_store, "{second:?}");
        assert_eq!(second.graph_nodes, stored.symbols as usize);
        assert_eq!(second.graph_edges, stored.edges);
        assert_eq!(
            load_record(&conn, &dir, shape)
                .expect("still persisted")
                .shape(),
            stored.shape(),
            "the restored record is the one that was written"
        );
    }

    #[test]
    fn a_changed_file_updates_only_its_own_slice() {
        // Asserted directly rather than inferred: a file that no one touched is
        // dropped onto disk, and the incremental path must not see it. Only a
        // re-walk of the tree would index it, so its absence from the index is
        // the proof that no rebuild happened.
        let project = sample_project("incremental");
        let dir = project.dir();
        let conn = project.connect();
        let shared = project.service();
        run(&conn, &shared, &dir).expect("the pipeline");

        let before = edge_triples(&shared);
        let symbols_before = shared.lock().index_stats().symbols;
        assert!(!before.is_empty(), "the fixture has a relationship to lose");

        // A file nobody mentioned, plus an edit to one file that was.
        project.write("src/newcomer.rs", "pub fn newcomer() -> u32 {\n    9\n}\n");
        project.write(
            "src/callee.rs",
            "pub fn callee() -> u32 {\n    2\n}\npub fn extra() -> u32 {\n    3\n}\n",
        );

        let outcome = apply_file_change(&shared, &dir, &project.root.join("src/callee.rs"))
            .expect("the incremental update");
        assert_eq!(
            outcome,
            FileOutcome::Reindexed {
                symbols: 2,
                // `callee`'s body holds no call, so the re-parse resolves no edge;
                // the `u32` return type is a reference with no declaration here.
                edges: 0,
                retracted: 0
            },
            "one file, re-parsed, nothing retracted"
        );

        // Scoped so the guard is released before `edge_triples` takes the lock
        // again: `parking_lot::Mutex` is not reentrant, and a nested acquisition
        // is a hang rather than a failure.
        {
            let svc = shared.lock();
            assert!(
                svc.index().direct().candidates("newcomer").is_empty(),
                "the incremental path walked the tree: an untouched file was indexed"
            );
            assert_eq!(
                svc.index().direct().resolve("extra").len(),
                1,
                "the changed file's new declaration is indexed"
            );
            assert_eq!(
                svc.index().direct().resolve("callee").len(),
                1,
                "the changed file keeps its identity"
            );
            assert_eq!(
                svc.index().direct().resolve("caller").len(),
                1,
                "the untouched sibling keeps its declaration"
            );
            assert_eq!(
                svc.index().direct().resolve("bystander").len(),
                1,
                "the untouched sibling keeps its declaration"
            );
        }

        // The call edge is `caller -> callee`, and `callee`'s *body* changed, not
        // the call, so the edge survives. That is the point of retracting by
        // source: the file's own out-edges are rewritten from the new parse, and
        // the new parse still produces this one.
        let after = edge_triples(&shared);
        assert_eq!(
            after, before,
            "a body-only edit rewrites the file's own edges to the same edges"
        );
        let symbols_after = shared.lock().index_stats().symbols;
        assert_eq!(
            symbols_after,
            symbols_before + 1,
            "exactly one symbol was added"
        );
    }

    #[test]
    fn a_changed_file_does_not_rerun_the_ingest_stage() {
        // The ledger is the witness: the symbols stage is still complete at the
        // same input, so nothing re-walked the tree behind it.
        let project = sample_project("no-reingest");
        let dir = project.dir();
        let conn = project.connect();
        let shared = project.service();
        run(&conn, &shared, &dir).expect("the pipeline");
        project.write(
            "src/bystander.rs",
            "pub fn bystander() -> u32 {\n    5\n}\n",
        );
        apply_file_change(&shared, &dir, &project.root.join("src/bystander.rs"))
            .expect("the incremental update");

        let symbols_before = read_ledger(&conn)
            .expect("ledger")
            .get(&Stage::Symbols)
            .expect("symbols")
            .clone();
        let again = run(&conn, &shared, &dir).expect("the second pass");
        assert!(
            again.ingest.is_none(),
            "an edit must not re-ingest the tree: {again:?}"
        );
        let symbols_after = read_ledger(&conn)
            .expect("ledger")
            .get(&Stage::Symbols)
            .expect("symbols")
            .clone();
        assert_eq!(symbols_before, symbols_after, "the ingest stage moved");
    }

    #[test]
    fn a_file_that_drops_a_declaration_leaves_no_stale_symbol_and_no_stale_edge() {
        // The gap the module docs used to record as open. Two halves, and the
        // second is the one that matters: `vanta_edges` has no foreign key, so an
        // edge whose endpoint was retracted survives in the table, in the
        // influence matrix, and in every walk computed from them.
        let project = Project::new("retract-symbol");
        let dir = project.dir();
        project.write(
            "src/callee.rs",
            "pub fn keep() -> u32 {\n    1\n}\npub fn doomed() -> u32 {\n    2\n}\n",
        );
        project.write(
            "src/caller.rs",
            "pub fn caller() -> u32 {\n    doomed() + keep()\n}\n",
        );
        let conn = project.connect();
        let shared = project.service();
        run(&conn, &shared, &dir).expect("the pipeline");

        {
            let svc = shared.lock();
            assert_eq!(
                svc.index().direct().resolve("doomed").len(),
                1,
                "the fixture should start with the declaration: {:?}",
                svc.index_stats()
            );
            assert_eq!(svc.index_stats().edges, 2, "both calls are indexed");
        }

        project.write("src/callee.rs", "pub fn keep() -> u32 {\n    1\n}\n");
        let outcome = apply_file_change(&shared, &dir, &project.root.join("src/callee.rs"))
            .expect("the incremental update");
        assert_eq!(
            outcome,
            FileOutcome::Reindexed {
                symbols: 1,
                // The re-parse of `callee.rs` resolves no call, and the one edge
                // that dies is `caller -> doomed`, which was another file's to
                // begin with — it is in the retirement, not in the new edges.
                edges: 0,
                retracted: 1
            },
            "one declaration retired"
        );

        {
            let svc = shared.lock();
            assert!(
                svc.index().direct().resolve("doomed").is_empty(),
                "the retracted declaration still resolves"
            );
            assert!(
                svc.index().direct().candidates("doomed").is_empty(),
                "and the name index still offers it"
            );
            assert_eq!(svc.index().direct().resolve("keep").len(), 1, "kept");
            assert_eq!(
                svc.index().direct().resolve("caller").len(),
                1,
                "the caller is untouched"
            );
        }
        // `edge_triples` locks the service itself; holding the guard above
        // while calling it deadlocks parking_lot (non-reentrant).
        let remaining = edge_triples(&shared);
        assert_eq!(
            remaining.len(),
            1,
            "the edge from the *other* file to the retracted declaration survived: {remaining:?}"
        );
        let svc = shared.lock();
        let stats = svc.index_stats();
        assert_eq!(
            stats.symbols, 2,
            "the retracted row is still in the store: {stats:?}"
        );
        assert_eq!(
            stats.edges, 1,
            "a dangling edge is still indexed: {stats:?}"
        );
    }

    #[test]
    fn a_retraction_survives_a_restart_rather_than_coming_back() {
        // The retraction has to be in the store, not only in the in-memory
        // mirrors: a service re-opened from the file is the only thing that
        // decides what a restart sees.
        let project = Project::new("retract-restart");
        let dir = project.dir();
        project.write("src/a.rs", "pub fn gone() -> u32 {\n    1\n}\n");
        let conn = project.connect();
        let shared = project.service();
        run(&conn, &shared, &dir).expect("the pipeline");
        assert_eq!(shared.lock().index_stats().symbols, 1);

        project.write("src/a.rs", "pub fn here() -> u32 {\n    1\n}\n");
        apply_file_change(&shared, &dir, &project.root.join("src/a.rs")).expect("retract");
        drop(shared);
        drop(conn);

        // Nothing is read from the old connection: the reopened service and the
        // reopened ledger are the only sources of the answer.
        let shared = project.service();
        let svc = shared.lock();
        assert!(
            svc.index().direct().resolve("gone").is_empty(),
            "it came back"
        );
        assert_eq!(svc.index().direct().resolve("here").len(), 1);
    }

    #[test]
    fn an_unchanged_file_costs_a_read_and_a_hash() {
        // A `touch`, a `git checkout` and a formatter all move an mtime without
        // moving a byte. The content fingerprint is what makes them free, and this
        // is the assertion that it is consulted at all.
        let project = sample_project("unchanged");
        let dir = project.dir();
        let shared = project.service();
        let conn = project.connect();
        run(&conn, &shared, &dir).expect("the pipeline");

        let before = shared.lock().index_stats();
        let outcome = apply_file_change(&shared, &dir, &project.root.join("src/callee.rs"))
            .expect("the incremental update");
        assert_eq!(outcome, FileOutcome::Unchanged);
        assert_eq!(shared.lock().index_stats(), before, "nothing moved");
    }

    #[test]
    fn a_path_the_pipeline_cannot_name_is_refused_rather_than_guessed_at() {
        let project = sample_project("outside");
        let dir = project.dir();
        let shared = project.service();
        let outside = std::env::temp_dir().join("elsewhere/src/a.rs");
        let err = apply_file_change(&shared, &dir, &outside)
            .expect_err("a path under another project is not this project's file");
        assert!(err.contains("cannot name it"), "{err}");
    }

    #[test]
    fn a_file_no_grammar_claims_is_not_written() {
        let project = sample_project("unparsed");
        let dir = project.dir();
        let shared = project.service();
        project.write("README.md", "# documentation only\n");
        let before = shared.lock().index_stats();
        assert_eq!(
            apply_file_change(&shared, &dir, &project.root.join("README.md"))
                .expect("the incremental update"),
            FileOutcome::NotIndexable
        );
        assert_eq!(
            shared.lock().index_stats(),
            before,
            "a file with no grammar was indexed"
        );
    }

    #[test]
    fn an_abandoned_run_writes_nothing_a_later_run_would_trust() {
        // The cancellation contract, end to end. A stale epoch means the project
        // this pass was working on is no longer the one on screen, so it must
        // leave *no* trace a later run could mistake for work done: no completion
        // row, no persisted graph record, and nothing installed in the cache.
        let project = sample_project("abandoned");
        let dir = project.dir();
        let conn = project.connect();
        let shared = project.service();

        let stale = current_epoch(&dir);
        cancel(&dir);
        forget_events(&dir);
        let report = run_from(&conn, &shared, &dir, stale).expect("the abandoned run");

        assert!(
            report.ran.is_empty(),
            "an abandoned run must not report having run anything: {report:?}"
        );
        assert_eq!(
            report.abandoned,
            vec![Stage::Symbols, Stage::Graph],
            "{report:?}"
        );
        assert!(report.ingest.is_none(), "{report:?}");

        let ledger = read_ledger(&conn).expect("ledger");
        for stage in [Stage::Symbols, Stage::Graph] {
            let done = ledger
                .get(&stage)
                .map(|record| record.status == StageStatus::Complete)
                .unwrap_or(false);
            assert!(!done, "{stage:?} was marked complete by an abandoned run");
        }
        let shape = {
            let svc = shared.lock();
            svc.graph_shape()
        };
        assert_eq!(
            load_record(&conn, &dir, shape),
            None,
            "an abandoned run persisted a graph record"
        );
        assert_eq!(
            graph::snapshot_for(&shared.lock())
                .expect("a snapshot")
                .node_count(),
            0,
            "an abandoned run installed a graph"
        );
        assert_eq!(
            stage_events(&dir),
            vec![
                (Stage::Index.as_str().to_string(), "skipped".to_string()),
                (Stage::Symbols.as_str().to_string(), "abandoned".to_string()),
                (Stage::Graph.as_str().to_string(), "abandoned".to_string()),
            ],
            "the abandonment is observable, in order"
        );

        // And the next run, on a current epoch, does the work.
        let report = run(&conn, &shared, &dir).expect("the recovery run");
        assert_eq!(report.ran, vec![Stage::Symbols, Stage::Graph], "{report:?}");
    }

    #[test]
    fn stage_events_are_published_in_order() {
        // Every stage announces itself before it starts and reports after it
        // finishes, in pipeline order, and a resumed stage says so instead of
        // silently doing nothing. A consumer that renders a progress bar is
        // reading this sequence, so the order is the contract.
        let project = sample_project("order");
        let dir = project.dir();
        let conn = project.connect();
        let shared = project.service();

        forget_events(&dir);
        run(&conn, &shared, &dir).expect("the first run");
        assert_eq!(
            stage_events(&dir),
            vec![
                (Stage::Index.as_str().to_string(), "skipped".to_string()),
                (Stage::Symbols.as_str().to_string(), "running".to_string()),
                (Stage::Symbols.as_str().to_string(), "complete".to_string()),
                (Stage::Graph.as_str().to_string(), "running".to_string()),
                (Stage::Graph.as_str().to_string(), "complete".to_string()),
            ]
        );

        forget_events(&dir);
        run(&conn, &shared, &dir).expect("the second run");
        assert_eq!(
            stage_events(&dir),
            vec![
                (Stage::Index.as_str().to_string(), "skipped".to_string()),
                (Stage::Symbols.as_str().to_string(), "skipped".to_string()),
                (Stage::Graph.as_str().to_string(), "skipped".to_string()),
            ]
        );
    }

    #[test]
    fn a_damaged_graph_record_is_rebuilt_rather_than_trusted() {
        // A payload that will not decode is a miss, not a wedge. The alternative —
        // refusing to start, or serving an empty graph because a row exists — is
        // how one bad column takes a feature down for a project that has everything
        // else in order.
        let project = sample_project("damaged-record");
        let dir = project.dir();
        let conn = project.connect();
        let shared = project.service();
        run(&conn, &shared, &dir).expect("the pipeline");

        conn.execute(
            "UPDATE haru_graph_snapshots SET payload_json = 'not json'",
            [],
        )
        .expect("damage the payload");
        clear_stage(&conn, Stage::Graph).expect("force the stage to run again");
        let report = run(&conn, &shared, &dir).expect("the run");

        assert_eq!(report.ran, vec![Stage::Graph], "{report:?}");
        assert!(report.failed.is_empty(), "{report:?}");
        assert!(
            !report.graph_from_store,
            "a damaged record is not a restore: {report:?}"
        );
        assert!(
            report.graph_nodes >= 3,
            "and the graph was rebuilt: {report:?}"
        );
        let shape = {
            let svc = shared.lock();
            svc.graph_shape()
        };
        assert!(
            load_record(&conn, &dir, shape).is_some(),
            "the rebuilt graph was persisted over the damaged row"
        );
    }

    /// Every edge in the store, as `(source, target)` entity ids, sorted.
    fn edge_triples(shared: &Arc<parking_lot::Mutex<VantaService>>) -> Vec<(u64, u64)> {
        let svc = shared.lock();
        let rows = svc.index().store().load_all().expect("rows");
        let mut out: Vec<(u64, u64)> = rows
            .edges
            .iter()
            .map(|e| (e.source.raw(), e.target.raw()))
            .collect();
        out.sort_unstable();
        out
    }

    #[test]
    fn a_failed_stage_is_never_trusted() {
        let conn = memory();
        let inputs = inputs("abc", (3, 9, 4));
        fail_stage(&conn, Stage::Symbols, &inputs.symbols_input(), "disk full").expect("fail");
        assert!(pending_stages(&conn, "/tmp/p", &inputs)
            .expect("pending")
            .contains(&Stage::Symbols));
    }

    #[test]
    fn a_completed_graph_stage_without_its_record_still_runs() {
        // The ledger and the payload are two halves of one claim. Half of it is
        // not a graph to serve.
        let conn = memory();
        let inputs = inputs("abc", (3, 9, 4));
        complete_stage(&conn, Stage::Graph, &inputs.graph_input(), 7, None).expect("complete");
        assert!(
            pending_stages(&conn, "/tmp/p", &inputs)
                .expect("pending")
                .contains(&Stage::Graph),
            "a completion with no persisted record must be redone"
        );
    }

    #[test]
    fn the_ledger_survives_a_reopen_and_still_says_what_it_said() {
        // The restart test, at the level the ledger can be tested: a fresh
        // connection to the same file reads the same completions, so a resume
        // after a restart does the same work the first one decided not to.
        let path =
            std::env::temp_dir().join(format!("haru-pipeline-ledger-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        {
            let conn = Connection::open(&path).expect("open");
            ensure_tables(&conn).expect("tables");
            let inputs = inputs("abc", (3, 9, 4));
            complete_stage(
                &conn,
                Stage::Index,
                &inputs.index_input(),
                4,
                Some("scan".into()),
            )
            .expect("index");
            complete_stage(&conn, Stage::Symbols, &inputs.symbols_input(), 5, None)
                .expect("symbols");
        }
        {
            let conn = Connection::open(&path).expect("reopen");
            ensure_tables(&conn).expect("tables again");
            let ledger = read_ledger(&conn).expect("ledger");
            assert_eq!(
                ledger.get(&Stage::Index).expect("index").status,
                StageStatus::Complete
            );
            assert_eq!(ledger.get(&Stage::Symbols).expect("symbols").revision, 5);
            let inputs = inputs("abc", (3, 9, 4));
            assert_eq!(
                pending_stages(&conn, "/tmp/project", &inputs).expect("pending"),
                vec![Stage::Graph],
                "the two completed stages must not be redone after a restart"
            );
        }
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_record_row_naming_something_this_build_does_not_know_is_skipped() {
        let conn = memory();
        conn.execute(
            "INSERT INTO haru_pipeline_stages (stage, status, input, revision, started_ms, updated_ms)
             VALUES ('telemetry', 'complete', 'x', 1, 0, 0)",
            [],
        )
        .expect("insert");
        conn.execute(
            "INSERT INTO haru_pipeline_stages (stage, status, input, revision, started_ms, updated_ms)
             VALUES ('graph', 'teleported', 'x', 1, 0, 0)",
            [],
        )
        .expect("insert");
        let ledger = read_ledger(&conn).expect("ledger");
        assert!(ledger.is_empty(), "{ledger:?}");
    }

    #[test]
    fn the_graph_record_round_trips_and_is_ignored_once_the_shape_moves() {
        let conn = memory();
        let record = record_of(2, 5, 3);
        persist_record(&conn, "/tmp/project", &record).expect("persist");

        assert_eq!(
            load_record(&conn, "/tmp/project", (2, 5, 3)),
            Some(record.clone()),
            "a record written for this shape is a hit"
        );
        assert_eq!(
            load_record(&conn, "/tmp/project", (2, 5, 4)),
            None,
            "one more edge and the record describes something else"
        );
        assert_eq!(load_record(&conn, "/other/project", (2, 5, 3)), None);
    }

    #[test]
    fn a_graph_record_whose_row_disagrees_with_its_payload_is_not_a_hit() {
        // The row is what a query can use and the payload is what a reader
        // trusts. If they can disagree, both have to be checked.
        let conn = memory();
        let record = record_of(2, 5, 3);
        persist_record(&conn, "/tmp/project", &record).expect("persist");
        conn.execute(
            "UPDATE haru_graph_snapshots SET files = 9, symbols = 5, edges = 3",
            [],
        )
        .expect("corrupt the row");
        assert_eq!(load_record(&conn, "/tmp/project", (2, 5, 3)), None);
    }

    #[test]
    fn a_malformed_graph_record_is_refused_rather_than_installed() {
        // A truncated write, a column from an older shape, a hand-edited row.
        // Serving it would index `community[member]` on the wrong length and
        // answer with a node from a graph that does not exist.
        let mut record = record_of(2, 5, 3);
        record.labels.pop();
        assert!(!record.is_well_formed());
        assert!(graph::Snapshot::from_record(&record).is_none());
        assert!(!graph::install("/tmp/project", &record));
    }

    #[test]
    fn a_graph_record_naming_an_unknown_relation_is_refused() {
        let mut record = record_of(2, 5, 3);
        record.edge_kind[0] = "telepathy".to_string();
        assert!(!record.is_well_formed());
    }

    #[test]
    fn cancelling_a_project_makes_an_in_flight_stage_unable_to_commit() {
        let dir = std::env::temp_dir().join("haru-pipeline-cancel");
        let dir = dir.to_string_lossy().to_string();
        let epoch = current_epoch(&dir);
        assert!(still_current(&dir, epoch));
        cancel(&dir);
        assert!(
            !still_current(&dir, epoch),
            "a stage that started before the switch must not be allowed to commit"
        );
        // And the next run starts from the new epoch, so it is allowed to.
        let next = current_epoch(&dir);
        assert!(still_current(&dir, next));
    }

    #[test]
    fn cancelling_every_project_reaches_a_project_never_seen_before() {
        // `cancel_all` walks the registered epochs, so a project that has never
        // had a stage is not in the map — which is fine, because it has nothing
        // in flight. This asserts the cheap direction: cancelling all does not
        // break the projects that are in the map.
        let dir = std::env::temp_dir().join("haru-pipeline-cancel-all");
        let dir = dir.to_string_lossy().to_string();
        let epoch = current_epoch(&dir);
        cancel_all();
        assert!(!still_current(&dir, epoch));
    }

    /// A minimal record with the shape the tests above ask for. Small enough to
    /// keep the fixtures readable, big enough that `is_well_formed` has something
    /// to disagree about.
    fn record_of(files: usize, symbols: usize, edges: usize) -> SnapshotRecord {
        let count = symbols;
        let edge_count = edges.min(count.saturating_sub(1));
        SnapshotRecord {
            files,
            symbols: symbols as u64,
            edges: edge_count,
            revision: 11,
            ids: (0..count)
                .map(|n| format!("src/a.rs:{}#0", n + 1))
                .collect(),
            entity: (1..=count as u64).collect(),
            labels: (0..count).map(|n| format!("f{n}")).collect(),
            symbol_kind: vec!["function".to_string(); count],
            files_of: vec![Some("src/a.rs".to_string()); count],
            lines: vec![1; count],
            languages: vec!["rust".to_string(); count],
            community: vec![Some("c0".to_string()); count],
            community_name: vec![Some("crate".to_string()); count],
            edge_src: (0..edge_count).collect(),
            edge_dst: (1..=edge_count).collect(),
            edge_kind: vec!["calls".to_string(); edge_count],
            community_map: (1..=count as u64).map(|e| (e, 0u32)).collect(),
            communities: vec![graph::RecordCommunity {
                id: "c0".to_string(),
                key: Some(0),
                name: "crate".to_string(),
                members: (0..count).collect(),
                cohesion: 1.0,
                member_count: count,
            }],
            cycles: vec![("src/a.rs:1#0".to_string(), "cycle-1".to_string())],
        }
    }
}
