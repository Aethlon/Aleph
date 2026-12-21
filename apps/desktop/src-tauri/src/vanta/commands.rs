//! Tauri commands that expose the Vanta service layer to the frontend.
//!
//! These are read/inspect only. Mutating operations (claims, agent
//! registration, rule edits) are driven by the agent runtime, not the UI — the
//! UI may observe and browse, but it does not get to mint claims or
//! re-register agents behind the harness's back.

use super::digest::{digest_from_snapshot, GraphDigest};
use super::graph::{self, GraphJson};
use super::ingest::{IngestReport, MAX_INGEST_PASSES};
use super::service::{global_registry, Capability, ContextRequest, HarnessLifecycle, VantaService};
use lazy_static::lazy_static;
use serde::Serialize;
use serde_json::Value as Json;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tauri::Emitter;

/// Serialisable view of a registered world agent.
#[derive(Debug, Clone, Serialize)]
pub struct AgentView {
    pub agent_id: String,
    pub role: String,
    pub lifecycle: String,
    /// Every lifecycle state this agent could plausibly be in, given the
    /// coarse `AgentStatus` it maps onto. The mapping back is lossy, so this
    /// is the honest answer rather than a single invented value.
    pub lifecycle_candidates: Vec<String>,
    pub capabilities: Vec<String>,
    /// `(resource_id, path)` pairs — the path is `None` for a file the index
    /// does not know yet.
    pub claims: Vec<Json>,
    pub breached_limits: Vec<String>,
}

/// Serialisable index statistics.
#[derive(Debug, Clone, Serialize)]
pub struct IndexView {
    pub files: usize,
    pub symbols: u64,
    pub edges: usize,
    pub approx_bytes: u64,
    pub revision: u64,
}

/// Full world-state snapshot for the UI.
#[derive(Debug, Clone, Serialize)]
pub struct WorldView {
    pub root: Option<String>,
    pub revision: u64,
    pub summary: String,
    pub agents: Vec<AgentView>,
    /// The world's units of work: id, summary, assignee and state. Bounded by
    /// the number of live runs, not by history; `vanta_tasks` keeps the rest.
    pub tasks: Vec<Json>,
    pub claims: Vec<Json>,
    pub conflicts: Vec<Json>,
    pub rules: Vec<Json>,
    pub index: IndexView,
    pub event_histogram: std::collections::BTreeMap<String, usize>,
    pub recent_events: Vec<Json>,
    /// Where the staged pipeline has got to for this project.
    ///
    /// Additive to the payload every existing caller reads, and the reason a cold
    /// start needs no command of its own: a project opened with nothing in flight
    /// still reports what is done, so the UI can say "ready" without waiting for an
    /// event that may never come.
    pub stages: Vec<super::pipeline::StageRecord>,
}

type Shared = Arc<parking_lot::Mutex<VantaService>>;

lazy_static! {
    /// The last stats read per project.
    ///
    /// `index_stats` must never wait on the service lock (a graph build holds it
    /// for tens of seconds), but answering "not open" while the project is very
    /// much open makes the panel and the prompt lie. A stale count is the honest
    /// middle ground: the shape moves by one file, not by an order of magnitude.
    static ref LAST_INDEX: parking_lot::Mutex<HashMap<String, IndexView>> =
        parking_lot::Mutex::new(HashMap::new());
}

pub(crate) fn service_for(dir: &str) -> Option<Shared> {
    global_registry().get(Path::new(dir))
}

/// Pool keys of every project Vanta still serves, plus nothing else.
fn active_pool_keys() -> Vec<String> {
    global_registry()
        .dirs()
        .iter()
        .map(|dir| crate::db::project_pool_key(dir))
        .collect()
}

/// Close services beyond [`super::service::MAX_OPEN_PROJECTS`], saving first.
///
/// Called from bootstrap, i.e. exactly when a project has just become active
/// and the resident set is known to have changed. Three rules keep this from
/// costing more than it saves:
///
/// * a service whose lock is held is left alone - a run is using it, dropping
///   the registry handle would not free it, and waiting for a graph build would
///   stall the switch;
/// * a world that cannot be saved is kept, never dropped - the project database
///   is the durable copy of claims and tasks;
/// * the store file is untouched. Eviction only forgets in-memory state, and
///   the next activation rebuilds it from the same store.
fn evict_surplus_services(app_handle: &tauri::AppHandle, keep: &str) {
    let registry = global_registry();
    let keep = super::service::normalise_dir(Path::new(keep));
    for victim in registry.lru_victims(super::service::MAX_OPEN_PROJECTS) {
        if victim == keep {
            continue;
        }
        let Some(shared) = registry.get(Path::new(&victim)) else {
            continue;
        };
        let Some(svc) = shared.try_lock() else {
            tracing::debug!(project = %victim, "vanta: service busy; deferring eviction");
            continue;
        };
        let saved = (|| -> Result<(), String> {
            let conn = crate::db::get_db_connection(app_handle, &victim)?;
            svc.save_world(&conn)
                .map_err(|e| format!("saving the world: {e}"))?;
            svc.save_events(&conn)
                .map_err(|e| format!("saving the event log: {e}"))?;
            Ok(())
        })();
        drop(svc);
        if let Err(e) = saved {
            tracing::warn!(
                project = %victim,
                "vanta: keeping a service that could not be saved: {e}"
            );
            continue;
        }
        graph::invalidate(&victim);
        // `LAST_INDEX` is keyed by the dir string as the caller spelled it, so
        // match on the normalised form rather than the registry key.
        LAST_INDEX
            .lock()
            .retain(|k, _| super::service::normalise_dir(Path::new(k)) != victim);
        registry.remove(Path::new(&victim));
        tracing::info!(project = %victim, "vanta: evicted an inactive project's service");
    }
    // A pool per project is the other half of the same retention: page caches
    // and mapped file for a project nobody has open. Projects still in the
    // registry keep theirs, and the user-global pool is never evicted.
    let evicted = crate::db::evict_project_pools_except(&active_pool_keys());
    if evicted > 0 {
        tracing::debug!(pools = evicted, "vanta: evicted inactive project DB pools");
    }
}

/// Where a project's Vanta index lives. A sidecar file rather than a table in
/// `haru.db`: Vanta opens it with its own read-only/writable semantics and
/// rebuilds it wholesale, and mixing that with the pooled per-project database
/// would put two writers on one file.
fn store_path(app_handle: &tauri::AppHandle, dir: &str) -> Result<PathBuf, String> {
    let db_path = crate::db::get_db_path(app_handle, dir)?;
    let parent = db_path
        .parent()
        .ok_or_else(|| "project database path has no parent".to_string())?;
    Ok(parent.join("vanta.db"))
}

/// Open (or return the already-open) Vanta service for a project.
///
/// Called when a project is opened. Until this runs, every other `vanta_*`
/// command answers "not available" — the registry has nothing to hand back.
/// Safe to call repeatedly: the registry returns the existing service without
/// reopening, and a failed open is not cached, so a project on a
/// not-yet-mounted drive recovers on the next attempt.
#[tauri::command]
pub async fn vanta_bootstrap(
    app_handle: tauri::AppHandle,
    dir: String,
    read_only: Option<bool>,
) -> Result<WorldView, String> {
    // Opening the store and restoring the world are filesystem work, and this is
    // called from the UI. Off the main thread, like every other heavy command.
    tauri::async_runtime::spawn_blocking(move || bootstrap_inner(&app_handle, &dir, read_only))
        .await
        .map_err(|e| format!("vanta bootstrap join failed: {e}"))?
}

/// The synchronous bootstrap body, shared by the command and `ensure_indexed`.
pub fn bootstrap_inner(
    app_handle: &tauri::AppHandle,
    dir: &str,
    read_only: Option<bool>,
) -> Result<WorldView, String> {
    let root = PathBuf::from(dir);
    if !root.is_dir() {
        return Err(format!("{} is not a directory", root.display()));
    }
    let store = store_path(app_handle, dir)?;
    let registry = global_registry();

    let svc = if read_only.unwrap_or(false) {
        // Never used for the canonical open — kept so a UI browse of a project
        // HARU is not indexing cannot accidentally take a write lock.
        match registry.open(&root, &store) {
            Ok(s) => s,
            Err(_) => registry
                .in_memory_for(&root)
                .map_err(|e| format!("vanta open failed: {e}"))?,
        }
    } else {
        registry
            .open(&root, &store)
            .map_err(|e| format!("vanta open failed: {e}"))?
    };

    // This project is now the active one, so any service beyond the resident
    // cap belongs to a project nobody is looking at. Evicting here (rather than
    // in the registry) is what lets eviction save a world before dropping it.
    evict_surplus_services(app_handle, dir);

    // Restore the world before anything reads it. Without this, a restart loses
    // every agent, claim, rule and event the previous session observed — the
    // nine `vanta_*` world tables are written by `save_world` and read by
    // `load_world`, and until this line existed nothing called the reader.
    if let Some(rows) = super::ingest::restore_world(&app_handle, &dir) {
        tracing::debug!(project = %dir, rows, "vanta: world restored");
    }

    // The graph is a derived cache, and deriving it on a large repository is the
    // single most expensive thing a cold start can do. The pipeline writes the
    // result to the project database; install it into the process cache *before*
    // the panel's first read, so a restart serves the graph it already had
    // instead of re-running Louvain and Tarjan while the canvas sits empty.
    // A missing or stale record is normal: the pipeline below rebuilds it.
    let conn = crate::db::get_db_connection(&app_handle, &dir).ok();
    if let Some(conn) = conn.as_ref() {
        let shape = {
            let svc = svc.lock();
            svc.graph_shape()
        };
        if let Some(record) = super::pipeline::load_record(conn, &dir, shape) {
            if super::graph::install(&dir, &record) {
                tracing::debug!(
                    project = %dir,
                    nodes = record.symbols,
                    edges = record.edges,
                    "vanta: graph restored from disk"
                );
            }
        }
    }

    // Kick the pipeline off in the background rather than here. This command runs
    // on the main thread, and indexing a repository is tens of seconds; the indexer
    // and the harness both trigger the same work, so a project opened without
    // either still converges. And it *resumes* rather than restarting: a project
    // whose stages are already complete for the current tree does nothing but read
    // two ledgers.
    super::pipeline::schedule(&app_handle, &dir);

    // Read the stage ledger for the view, on the same connection the pipeline uses.
    // A failure here is not a failure of bootstrap — the index is in the service
    // either way — so the view simply reports no stages.
    let stages = conn
        .as_ref()
        .and_then(|conn| super::pipeline::read_ledger(conn).ok())
        .map(|ledger| ledger.into_values().collect())
        .unwrap_or_default();

    // Build the world view from the service we just opened, reusing the same
    // projection the read path uses so bootstrap and poll cannot disagree.
    let mut svc = svc.lock();
    let conflicts = svc.check_conflicts();
    let agents = svc.list_agents();
    let index = index_view(&svc);
    let revision = svc.revision().value();
    let root_str = svc.root().map(|p| p.display().to_string());
    let summary = svc.world_summary();
    let rules: Vec<Json> = svc
        .list_rules()
        .into_iter()
        .map(|r| serde_json::json!({ "kind": r.kind, "scope": r.scope, "detail": r.detail }))
        .collect();
    let histogram = svc
        .event_histogram()
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
    let events = svc
        .recent_events(50)
        .into_iter()
        .map(|e| serde_json::to_value(e).unwrap_or(Json::Null))
        .collect();

    Ok(WorldView {
        root: root_str,
        revision,
        summary,
        agents: agents
            .into_iter()
            .map(|agent| AgentView {
                agent_id: agent.id.clone(),
                role: agent.role.clone(),
                lifecycle: svc
                    .lifecycle_of(&agent.id)
                    .unwrap_or(HarnessLifecycle::Created)
                    .as_str()
                    .to_string(),
                lifecycle_candidates: HarnessLifecycle::candidates_for(agent.status)
                    .iter()
                    .map(|s| s.as_str().to_string())
                    .collect(),
                capabilities: svc
                    .profile(&agent.id)
                    .map(|p| {
                        p.capabilities
                            .iter()
                            .map(|c| c.as_str().to_string())
                            .collect()
                    })
                    .unwrap_or_default(),
                claims: Vec::new(),
                breached_limits: Vec::new(),
            })
            .collect(),
        tasks: svc
            .world()
            .agents()
            .tasks()
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .take(200)
            .map(|task| {
                serde_json::json!({
                    "id": task.id,
                    "summary": task.summary,
                    "assignee": task.assignee,
                    "state": task.state.as_str(),
                })
            })
            .collect(),
        claims: conflicts
            .iter()
            .map(|c| claim_json(c.resource.raw(), c.path.as_deref(), &c.agents))
            .collect(),
        conflicts: conflicts
            .iter()
            .filter(|c| c.agents.len() > 1)
            .map(|c| claim_json(c.resource.raw(), c.path.as_deref(), &c.agents))
            .collect(),
        rules,
        index,
        event_histogram: histogram,
        recent_events: events,
        stages,
    })
}

/// Close a project's Vanta service. The store file is left on disk; only the
/// in-memory world is dropped. Called when a project is closed.
///
/// The world is saved first, which is the whole reason this is worth being a
/// command rather than a map removal: agents, claims, rules and the event log
/// live in the project database, and dropping the service without writing them
/// loses every claim a sub-agent was holding.
#[tauri::command]
pub async fn vanta_shutdown(app_handle: tauri::AppHandle, dir: String) -> bool {
    tauri::async_runtime::spawn_blocking(move || shutdown_inner(&app_handle, &dir))
        .await
        .unwrap_or(false)
}

fn shutdown_inner(app_handle: &tauri::AppHandle, dir: &str) -> bool {
    if service_for(dir).is_none() {
        return false;
    }
    if let Err(e) = persist_world(app_handle, dir) {
        // Keeping the service is the lesser evil: the world is still here and
        // the next attempt will save it, whereas dropping it now loses every
        // claim and task that was never written.
        tracing::warn!("vanta: saving the world at shutdown failed; keeping the service: {e}");
        return false;
    }
    // The snapshot is a derived cache over a service that is about to be closed.
    // Keeping it would hold the whole graph of a project nobody is looking at.
    graph::invalidate(dir);
    let key = super::service::normalise_dir(Path::new(dir));
    LAST_INDEX
        .lock()
        .retain(|k, _| super::service::normalise_dir(Path::new(k)) != key);
    let removed = global_registry().remove(Path::new(dir));
    // The project's SQLite pool is the other half of its footprint. Evicted
    // here, but only for projects Vanta no longer serves.
    crate::db::evict_project_pools_except(&active_pool_keys());
    removed
}

/// Write the world and its event log to the project database.
///
/// Returns `(world rows, event rows)`. Both writes are best effort in the sense
/// that a failure is reported rather than raised — the caller is usually a
/// shutdown path where raising would mean dropping the world anyway.
pub fn persist_world(app_handle: &tauri::AppHandle, dir: &str) -> Result<(usize, usize), String> {
    let Some(shared) = service_for(dir) else {
        return Err(format!("vanta: no service is open for {dir}"));
    };
    let conn = crate::db::get_db_connection(app_handle, dir)?;
    let svc = shared.lock();
    let world = svc
        .save_world(&conn)
        .map_err(|e| format!("vanta: saving the world: {e}"))?;
    let events = svc
        .save_events(&conn)
        .map_err(|e| format!("vanta: saving the event log: {e}"))?;
    Ok((world, events))
}

/// Ingest a project into the Vanta index.
///
/// Runs off the UI thread: a repository scan is measured in tens of seconds and a
/// synchronous command would hold the main thread for all of it. The service lock
/// is taken one batch at a time so `vanta_index_stats` keeps answering while this
/// runs.
///
/// Idempotent. Re-running over an unchanged tree re-parses it and reuses every
/// entity id, so the index converges rather than doubling.
#[tauri::command]
pub async fn vanta_reindex(
    app_handle: tauri::AppHandle,
    dir: String,
) -> Result<IngestReport, String> {
    tauri::async_runtime::spawn_blocking(move || super::ingest::reindex_project(&app_handle, &dir))
        .await
        .map_err(|e| format!("vanta_reindex join failed: {e}"))?
}

fn index_view(svc: &VantaService) -> IndexView {
    let s = svc.index_stats();
    IndexView {
        files: s.files,
        symbols: s.symbols,
        edges: s.edges,
        approx_bytes: s.approx_bytes,
        revision: s.revision,
    }
}

fn claim_json(resource: u64, path: Option<&str>, agents: &[String]) -> Json {
    serde_json::json!({
        "resource": resource,
        "path": path,
        "agents": agents,
    })
}

/// `None` when Vanta has no service open for that directory — the UI should
/// fall back to the legacy `world_get_state` view rather than showing an error.
#[tauri::command]
pub async fn vanta_world_state(dir: String) -> Option<WorldView> {
    world_state(&dir)
}

/// The synchronous world projection. `None` while another thread holds the
/// service (an ingest batch or a graph build): the panel polls, so the next
/// tick is a better answer than a frozen window.
pub fn world_state(dir: &str) -> Option<WorldView> {
    let svc = service_for(dir)?;
    let mut svc = svc.try_lock()?;

    let conflicts = svc.check_conflicts();
    let agents = svc
        .list_agents()
        .into_iter()
        .map(|agent| {
            let profile = svc.profile(&agent.id);
            AgentView {
                agent_id: agent.id.clone(),
                role: agent.role.clone(),
                lifecycle: svc
                    .lifecycle_of(&agent.id)
                    .unwrap_or(HarnessLifecycle::Created)
                    .as_str()
                    .to_string(),
                lifecycle_candidates: HarnessLifecycle::candidates_for(agent.status)
                    .iter()
                    .map(|s| s.as_str().to_string())
                    .collect(),
                capabilities: profile
                    .as_ref()
                    .map(|p| {
                        p.capabilities
                            .iter()
                            .map(|c| c.as_str().to_string())
                            .collect()
                    })
                    .unwrap_or_default(),
                claims: svc
                    .claims_of(&agent.id)
                    .iter()
                    .map(|(id, path)| claim_json(id.raw(), path.as_deref(), &[]))
                    .collect(),
                breached_limits: Vec::new(),
            }
        })
        .collect();

    Some(WorldView {
        root: svc.root().map(|p| p.display().to_string()),
        revision: svc.revision().value(),
        summary: svc.world_summary(),
        agents,
        tasks: svc
            .world()
            .agents()
            .tasks()
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .take(200)
            .map(|task| {
                serde_json::json!({
                    "id": task.id,
                    "summary": task.summary,
                    "assignee": task.assignee,
                    "state": task.state.as_str(),
                })
            })
            .collect(),
        claims: conflicts
            .iter()
            .map(|c| claim_json(c.resource.raw(), c.path.as_deref(), &c.agents))
            .collect(),
        conflicts: conflicts
            .iter()
            .filter(|c| c.agents.len() > 1)
            .map(|c| claim_json(c.resource.raw(), c.path.as_deref(), &c.agents))
            .collect(),
        rules: svc
            .list_rules()
            .into_iter()
            .map(|r| serde_json::json!({ "kind": r.kind, "scope": r.scope, "detail": r.detail }))
            .collect(),
        index: index_view(&svc),
        event_histogram: svc
            .event_histogram()
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect(),
        recent_events: svc
            .recent_events(50)
            .into_iter()
            .map(|e| serde_json::to_value(e).unwrap_or(Json::Null))
            .collect(),
        // No connection is opened here: this command is a *read* of the in-memory
        // world and takes no project directory for the ledger, and a poll that
        // opened a database on a timer would be a worse trade than a panel that
        // learns the stage state from the `indexing-stage` event. Bootstrap
        // carries the authoritative list.
        stages: Vec::new(),
    })
}

/// Index statistics only — cheap enough to poll.
/// Index statistics for an open project, never waiting on the service lock.
///
/// Every caller is a poll or a prompt-context read, so "busy right now" is a
/// valid answer. Blocking here is what froze the window while a first graph
/// build held the lock.
pub fn index_stats(dir: &str) -> Option<IndexView> {
    let svc = service_for(dir)?;
    if let Some(guard) = svc.try_lock() {
        let view = index_view(&guard);
        LAST_INDEX.lock().insert(dir.to_string(), view.clone());
        return Some(view);
    }
    LAST_INDEX.lock().get(dir).cloned()
}

/// Selection must never open a project or wait on an indexing job.
pub(crate) fn cached_index_size(dir: &str) -> Option<usize> {
    LAST_INDEX.try_lock()?.get(dir).map(|view| view.files)
}

#[tauri::command]
pub async fn vanta_index_stats(dir: String) -> Option<IndexView> {
    // Async on purpose: a synchronous Tauri command runs on the main thread,
    // and this is polled by the graph panel on a timer.
    index_stats(&dir)
}

/// Impact of a change: dependency-ranked files, related tests and a risk
/// level. Reads an existing snapshot only; it never builds or refreshes the
/// index, and it degrades to path heuristics without a service.
#[tauri::command]
pub async fn vanta_impact(
    dir: String,
    paths: Vec<String>,
    goal: Option<String>,
) -> super::impact::ImpactReport {
    tauri::async_runtime::spawn_blocking(move || {
        let snapshot = service_for(&dir).and_then(|shared| {
            let guard = shared.try_lock()?;
            super::graph::snapshot_for(&guard).ok()
        });
        super::impact::assess(
            snapshot.as_deref(),
            &paths,
            goal.as_deref().unwrap_or(""),
            &super::retrieval_feedback::FeedbackTable::new(),
            super::impact::DEFAULT_LIMIT,
        )
    })
    .await
    .unwrap_or_else(|_| {
        super::impact::assess(
            None,
            &[],
            "",
            &super::retrieval_feedback::FeedbackTable::new(),
            super::impact::DEFAULT_LIMIT,
        )
    })
}

/// Recent world events, newest first.
#[tauri::command]
pub async fn vanta_recent_events(dir: String, limit: Option<usize>) -> Vec<Json> {
    recent_events(&dir, limit)
}

pub fn recent_events(dir: &str, limit: Option<usize>) -> Vec<Json> {
    let Some(svc) = service_for(dir) else {
        return Vec::new();
    };
    let Some(svc) = svc.try_lock() else {
        return Vec::new();
    };
    svc.recent_events(limit.unwrap_or(50).min(500))
        .into_iter()
        .map(|e| serde_json::to_value(e).unwrap_or(Json::Null))
        .collect()
}

#[tauri::command]
pub fn vanta_notes_list(
    app_handle: tauri::AppHandle,
    dir: String,
    file: Option<String>,
    query: Option<String>,
    limit: Option<usize>,
) -> Result<Vec<super::notes::Note>, String> {
    if dir.trim().is_empty() {
        return Err("vanta_notes_list needs a project directory".to_string());
    }
    let conn = crate::db::get_db_connection(&app_handle, &dir)?;
    let file = file
        .as_deref()
        .map(super::notes::validate_relative_file)
        .transpose()?;
    super::notes::list_notes(
        &conn,
        std::path::Path::new(&dir),
        file.as_deref(),
        query.as_deref(),
        limit.unwrap_or(20),
    )
}

#[tauri::command]
pub fn vanta_notes_sync(
    app_handle: tauri::AppHandle,
    dir: String,
) -> Result<super::notes::SyncReport, String> {
    if dir.trim().is_empty() {
        return Err("vanta_notes_sync needs a project directory".to_string());
    }
    let conn = crate::db::get_db_connection(&app_handle, &dir)?;
    super::notes::sync_notes(&conn, std::path::Path::new(&dir))
}

// -- Graph notes -------------------------------------------------------------
//
// The Graph panel's collaboration surface. Both the person and the agent write
// these rows, so the commands stay thin: validation and identity live in
// `vanta::graph_notes`, and the panel is a view over the same store the agent
// reads with `vanta op=graph_notes`.

#[tauri::command]
pub fn graph_notes_list(
    app_handle: tauri::AppHandle,
    dir: String,
    node_id: Option<String>,
    status: Option<String>,
    file: Option<String>,
    limit: Option<usize>,
) -> Result<Vec<super::graph_notes::GraphNote>, String> {
    if dir.trim().is_empty() {
        return Err("graph_notes_list needs a project directory".to_string());
    }
    let conn = crate::db::get_db_connection(&app_handle, &dir)?;
    super::graph_notes::list_notes(
        &conn,
        node_id.as_deref(),
        status.as_deref(),
        file.as_deref(),
        limit.unwrap_or(500),
    )
}

#[tauri::command]
pub fn graph_note_add(
    app_handle: tauri::AppHandle,
    dir: String,
    node_id: String,
    label: String,
    file: Option<String>,
    line: Option<u64>,
    kind: Option<String>,
    body: String,
    author: Option<String>,
) -> Result<super::graph_notes::GraphNote, String> {
    if dir.trim().is_empty() {
        return Err("graph_note_add needs a project directory".to_string());
    }
    let conn = crate::db::get_db_connection(&app_handle, &dir)?;
    super::graph_notes::add_note(
        &conn,
        super::graph_notes::NewGraphNote {
            node_id,
            label,
            file,
            line,
            kind: kind.unwrap_or_else(|| "note".to_string()),
            body,
            author: author.unwrap_or_else(|| "user".to_string()),
        },
    )
    .map(|note| {
        // The panel and the agent may both be looking at this node; tell every
        // open window rather than making the panel poll a local table.
        let _ = app_handle.emit(
            "haru:graph-notes-changed",
            serde_json::json!({ "id": note.id, "node_id": note.node_id, "status": note.status }),
        );
        note
    })
}

#[tauri::command]
pub fn graph_note_status(
    app_handle: tauri::AppHandle,
    dir: String,
    id: u64,
    status: String,
) -> Result<Option<super::graph_notes::GraphNote>, String> {
    if dir.trim().is_empty() {
        return Err("graph_note_status needs a project directory".to_string());
    }
    let conn = crate::db::get_db_connection(&app_handle, &dir)?;
    let changed = super::graph_notes::set_status(&conn, id, &status)?;
    if let Some(note) = &changed {
        let _ = app_handle.emit(
            "haru:graph-notes-changed",
            serde_json::json!({ "id": note.id, "node_id": note.node_id, "status": note.status }),
        );
    }
    Ok(changed)
}

#[tauri::command]
pub fn graph_note_delete(
    app_handle: tauri::AppHandle,
    dir: String,
    id: u64,
) -> Result<bool, String> {
    if dir.trim().is_empty() {
        return Err("graph_note_delete needs a project directory".to_string());
    }
    let conn = crate::db::get_db_connection(&app_handle, &dir)?;
    let removed = super::graph_notes::delete_note(&conn, id)?;
    if removed {
        let _ = app_handle.emit(
            "haru:graph-notes-changed",
            serde_json::json!({ "id": id, "node_id": null, "status": "deleted" }),
        );
    }
    Ok(removed)
}

#[tauri::command]
pub fn vanta_memory_tree(
    app_handle: tauri::AppHandle,
    dir: String,
) -> Result<Vec<super::memory::MemoryCount>, String> {
    if dir.trim().is_empty() {
        return Err("vanta_memory_tree needs a project directory".to_string());
    }
    let conn = crate::db::get_db_connection(&app_handle, &dir)?;
    super::memory::tree(&conn)
}

#[tauri::command]
pub fn vanta_memory_recall(
    app_handle: tauri::AppHandle,
    dir: String,
    query: Option<String>,
    kind: Option<String>,
    scope: Option<String>,
    scope_id: Option<String>,
    limit: Option<usize>,
) -> Result<Vec<super::memory::VantaMemory>, String> {
    if dir.trim().is_empty() {
        return Err("vanta_memory_recall needs a project directory".to_string());
    }
    let conn = crate::db::get_db_connection(&app_handle, &dir)?;
    let scope = scope.as_deref().unwrap_or("repo");
    // `scope_id` is the session id for session memories and the workspace id for
    // workspace memories. Defaulting it to the project directory (as this
    // command used to) silently matched nothing: the scope filter was right but
    // the id named a different object.
    let explicit_scope_id = scope_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let resolved_scope_id = match scope {
        "user" => None,
        "repo" => Some(explicit_scope_id.unwrap_or(dir.as_str())),
        _ if explicit_scope_id.is_some() => explicit_scope_id,
        _ => {
            return Err(format!(
                "scope {scope:?} needs a scopeId (the session or workspace id)"
            ));
        }
    };
    let revision = index_stats(&dir).map(|stats| stats.revision).unwrap_or(0);
    super::memory::recall(
        &conn,
        query.as_deref().unwrap_or(""),
        kind.as_deref(),
        Some(scope),
        resolved_scope_id,
        limit.unwrap_or(20),
        false,
        revision,
    )
}

/// Live resource claims, and the subset that are actually contended.
///
/// Two layers answer this question: the Vanta world (the narrative board) and
/// the router claim store (what actually refuses a write). They used to
/// disagree — the board said "no claims" while the write path denied a sibling
/// — so this command merges both. The router view is authoritative for what
/// will be enforced; the Vanta view carries the human-readable paths.
/// Build the claims payload from the Vanta world and, when available, the
/// router claim store. Split out so the no-service degradation is testable
/// without an app handle.
fn claims_payload(dir: &str, router: Option<&crate::router::Router>) -> Json {
    let mut claims: Vec<Json> = Vec::new();
    let mut conflicts: Vec<Json> = Vec::new();
    if let Some(shared) = service_for(dir) {
        // Contended service: the router claims below are still returned.
        if let Some(mut svc) = shared.try_lock() {
            for claim in svc.check_conflicts() {
                let row = claim_json(claim.resource.raw(), claim.path.as_deref(), &claim.agents);
                if claim.agents.len() > 1 {
                    conflicts.push(row.clone());
                }
                claims.push(row);
            }
        }
    }

    if let Some(router) = router {
        let now = chrono::Utc::now().timestamp_millis() as u64;
        let root = crate::router::normalize_resource(dir);
        let in_root =
            |resource: &str| resource == root || resource.starts_with(&format!("{root}/"));
        for claim in router.claims().claims(now) {
            if in_root(&claim.resource) {
                claims.push(serde_json::json!({
                    "resource": 0,
                    "path": claim.resource,
                    "agents": [claim.agent_id],
                }));
            }
        }
        let mut seen: std::collections::HashSet<String> = conflicts
            .iter()
            .filter_map(|row| row["path"].as_str().map(str::to_string))
            .collect();
        for conflict in router.claims().conflicts(now) {
            if in_root(&conflict.resource) && seen.insert(conflict.resource.clone()) {
                conflicts.push(serde_json::json!({
                    "resource": 0,
                    "path": conflict.resource,
                    "agents": conflict.agents,
                }));
            }
        }
    }
    serde_json::json!({ "claims": claims, "conflicts": conflicts })
}

#[tauri::command]
pub fn vanta_claims(app_handle: tauri::AppHandle, dir: String) -> Json {
    let router = crate::router::bridge::shared_router(&app_handle);
    claims_payload(&dir, Some(&router))
}

/// Ensure Vanta has an active, populated index (`revision > 0`) for `dir` before
/// returning context/search results from an agent tool call.
pub fn ensure_indexed(app_handle: &tauri::AppHandle, dir: &str) {
    if service_for(dir).is_none() {
        // Bootstrap opens the service and schedules the pipeline itself, so a
        // cold project converges without this call doing the walk inline.
        let _ = bootstrap_inner(app_handle, dir, Some(false));
        return;
    }
    // Open but empty means the previous pass failed or never ran. Scheduling is
    // cheap and resumable; the ingest itself stays off this thread.
    let empty = match index_stats(dir) {
        Some(stats) => stats.files == 0,
        None => true,
    };
    if empty {
        super::pipeline::schedule(app_handle, dir);
    }
}

/// Build a `ContextPackage` for a symbol and render it as prompt text, with
/// the token accounting so the UI can show what the agent was actually given.
///
/// `name` is resolved against the index; Vanta has no free-text planner, so a
/// name that resolves to nothing still yields a package — world state, rules
/// and claims are all real information.
#[tauri::command]
pub async fn vanta_context(dir: String, name: String, include_content: Option<bool>) -> Json {
    tauri::async_runtime::spawn_blocking(move || context_inner(&dir, &name, include_content))
        .await
        .unwrap_or_else(|_| {
            serde_json::json!({ "text": "", "available": false, "error": "vanta context task failed" })
        })
}

pub fn context_inner(dir: &str, name: &str, include_content: Option<bool>) -> Json {
    let Some(svc) = service_for(dir) else {
        return serde_json::json!({ "text": "", "available": false });
    };
    let mut svc = svc.lock();
    let mut req = ContextRequest::for_name(name, name);
    if include_content.unwrap_or(false) {
        req.include_content = true;
    }
    match svc.build_context(&req) {
        Ok(pkg) => {
            let rendered = crate::vanta::context::render_package_bounded(
                &pkg,
                crate::vanta::context::RenderBudget::default(),
            );
            serde_json::json!({
                "available": true,
                "text": rendered.text,
                "data_tokens": rendered.data_tokens,
                "text_tokens": rendered.text_tokens,
                "dropped": rendered.dropped,
            })
        }
        Err(e) => serde_json::json!({ "available": false, "error": e.to_string() }),
    }
}

/// Capability catalogue so the UI can render the permission matrix without
/// hardcoding the list.
#[tauri::command]
pub fn vanta_capabilities() -> Vec<String> {
    Capability::ALL
        .iter()
        .map(|c| c.as_str().to_string())
        .collect()
}

// -- Bounded graph reads ------------------------------------------------------
//
// Four hard-capped commands rather than one `get_memory_graph(dir, focus, depth,
// mode, params)`: every one of them is capped, so the panel can ask for exactly
// as much as it can draw and nothing more. The caps and the payload types live in
// [`super::graph`] and are the same ones the panel already parses.
//
// **None of these carry `#[tauri::command]`, and that is deliberate.** The five
// that `lib.rs` registers are registered through
// [`crate::memory::graph::commands`], a forwarding shim, and the `#[tauri::command]`
// attribute expands to a `macro_rules!` pair (`__cmd__<name>`,
// `__tauri_command_name_<name>`) in the crate-root macro namespace. Two annotated
// functions of the same name anywhere in the crate therefore collide, whatever
// module they are in. The attribute belongs on the shim; these are ordinary async
// functions and can be called directly — which is what `swarm::tools` and
// `memory::graph_engine` do.
//
// A project with no Vanta service open is a normal state, not a failure, so these
// return an error naming it rather than an empty payload. An empty graph and a
// missing graph are different answers and a panel must be able to tell them apart.

// -- graph_build --------------------------------------------------------------

/// Build (or rebuild) the knowledge graph for a project.
///
/// The successor to the `graphify` build: the same trigger, a completely
/// different mechanism. There is no extraction, no dedup and no clustering step
/// here because there is nothing to extract — the graph *is* the Vanta index, and
/// building it means ingesting the project's parseable sources.
pub async fn graph_build(
    app_handle: tauri::AppHandle,
    dir: String,
) -> Result<IngestReport, String> {
    tauri::async_runtime::spawn_blocking(move || super::ingest::reindex_project(&app_handle, &dir))
        .await
        .map_err(|e| format!("graph_build join failed: {e}"))?
}

// -- graph_digest -------------------------------------------------------------

/// The project knowledge digest, as data. Used by the memory panel; the prompt
/// paths use [`digest_text_for_context`] so they pay the snapshot lookup once.
pub async fn graph_digest(
    app_handle: tauri::AppHandle,
    dir: String,
) -> Result<GraphDigest, String> {
    // The handle is part of the registered signature and is not otherwise needed:
    // the service is already open if it is open at all.
    let _ = app_handle;
    let svc = service_for(&dir).ok_or_else(|| format!("no vanta service for {dir}"))?;
    tauri::async_runtime::spawn_blocking(move || {
        let svc = svc.lock();
        let snapshot = graph::snapshot_for(&svc)?;
        Ok(digest_from_snapshot(&svc, &snapshot))
    })
    .await
    .map_err(|e| format!("graph_digest join failed: {e}"))?
}

/// Render the digest as prompt text.
///
/// Empty when the project has no service open, which is what the two callers
/// (`agent::context` and `memory::continuity`) already handle: they ask for a
/// block and skip it if there is nothing to say.
pub fn digest_text_for_context(app_handle: &tauri::AppHandle, dir: &str) -> String {
    let _ = app_handle;
    let Some(shared) = service_for(dir) else {
        return String::new();
    };
    // The turn must start even while the graph stage is rebuilding. A missing
    // digest for one turn is a smaller cost than a stalled prompt.
    let Some(svc) = shared.try_lock() else {
        return String::new();
    };
    match super::digest::digest_text(&svc) {
        Ok(text) => text,
        Err(e) => {
            tracing::debug!("vanta: digest failed for {dir}: {e}");
            String::new()
        }
    }
}

// -- The four bounded reads ---------------------------------------------------

/// Run one bounded read against the project's snapshot, off the UI thread.
///
/// The snapshot is resolved *inside* the blocking closure rather than before it:
/// building it can take a second on a large repository the first time, and doing
/// that on the caller's thread would be a stall the panel cannot explain.
async fn spawn_read<T, F>(cmd: &'static str, dir: String, f: F) -> Result<T, String>
where
    F: FnOnce(&VantaService, &graph::Snapshot, &str) -> Result<T, String> + Send + 'static,
    T: Send + 'static,
{
    let shared = service_for(&dir);
    tauri::async_runtime::spawn_blocking(move || {
        let Some(shared) = shared else {
            return Err(format!("{cmd}: no vanta service for {dir}"));
        };
        let svc = shared.lock();
        let snapshot = graph::snapshot_for(&svc)?;
        f(&svc, &snapshot, &dir)
    })
    .await
    .map_err(|e| format!("{cmd} join failed: {e}"))?
}

/// Top communities by `member_count`, the edges between them, and the
/// zero-degree nodes bucketed into one `unconnected` node.
/// Default 150 nodes / 2,000 edges. `limit` may raise the node budget to 600
/// or lower it to 1; it can never raise the edge cap.
pub async fn graph_overview(dir: String, limit: Option<usize>) -> Result<GraphJson, String> {
    spawn_read("graph_overview", dir, move |_, snapshot, _| {
        graph::overview(snapshot, limit)
    })
    .await
}

/// The most-connected symbols, each as its own node.
///
/// Unlike [`graph_overview`], nothing is collapsed: this is the dependency graph
/// itself rather than a map of it. Default 300 nodes / 6,000 edges; `limit` may
/// raise the node budget to 1,200.
///
/// The node budget is spent on *relationships* rather than on the highest-degree
/// symbols, which is the difference between a connected subgraph and a field of
/// disconnected dots — see [`graph::symbols`] for why the obvious alternative
/// fails on a scale-free graph.
pub async fn graph_symbols(dir: String, limit: Option<usize>) -> Result<GraphJson, String> {
    spawn_read("graph_symbols", dir, move |_, snapshot, _| {
        graph::symbols(snapshot, limit)
    })
    .await
}

/// The file-by-file dependency matrix: which files depend on which files.
///
/// Symbol edges aggregated up to their declaring file, which is the view that
/// answers "if I change this, which files break" — a change lands in files, and
/// the cap is sized for files rather than symbols precisely so it does not have to
/// hide most of the repository to stay legible. Default 400 files; `limit` may
/// raise it to 4,000.
pub async fn graph_file_adjacency(
    dir: String,
    limit: Option<usize>,
) -> Result<graph::FileMatrix, String> {
    spawn_read("graph_file_adjacency", dir, move |_, snapshot, _| {
        graph::file_adjacency(snapshot, limit)
    })
    .await
}

/// The blast radius of a change to `symbol`: every affected file, nearest first,
/// with the symbols in it, the channel each relationship was recorded on, and the
/// confidence it carries.
///
/// `symbol` is a qualified name, a bare name or a raw entity id. `class` is a
/// change-class name and defaults to the narrowest one, so a caller that sends
/// nothing gets "what else is observably affected" rather than the repository.
/// Depth defaults to 2 and is capped at 6.
pub async fn graph_blast(
    dir: String,
    symbol: String,
    class: Option<String>,
    depth: Option<u32>,
    limit: Option<usize>,
) -> Result<super::blast::BlastRadius, String> {
    let shared = service_for(&dir);
    let class = super::blast::parse_class(class.as_deref().unwrap_or_default());
    tauri::async_runtime::spawn_blocking(move || {
        let Some(shared) = shared else {
            return Err(format!("graph_blast: no vanta service for {dir}"));
        };
        let svc = shared.lock();
        let snapshot = graph::snapshot_for(&svc)?;
        super::blast::blast_for(
            &svc,
            &snapshot,
            &symbol,
            class,
            depth.unwrap_or(super::blast::BLAST_DEFAULT_DEPTH),
            limit.unwrap_or(super::blast::BLAST_DEFAULT_FILES),
        )
    })
    .await
    .map_err(|e| format!("graph_blast join failed: {e}"))?
}

/// A bounded weighted adjacency window over the same ranked symbols.
///
/// Sparse: only non-zero cells travel, because shipping the zeros is what makes a
/// matrix view unusable on a real repository. Default 24 x 24; `limit` may raise
/// the side to 60.
pub async fn graph_adjacency(
    dir: String,
    limit: Option<usize>,
) -> Result<graph::AdjacencyMatrix, String> {
    spawn_read("graph_adjacency", dir, move |_, snapshot, _| {
        graph::adjacency(snapshot, limit)
    })
    .await
}

/// The most load-bearing symbols by in-degree, with their cycle membership.
///
/// Default 25 rows; `limit` may raise it to 200.
pub async fn graph_hotspots(
    dir: String,
    limit: Option<usize>,
) -> Result<Vec<graph::HotspotRow>, String> {
    spawn_read("graph_hotspots", dir, move |_, snapshot, _| {
        graph::hotspots(snapshot, limit)
    })
    .await
}

/// The one-hop neighbourhood of any node — a stored id, an aggregate
/// (`community:c0`, `dir:src/memory`, `unconnected:all`), a file path or a symbol
/// name. 500-edge cap, 500-node ceiling, default 120 nodes.
pub async fn graph_expand(
    dir: String,
    node_id: String,
    limit: Option<usize>,
) -> Result<GraphJson, String> {
    spawn_read("graph_expand", dir, move |_, snapshot, dir| {
        graph::expand(snapshot, dir, &node_id, limit)
    })
    .await
}

/// Nodes matching `query`, plus only the edges that connect two of them.
/// 100-node cap, 300-edge cap.
pub async fn graph_search(
    dir: String,
    query: String,
    limit: Option<usize>,
) -> Result<GraphJson, String> {
    spawn_read("graph_search", dir, move |_, snapshot, _| {
        graph::search(snapshot, &query, limit)
    })
    .await
}

/// Shortest route between two nodes (each side is an id, a path, or a name).
/// 200-edge cap, 20,000 visited-node ceiling.
pub async fn graph_path(dir: String, from: String, to: String) -> Result<GraphJson, String> {
    spawn_read("graph_path", dir, move |svc, snapshot, dir| {
        graph::path(svc, snapshot, dir, &from, &to)
    })
    .await
}

/// How many ingest passes a full project walk may take.
///
/// Re-exported through the command surface so the constant is discoverable next
/// to the build that uses it, rather than only in the ingest module.
pub const GRAPH_MAX_INGEST_PASSES: usize = MAX_INGEST_PASSES;

#[cfg(test)]
mod tests {
    use super::*;

    const MISSING: &str = "Z:\\haru\\definitely\\not\\a\\project";

    #[test]
    fn commands_degrade_when_no_service_is_open() {
        assert!(world_state(MISSING).is_none());
        assert!(index_stats(MISSING).is_none());
        assert!(recent_events(MISSING, None).is_empty());
        assert_eq!(
            claims_payload(MISSING, None)["claims"]
                .as_array()
                .unwrap()
                .len(),
            0
        );
        let ctx = context_inner(MISSING, "auth", None);
        assert_eq!(ctx["available"], Json::Bool(false));
        assert_eq!(ctx["text"], Json::String(String::new()));
    }

    #[test]
    fn capability_catalogue_is_non_empty_and_unique() {
        let caps = vanta_capabilities();
        assert!(!caps.is_empty());
        let mut sorted = caps.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(sorted.len(), caps.len(), "duplicate capability name");
    }

    #[test]
    fn event_limit_is_clamped() {
        // A hostile or buggy caller must not be able to ask for unbounded work.
        assert!(recent_events(MISSING, Some(usize::MAX)).is_empty());
    }

    #[test]
    fn the_ingest_pass_bound_is_published_next_to_the_build_that_uses_it() {
        assert_eq!(GRAPH_MAX_INGEST_PASSES, 2);
    }

    #[test]
    fn the_ingest_report_serialises_for_the_frontend() {
        let report = IngestReport {
            files_considered: 3,
            files_indexed: 2,
            symbols: 7,
            edges: 1,
            unresolved: 0,
            skipped_unsupported: 1,
            skipped_unreadable: 0,
            skipped_oversized: 0,
            skipped_unchanged: 0,
            failed: 0,
            commits: 2,
            passes: 1,
            elapsed_ms: 12,
        };
        let json = serde_json::to_value(&report).expect("serialise");
        assert_eq!(json["files_indexed"], 2);
        assert_eq!(json["passes"], 1);
        assert_eq!(json["skipped"], 1, "computed field is not serialised");
    }
}
