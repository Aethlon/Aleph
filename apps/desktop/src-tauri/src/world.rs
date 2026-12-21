//! Harness World State - the harness-level situation awareness bus.
//!
//! Everything in flight (harness sessions, DAG runs) is aggregated here into
//! one queryable snapshot and pushed to the UI as `world.*` delta events, so
//! any surface (titlebar agent count, Orbit console, status bar) renders
//! harness truth without its own ad-hoc wiring.
//!
//! Two views sit on top of that, and they are not the same question:
//!
//! * `world_awareness_for` — a bounded paragraph for a prompt. It merges the
//!   session/DAG registries above with the Vanta world
//!   ([`crate::vanta::agentlink`]), because "who else is working here" is
//!   answered by both and neither list alone is complete.
//! * [`world_board`] — the same world as markdown, on demand, for the
//!   `world_board` tool. Claims and lifecycle states only make sense in full.
//!
//! Agents are observers, not managers: both views are read-only, and the
//! harness keeps lifecycle (spawn / cancel / schedule). An agent never touches
//! another agent's state.
//!
//! Nested modules extend the world with the Aleph crew layer:
//!
//! * [`crews`] — hierarchical crew goals with branch isolation, dependencies,
//!   session binding and the write-isolation hook the tool runner calls.
//! * [`leases`] — exclusive file ownership leases per goal.
//! * [`revisions`] — revision-aware test runs keyed to git revision + dirty
//!   fingerprint.
//! * [`handoffs`] — structured handoff packages between crew members.
//!
//! [`world_query`] is the filtered view over all of it: one goal's subtree,
//! branch, owner or status, expressed as sessions + dags + goals + leases +
//! tests + handoffs. It backs the `crew_world` tool and the "Crew goals"
//! section appended to the world board.

use lazy_static::lazy_static;
use parking_lot::Mutex;
use serde::Serialize;

use crate::agent::harness::{HarnessSessionState, SESSIONS};
use crate::event_bus::publish;

pub mod crews;
pub mod handoffs;
pub mod leases;
pub mod revisions;

pub use crews::AlephGoal;

#[derive(Debug, Clone, Serialize)]
pub struct WorldDag {
    pub dag_id: String,
    pub dir: String,
    pub status: String,
    pub task_count: usize,
    pub completed: usize,
    pub failed: usize,
    pub started_at_ms: u64,
    pub error: Option<String>,
}

// Mirror of DAG runs tagged with their project dir (DAG_RUNS in swarm does
// not retain dir; we keep the tag here so world queries can scope by project).
lazy_static! {
    static ref DAGS: Mutex<std::collections::HashMap<String, WorldDag>> =
        Mutex::new(std::collections::HashMap::new());
}

fn now_ms() -> u64 {
    chrono::Utc::now().timestamp_millis() as u64
}

// -- Registration hooks (called by harness / swarm at lifecycle points) -----

pub fn track_session_upsert(state: &HarnessSessionState) {
    let value = serde_json::to_value(state).unwrap_or_else(|_| serde_json::json!({}));
    publish("world.session.upsert", value);
}

pub fn track_session_update(session_id: &str) {
    let state = SESSIONS.lock().get(session_id).cloned();
    if let Some(state) = state {
        let value = serde_json::to_value(&state).unwrap_or_else(|_| serde_json::json!({}));
        publish("world.session.update", value);
    }
}

pub fn track_dag_upsert(dag: WorldDag) {
    DAGS.lock().insert(dag.dag_id.clone(), dag.clone());
    let value = serde_json::to_value(&dag).unwrap_or_else(|_| serde_json::json!({}));
    publish("world.dag.upsert", value);
}

pub fn track_dag_update(dag_id: &str, status: &str, error: Option<String>) {
    let mut dags = DAGS.lock();
    if let Some(dag) = dags.get_mut(dag_id) {
        dag.status = status.to_string();
        dag.error = error;
        let value = serde_json::to_value(dag).unwrap_or_else(|_| serde_json::json!({}));
        publish("world.dag.update", value);
    }
}

// -- Snapshots / queries ----------------------------------------------------

/// Full world state, optionally scoped to one project dir.
pub fn world_snapshot(dir: Option<&str>) -> serde_json::Value {
    let sessions: Vec<HarnessSessionState> = SESSIONS
        .lock()
        .values()
        .filter(|s| dir.is_none_or(|d| s.dir == d))
        .cloned()
        .collect();
    let dags: Vec<WorldDag> = DAGS
        .lock()
        .values()
        .filter(|d| dir.is_none_or(|d2| d.dir == d2))
        .cloned()
        .collect();
    serde_json::json!({
        "sessions": sessions,
        "dags": dags,
        "ts_ms": now_ms(),
    })
}

/// The world for `dir`, from the Vanta service, when one is open.
///
/// `None` for a project that has never been bootstrapped. Callers must degrade
/// rather than fail: a session that cannot see the world still has to run.
fn vanta_world(dir: &str) -> Option<crate::vanta::agentlink::Shared> {
    crate::vanta::service::global_registry().get(std::path::Path::new(dir))
}

/// The world's state as bounded markdown, for the `world_board` tool.
///
/// `viewer` marks the calling agent in the list, so a model can tell "my own
/// claim" from "a sibling's claim" — the one distinction that decides whether a
/// write should be attempted at all.
pub fn world_board(dir: &str, viewer: Option<&str>) -> String {
    match vanta_world(dir) {
        Some(service) => crate::vanta::agentlink::render_board(&service, viewer),
        None => "The world model is not available for this project (its Vanta index is not open). \
                 Harness sessions and pipelines can still be read with world_status."
            .to_string(),
    }
}

/// Whether a normalized router resource belongs to `root`.
fn resource_in_root(resource: &str, root: &str) -> bool {
    resource == root || resource.starts_with(&format!("{root}/"))
}

/// The board plus the router's enforced claims. The router claim store is what
/// actually refuses a write; the Vanta board alone showed "no claims" while a
/// sibling write was denied, which sent agents into retry loops.
pub fn world_board_with_router(app: &tauri::AppHandle, dir: &str, viewer: Option<&str>) -> String {
    let mut out = world_board(dir, viewer);
    let router = crate::router::bridge::shared_router(app);
    let now = chrono::Utc::now().timestamp_millis() as u64;
    let root = crate::router::normalize_resource(dir);
    let claims: Vec<_> = router
        .claims()
        .claims(now)
        .into_iter()
        .filter(|claim| resource_in_root(&claim.resource, &root))
        .collect();
    let conflicts: Vec<_> = router
        .claims()
        .conflicts(now)
        .into_iter()
        .filter(|conflict| resource_in_root(&conflict.resource, &root))
        .collect();
    if !claims.is_empty() || !conflicts.is_empty() {
        out.push_str("\n## File claims (enforced)\n");
        for claim in claims {
            out.push_str(&format!(
                "- {} held by {} ({:?})\n",
                claim.resource, claim.agent_id, claim.mode
            ));
        }
        for conflict in conflicts {
            out.push_str(&format!(
                "- CONTESTED {}: {}\n",
                conflict.resource,
                conflict.agents.join(", ")
            ));
        }
    }
    // Crew goals and their file ownership leases sit next to router claims so
    // an agent sees both enforcement layers on one board.
    out.push_str(&crews::render_crew_board(app, dir, viewer));
    out
}

/// Compact markdown awareness block for an agent working in `dir`.
/// Own-project only: an agent sees activity in its own repo, never elsewhere.
///
/// The Vanta world's line is appended last and on its own, because it is the
/// part that changes mid-session: a sibling that starts after this prompt was
/// written shows up here and nowhere else. That is why the harness re-injects
/// this every turn rather than rendering it once into the system prompt.
pub fn world_awareness_for(dir: &str) -> String {
    world_awareness_for_agent(dir, None)
}

/// [`world_awareness_for`], with the calling agent's own id excluded from the
/// "other agents" count.
pub fn world_awareness_for_agent(dir: &str, viewer: Option<&str>) -> String {
    world_awareness_filtered(dir, viewer, None)
}

/// Awareness for one harness session. Its own row is not "another agent", so it
/// is excluded; this is what the per-turn injection uses.
pub fn world_awareness_for_session(dir: &str, session_id: &str, viewer: Option<&str>) -> String {
    world_awareness_filtered(dir, viewer, Some(session_id))
}

fn world_awareness_filtered(
    dir: &str,
    viewer: Option<&str>,
    exclude_session: Option<&str>,
) -> String {
    let snapshot = world_snapshot(Some(dir));
    let sessions = snapshot["sessions"].as_array().cloned().unwrap_or_default();
    let dags = snapshot["dags"].as_array().cloned().unwrap_or_default();

    let active_sessions = sessions
        .iter()
        .filter(|s| {
            s["status"] == "running"
                && exclude_session
                    .map(|id| s["session_id"].as_str() != Some(id))
                    .unwrap_or(true)
        })
        .collect::<Vec<_>>();
    let active_dags = dags
        .iter()
        .filter(|d| d["status"] == "running")
        .collect::<Vec<_>>();

    // The world line is computed before the emptiness check, not appended after
    // it: a sub-agent running with no harness session registered is exactly the
    // case the board exists for, and an early return on the session registries
    // alone would drop it.
    let live = vanta_world(dir)
        .map(|service| crate::vanta::agentlink::render_awareness(&service, viewer))
        .filter(|line| !line.is_empty());

    // Finished sessions are deliberately not listed. In a solo project they are
    // the common case, so they added a paragraph to every system prompt about
    // work that is already over; `world_status` and `world_board` still expose
    // them on demand.
    if active_sessions.is_empty() && active_dags.is_empty() && live.is_none() {
        return String::new();
    }

    let mut out = String::from("## Harness Awareness\n");
    out.push_str("Read-only snapshot of work happening in this project. You must NOT start, stop, or schedule other agents - the harness manages all lifecycle.\n");

    if !active_sessions.is_empty() {
        out.push_str("\nRunning sessions:\n");
        for s in &active_sessions {
            let turns = s["turns_used"].as_u64().unwrap_or(0);
            let stage = s["current_stage"].as_str().unwrap_or("");
            let prompt = s["prompt"]
                .as_str()
                .unwrap_or("")
                .chars()
                .take(60)
                .collect::<String>();
            out.push_str(&format!(
                "- \"{prompt}\" — {turns} turn(s), stage: {stage}\n"
            ));
        }
    }
    if !active_dags.is_empty() {
        out.push_str("\nRunning pipelines (orchestrated by the harness):\n");
        for d in active_dags {
            let done = d["completed"].as_u64().unwrap_or(0);
            let total = d["task_count"].as_u64().unwrap_or(0);
            out.push_str(&format!(
                "- {} — {done}/{total} tasks\n",
                d["dag_id"].as_str().unwrap_or("")
            ));
        }
    }
    if let Some(live) = live {
        out.push('\n');
        out.push_str(&live);
        out.push('\n');
    }
    out.push('\n');
    out
}

/// Whether another harness session, pipeline, or Vanta agent is active in this
/// project. `world_board`/`world_status` are only offered when this is true; a
/// solo run has nothing to look at, and advertising the board made agents spend
/// turns checking a world that contains only themselves.
pub fn has_active_siblings(dir: &str, session_id: &str, viewer: Option<&str>) -> bool {
    let snapshot = world_snapshot(Some(dir));
    if snapshot_has_siblings(&snapshot, session_id) {
        return true;
    }
    vanta_world(dir)
        .map(|service| {
            !crate::vanta::agentlink::render_awareness(&service, viewer)
                .trim()
                .is_empty()
        })
        .unwrap_or(false)
}

fn snapshot_has_siblings(snapshot: &serde_json::Value, session_id: &str) -> bool {
    let sessions = snapshot["sessions"]
        .as_array()
        .map(|values| values.as_slice())
        .unwrap_or(&[]);
    let dags = snapshot["dags"]
        .as_array()
        .map(|values| values.as_slice())
        .unwrap_or(&[]);
    sessions.iter().any(|session| {
        session["status"] == "running" && session["session_id"].as_str() != Some(session_id)
    }) || dags.iter().any(|dag| dag["status"] == "running")
}

// -- Filtered world queries --------------------------------------------------

/// Every collection a [`world_query`] can return.
pub const WORLD_KINDS: &[&str] = &["sessions", "dags", "goals", "leases", "tests", "handoffs"];

/// How many distinct goal checkouts [`world_query`] will fingerprint with git
/// in one call. Past this, goals with recorded test runs are reported as
/// skipped instead of being compared against an empty git state.
const MAX_GIT_CHECKOUTS: usize = 12;

/// Filter for [`world_query`]. All fields are optional; an empty filter is the
/// same world view as [`world_snapshot`] plus the crew collections.
#[derive(Debug, Clone, Default, Serialize)]
pub struct WorldQuery {
    /// Project directory scope (case-insensitive, trailing separators ignored).
    pub dir: Option<String>,
    /// Restrict to one goal and its descendant subtree.
    pub goal_id: Option<String>,
    /// Restrict to goals (and their sessions/leases/tests/handoffs) on one
    /// isolated branch.
    pub branch: Option<String>,
    /// Restrict to goals owned by / handoffs addressed to / sessions run by one
    /// crew member.
    pub bot_id: Option<String>,
    /// Restrict to rows whose status equals this value.
    pub status: Option<String>,
    /// Subset of [`WORLD_KINDS`] to include.
    pub kinds: Option<Vec<String>>,
    /// Calling agent, for viewer-tagged rendering.
    pub viewer: Option<String>,
}

fn normalized_dir(dir: &str) -> String {
    // One canonical form everywhere: trimmed, lowercased, forward slashes,
    // `.`/`..` resolved. Cross-checks against crews/leases/handoffs rows (which
    // store whatever the caller passed) stay stable across separator styles.
    crate::router::normalize_resource(dir)
}

fn string_field<'a>(value: &'a serde_json::Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(|v| v.as_str())
}

fn matches_status(value: &serde_json::Value, status: &str) -> bool {
    string_field(value, "status").is_some_and(|s| s.eq_ignore_ascii_case(status))
}

fn session_matches_goal(session: &serde_json::Value, goal: &serde_json::Value) -> bool {
    let session_id = string_field(session, "session_id");
    if session_id.is_some() && session_id == string_field(goal, "session_id") {
        return true;
    }
    if let Some(worktree) = string_field(goal, "worktree_dir") {
        if string_field(session, "worktree")
            .is_some_and(|w| normalized_dir(w) == normalized_dir(worktree))
        {
            return true;
        }
    }
    if let Some(branch) = string_field(goal, "branch") {
        if string_field(session, "worktree_branch").is_some_and(|b| b.eq_ignore_ascii_case(branch))
        {
            return true;
        }
    }
    // A goal without an isolated checkout or bound session shares the project
    // dir with the sessions running there.
    string_field(goal, "worktree_dir").is_none()
        && string_field(goal, "session_id").is_none()
        && match (string_field(session, "dir"), string_field(goal, "dir")) {
            (Some(a), Some(b)) => normalized_dir(a) == normalized_dir(b),
            _ => false,
        }
}

/// Pure filter/assemble step behind [`world_query`], kept separate so the
/// filter semantics are testable without a Tauri handle or database.
#[allow(clippy::too_many_arguments)]
pub fn assemble_world_query(
    sessions: Vec<serde_json::Value>,
    dags: Vec<serde_json::Value>,
    goals: Vec<serde_json::Value>,
    leases: Vec<serde_json::Value>,
    tests: Vec<serde_json::Value>,
    handoffs: Vec<serde_json::Value>,
    query: &WorldQuery,
    now: u64,
) -> serde_json::Value {
    let dir = query.dir.as_deref().map(normalized_dir);
    let goal_id = query
        .goal_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let branch = query
        .branch
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let bot_id = query
        .bot_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let status = query
        .status
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    // Goal scope: the anchor goal plus every descendant, computed from the
    // complete goal list before any other filter so `goal_id` composes with
    // `dir`/`status`.
    let scope_ids: Option<Vec<String>> = goal_id.map(|anchor| {
        let mut ids: Vec<String> = vec![anchor.to_string()];
        loop {
            let before = ids.len();
            for goal in &goals {
                let Some(id) = string_field(goal, "id") else {
                    continue;
                };
                if ids.iter().any(|known| known == id) {
                    continue;
                }
                let parent = string_field(goal, "parent_id");
                if parent.is_some_and(|p| ids.iter().any(|known| known == p)) {
                    ids.push(id.to_string());
                }
            }
            if ids.len() == before {
                break;
            }
        }
        ids
    });

    let scoped_goals: Vec<serde_json::Value> = goals
        .into_iter()
        .filter(|goal| {
            let id = string_field(goal, "id").unwrap_or("");
            if let Some(ids) = &scope_ids {
                if !ids.iter().any(|known| known == id) {
                    return false;
                }
            }
            if let Some(dir) = &dir {
                if !string_field(goal, "dir").is_some_and(|d| normalized_dir(d) == *dir) {
                    return false;
                }
            }
            if let Some(branch) = branch {
                if !string_field(goal, "branch").is_some_and(|b| b.eq_ignore_ascii_case(branch)) {
                    return false;
                }
            }
            if let Some(bot_id) = bot_id {
                if string_field(goal, "owner_bot_id") != Some(bot_id) {
                    return false;
                }
            }
            if let Some(status) = status {
                if !matches_status(goal, status) {
                    return false;
                }
            }
            true
        })
        .collect();

    let goal_in_scope = |candidate: &str| -> bool {
        match &scope_ids {
            Some(ids) => ids.iter().any(|known| known == candidate),
            None => true,
        }
    };
    let scoped_goal_ids: Vec<String> = scoped_goals
        .iter()
        .filter_map(|g| string_field(g, "id").map(str::to_string))
        .collect();
    let narrowed = goal_id.is_some() || branch.is_some() || bot_id.is_some();

    let sessions: Vec<serde_json::Value> = sessions
        .into_iter()
        .filter(|session| {
            if let Some(dir) = &dir {
                let session_dir = string_field(session, "dir")
                    .map(normalized_dir)
                    .unwrap_or_default();
                let worktree_dir = string_field(session, "worktree")
                    .map(normalized_dir)
                    .unwrap_or_default();
                let in_scope = session_dir == *dir
                    || worktree_dir == *dir
                    || (!worktree_dir.is_empty()
                        && scoped_goals.iter().any(|g| {
                            string_field(g, "worktree_dir")
                                .is_some_and(|w| normalized_dir(w) == worktree_dir)
                        }));
                if !in_scope {
                    return false;
                }
            }
            if let Some(branch) = branch {
                let on_branch = string_field(session, "worktree_branch")
                    .is_some_and(|b| b.eq_ignore_ascii_case(branch));
                let in_goal = scoped_goals
                    .iter()
                    .any(|g| session_matches_goal(session, g));
                if !on_branch && !in_goal {
                    return false;
                }
            }
            if let Some(bot_id) = bot_id {
                let session_id = string_field(session, "session_id").unwrap_or("");
                let by_bot = crate::agent::bots::crew_session_context(session_id)
                    .map(|ctx| ctx.bot_id == bot_id)
                    .unwrap_or(false);
                let by_goal = scoped_goals.iter().any(|g| {
                    string_field(g, "owner_bot_id") == Some(bot_id)
                        && session_matches_goal(session, g)
                });
                if !by_bot && !by_goal {
                    return false;
                }
            }
            if let Some(status) = status {
                if !matches_status(session, status) {
                    return false;
                }
            }
            if goal_id.is_some() || branch.is_some() {
                if !scoped_goals
                    .iter()
                    .any(|g| session_matches_goal(session, g))
                {
                    return false;
                }
            }
            true
        })
        .take(500)
        .collect();

    let dags: Vec<serde_json::Value> = dags
        .into_iter()
        .filter(|dag| {
            if let Some(dir) = &dir {
                if !string_field(dag, "dir").is_some_and(|d| normalized_dir(d) == *dir) {
                    return false;
                }
            }
            if let Some(status) = status {
                if !matches_status(dag, status) {
                    return false;
                }
            }
            if goal_id.is_some() || branch.is_some() {
                return scoped_goals.iter().any(|goal| {
                    let dag_dir = string_field(dag, "dir").map(normalized_dir);
                    let worktree = string_field(goal, "worktree_dir")
                        .filter(|w| !w.trim().is_empty())
                        .map(normalized_dir);
                    match worktree {
                        Some(wt) => dag_dir.as_deref() == Some(wt.as_str()),
                        None => dag_dir
                            .as_deref()
                            .zip(string_field(goal, "dir"))
                            .is_some_and(|(d, gd)| d == normalized_dir(gd)),
                    }
                });
            }
            true
        })
        .collect();

    let leases: Vec<serde_json::Value> = leases
        .into_iter()
        .filter(|lease| {
            let lease_goal = string_field(lease, "goal_id").unwrap_or("");
            if !goal_in_scope(lease_goal) {
                return false;
            }
            if let Some(dir) = &dir {
                if !string_field(lease, "dir").is_some_and(|d| normalized_dir(d) == *dir) {
                    return false;
                }
            }
            if narrowed {
                return scoped_goal_ids.iter().any(|id| id == lease_goal);
            }
            true
        })
        .collect();

    let tests: Vec<serde_json::Value> = tests
        .into_iter()
        .filter(|test| {
            let test_goal = string_field(test, "goal_id").unwrap_or("");
            if !goal_in_scope(test_goal) {
                return false;
            }
            if narrowed {
                return scoped_goal_ids.iter().any(|id| id == test_goal);
            }
            true
        })
        .collect();

    let handoffs: Vec<serde_json::Value> = handoffs
        .into_iter()
        .filter(|handoff| {
            let handoff_goal = string_field(handoff, "goal_id").unwrap_or("");
            if !goal_in_scope(handoff_goal) {
                return false;
            }
            if let Some(bot_id) = bot_id {
                let from = string_field(handoff, "from_bot_id");
                let to = string_field(handoff, "to_bot_id");
                if from != Some(bot_id) && to != Some(bot_id) {
                    return false;
                }
            }
            if let Some(status) = status {
                if !matches_status(handoff, status) {
                    return false;
                }
            }
            // A bot filter alone is an inbox: handoffs addressed to the bot are
            // shown even when another owner's goal carries them. Goal, branch
            // and dir filters still scope by the matching goals.
            if goal_id.is_some() || branch.is_some() || dir.is_some() {
                return scoped_goal_ids.iter().any(|id| id == handoff_goal);
            }
            true
        })
        .collect();

    let requested_kinds: Option<Vec<String>> = query.kinds.as_ref().map(|kinds| {
        kinds
            .iter()
            .map(|k| k.trim().to_ascii_lowercase())
            .filter(|k| WORLD_KINDS.contains(&k.as_str()))
            .collect()
    });
    let ignored_kinds: Vec<String> = query
        .kinds
        .as_ref()
        .map(|kinds| {
            kinds
                .iter()
                .map(|k| k.trim().to_ascii_lowercase())
                .filter(|k| !WORLD_KINDS.contains(&k.as_str()))
                .collect()
        })
        .unwrap_or_default();
    let kind_enabled = |kind: &str| match &requested_kinds {
        Some(kinds) => kinds.iter().any(|k| k == kind),
        None => true,
    };
    let pick = |kind: &str, values: Vec<serde_json::Value>| -> serde_json::Value {
        if kind_enabled(kind) {
            serde_json::Value::Array(values)
        } else {
            serde_json::Value::Array(Vec::new())
        }
    };

    serde_json::json!({
        "filter": {
            "dir": query.dir,
            "goal_id": query.goal_id,
            "branch": query.branch,
            "bot_id": query.bot_id,
            "status": query.status,
            "kinds": requested_kinds,
            "ignored_kinds": ignored_kinds,
        },
        "sessions": pick("sessions", sessions),
        "dags": pick("dags", dags),
        "goals": pick("goals", scoped_goals),
        "leases": pick("leases", leases),
        "tests": pick("tests", tests),
        "handoffs": pick("handoffs", handoffs),
        "ts_ms": now,
    })
}

/// Filtered world query across harness sessions/dags and the Aleph crew layer.
///
/// Database failures degrade to empty crew collections with a `notes` entry
/// rather than failing the whole query — the harness world stays readable even
/// if the crew store is unavailable.
pub fn world_query(app: &tauri::AppHandle, query: &WorldQuery) -> serde_json::Value {
    let mut notes: Vec<String> = Vec::new();
    let mut goals: Vec<serde_json::Value> = Vec::new();
    let mut leases: Vec<serde_json::Value> = Vec::new();
    let mut tests: Vec<serde_json::Value> = Vec::new();
    let mut handoffs: Vec<serde_json::Value> = Vec::new();
    let now_i = chrono::Utc::now().timestamp_millis();
    let now = now_i as u64;

    let snapshot_dir = query.dir.clone();
    match crews::db_conn(app) {
        Ok(conn) => {
            let filter = crews::GoalListFilter {
                dir: query.dir.clone(),
                include_terminal: true,
                limit: Some(crews::MAX_GOAL_LIST),
                ..Default::default()
            };
            match crews::list_goals_conn(&conn, &filter) {
                Ok(rows) => {
                    let goal_values: Vec<serde_json::Value> = rows
                        .iter()
                        .map(|g| serde_json::to_value(g).unwrap_or_else(|_| serde_json::json!({})))
                        .collect();
                    // Determine scoped goal ids for leases/tests/handoffs.
                    let scoped_ids: Vec<String> = if let Some(anchor) = query.goal_id.as_deref() {
                        crews::subtree_ids_conn(&conn, anchor)
                            .unwrap_or_else(|_| vec![anchor.to_string()])
                    } else {
                        rows.iter().map(|g| g.id.clone()).collect()
                    };
                    // Revision-aware test status per goal, computed against the
                    // goal checkout's real git state. Fingerprinting spawns git,
                    // so only goals with recorded runs need it and the number of
                    // distinct checkouts is bounded; skipped goals are reported
                    // instead of being compared against a fabricated empty state.
                    let mut git_cache: std::collections::HashMap<String, crews::GitState> =
                        std::collections::HashMap::new();
                    let mut checkouts_computed = 0usize;
                    let mut skipped_checkouts: Vec<String> = Vec::new();
                    for goal in rows
                        .iter()
                        .filter(|g| scoped_ids.iter().any(|id| id == &g.id))
                    {
                        let has_runs = match revisions::has_test_runs_conn(&conn, &goal.id) {
                            Ok(has_runs) => has_runs,
                            Err(e) => {
                                notes.push(format!("tests unavailable for {}: {e}", goal.id));
                                continue;
                            }
                        };
                        let state = if has_runs {
                            let checkout = crews::goal_checkout(goal);
                            if !git_cache.contains_key(&checkout) {
                                if checkouts_computed >= MAX_GIT_CHECKOUTS {
                                    skipped_checkouts.push(goal.id.clone());
                                    continue;
                                }
                                git_cache.insert(checkout.clone(), crews::git_state(&checkout));
                                checkouts_computed += 1;
                            }
                            git_cache.get(&checkout).cloned().unwrap_or_default()
                        } else {
                            crews::GitState::default()
                        };
                        match revisions::test_status_conn(
                            &conn,
                            &goal.id,
                            state.revision.as_deref().unwrap_or(""),
                            &state.dirty_hash,
                        ) {
                            Ok(status) => {
                                tests.push(serde_json::json!({
                                    "goal_id": goal.id,
                                    "revision": state.revision,
                                    "status": status,
                                }));
                            }
                            Err(e) => notes.push(format!("tests unavailable for {}: {e}", goal.id)),
                        }
                    }
                    if !skipped_checkouts.is_empty() {
                        notes.push(format!(
                            "test status omitted for {} goal(s) beyond the {}-checkout git budget: {}",
                            skipped_checkouts.len(),
                            MAX_GIT_CHECKOUTS,
                            skipped_checkouts.join(", ")
                        ));
                    }
                    goals = goal_values;
                    match leases::list_leases_conn(&conn, query.dir.as_deref(), None, false, now_i)
                    {
                        Ok(rows) => {
                            leases = rows
                                .into_iter()
                                .filter(|l| scoped_ids.iter().any(|id| id == &l.goal_id))
                                .map(|l| {
                                    serde_json::to_value(l)
                                        .unwrap_or_else(|_| serde_json::json!({}))
                                })
                                .collect();
                        }
                        Err(e) => notes.push(format!("leases unavailable: {e}")),
                    }
                    match handoffs::list_handoffs_conn(
                        &conn,
                        &handoffs::HandoffFilter {
                            limit: Some(handoffs::MAX_HANDOFF_LIST),
                            ..Default::default()
                        },
                    ) {
                        Ok(rows) => {
                            handoffs = rows
                                .into_iter()
                                .filter(|h| scoped_ids.iter().any(|id| id == &h.goal_id))
                                .map(|h| {
                                    serde_json::to_value(h)
                                        .unwrap_or_else(|_| serde_json::json!({}))
                                })
                                .collect();
                        }
                        Err(e) => notes.push(format!("handoffs unavailable: {e}")),
                    }
                }
                Err(e) => notes.push(format!("goals unavailable: {e}")),
            }
        }
        Err(e) => notes.push(format!("crew store unavailable: {e}")),
    }

    let snapshot = world_snapshot(snapshot_dir.as_deref());
    let sessions = snapshot["sessions"].as_array().cloned().unwrap_or_default();
    let dags = snapshot["dags"].as_array().cloned().unwrap_or_default();
    let mut value =
        assemble_world_query(sessions, dags, goals, leases, tests, handoffs, query, now);
    if !notes.is_empty() {
        if let Some(object) = value.as_object_mut() {
            object.insert("notes".to_string(), serde_json::json!(notes));
        }
    }
    value
}

// -- Tauri commands ---------------------------------------------------------
/// Full harness world state for the UI (optionally scoped to one project).
#[tauri::command]
pub fn world_get_state(dir: Option<String>) -> serde_json::Value {
    world_snapshot(dir.as_deref())
}

/// Read-only awareness block for a project (used by the UI and the
/// `world_status` agent tool).
#[tauri::command]
pub fn world_awareness(dir: String) -> String {
    world_awareness_for(&dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn snapshot(sessions: serde_json::Value, dags: serde_json::Value) -> serde_json::Value {
        json!({ "sessions": sessions, "dags": dags })
    }

    #[test]
    fn a_solo_session_has_no_siblings() {
        let snap = snapshot(
            json!([{ "session_id": "s1", "status": "running" }]),
            json!([]),
        );
        assert!(!snapshot_has_siblings(&snap, "s1"));
    }

    #[test]
    fn another_running_session_is_a_sibling() {
        let snap = snapshot(
            json!([
                { "session_id": "s1", "status": "running" },
                { "session_id": "s2", "status": "running" }
            ]),
            json!([]),
        );
        assert!(snapshot_has_siblings(&snap, "s1"));
    }

    #[test]
    fn a_finished_session_is_not_a_sibling() {
        let snap = snapshot(
            json!([
                { "session_id": "s1", "status": "running" },
                { "session_id": "s2", "status": "completed" }
            ]),
            json!([]),
        );
        assert!(!snapshot_has_siblings(&snap, "s1"));
    }

    #[test]
    fn a_running_pipeline_is_a_sibling() {
        let snap = snapshot(
            json!([{ "session_id": "s1", "status": "running" }]),
            json!([{ "dag_id": "d1", "status": "running" }]),
        );
        assert!(snapshot_has_siblings(&snap, "s1"));
        let finished = snapshot(
            json!([{ "session_id": "s1", "status": "running" }]),
            json!([{ "dag_id": "d1", "status": "done" }]),
        );
        assert!(!snapshot_has_siblings(&finished, "s1"));
    }

    #[test]
    fn router_resources_are_scoped_to_the_project_root() {
        let root = "c:/work/proj";
        assert!(resource_in_root("c:/work/proj/shared.txt", root));
        assert!(resource_in_root("c:/work/proj/src/a.rs", root));
        assert!(resource_in_root(root, root));
        assert!(!resource_in_root("c:/work/project2/a.rs", root));
        assert!(!resource_in_root("c:/work/other", root));
    }

    fn crew_world_fixture() -> (
        Vec<serde_json::Value>,
        Vec<serde_json::Value>,
        Vec<serde_json::Value>,
        Vec<serde_json::Value>,
        Vec<serde_json::Value>,
        Vec<serde_json::Value>,
    ) {
        let sessions = vec![
            json!({ "session_id": "s-root", "dir": "c:/proj", "worktree": "c:/wt/root", "worktree_branch": "haru/root", "status": "running" }),
            json!({ "session_id": "s-child", "dir": "c:/proj", "worktree": "c:/wt/child", "worktree_branch": "haru/child", "status": "running" }),
            json!({ "session_id": "s-other", "dir": "c:/proj", "status": "completed" }),
        ];
        let dags = vec![
            json!({ "dag_id": "d-root", "dir": "c:/wt/root", "status": "running" }),
            json!({ "dag_id": "d-other", "dir": "c:/proj", "status": "done" }),
        ];
        let goals = vec![
            json!({ "id": "goal-root", "parent_id": null, "root_id": "goal-root", "dir": "c:/proj", "worktree_dir": "c:/wt/root", "branch": "haru/root", "owner_bot_id": "nova", "status": "in_progress" }),
            json!({ "id": "goal-child", "parent_id": "goal-root", "root_id": "goal-root", "dir": "c:/proj", "worktree_dir": "c:/wt/child", "branch": "haru/child", "owner_bot_id": "ember", "status": "ready" }),
            json!({ "id": "goal-other", "parent_id": null, "root_id": "goal-other", "dir": "c:/proj", "worktree_dir": null, "branch": null, "owner_bot_id": "kitsu", "status": "completed" }),
        ];
        let leases = vec![
            json!({ "goal_id": "goal-root", "dir": "c:/proj", "path": "src/root.rs", "resource": "c:/proj/src/root.rs" }),
            json!({ "goal_id": "goal-other", "dir": "c:/proj", "path": "src/other.rs", "resource": "c:/proj/src/other.rs" }),
        ];
        let tests = vec![
            json!({ "goal_id": "goal-root", "status": { "all_fresh": true } }),
            json!({ "goal_id": "goal-other", "status": { "all_fresh": false } }),
        ];
        let handoffs = vec![
            json!({ "id": "h1", "goal_id": "goal-root", "from_bot_id": "nova", "to_bot_id": "ember", "status": "pending" }),
            json!({ "id": "h2", "goal_id": "goal-other", "from_bot_id": "kitsu", "to_bot_id": "nova", "status": "completed" }),
        ];
        (sessions, dags, goals, leases, tests, handoffs)
    }

    fn run_query(query: &WorldQuery) -> serde_json::Value {
        let (sessions, dags, goals, leases, tests, handoffs) = crew_world_fixture();
        assemble_world_query(sessions, dags, goals, leases, tests, handoffs, query, 42)
    }

    #[test]
    fn an_unfiltered_world_query_returns_every_collection() {
        let value = run_query(&WorldQuery::default());
        assert_eq!(value["sessions"].as_array().unwrap().len(), 3);
        assert_eq!(value["goals"].as_array().unwrap().len(), 3);
        assert_eq!(value["leases"].as_array().unwrap().len(), 2);
        assert_eq!(value["handoffs"].as_array().unwrap().len(), 2);
        assert_eq!(value["tests"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn a_goal_query_returns_the_goal_subtree_and_its_activity_only() {
        let value = run_query(&WorldQuery {
            goal_id: Some("goal-root".to_string()),
            ..Default::default()
        });
        let goal_ids: Vec<&str> = value["goals"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|g| g["id"].as_str())
            .collect();
        assert_eq!(goal_ids, vec!["goal-root", "goal-child"]);
        let session_ids: Vec<&str> = value["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|s| s["session_id"].as_str())
            .collect();
        assert_eq!(session_ids, vec!["s-root", "s-child"]);
        let leases: Vec<&str> = value["leases"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|l| l["goal_id"].as_str())
            .collect();
        assert_eq!(leases, vec!["goal-root"]);
        let handoffs: Vec<&str> = value["handoffs"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|h| h["id"].as_str())
            .collect();
        assert_eq!(handoffs, vec!["h1"]);
        let dag_ids: Vec<&str> = value["dags"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|d| d["dag_id"].as_str())
            .collect();
        assert_eq!(dag_ids, vec!["d-root"]);
    }

    #[test]
    fn branch_and_bot_filters_narrow_goals_and_activity() {
        let branch = run_query(&WorldQuery {
            branch: Some("haru/child".to_string()),
            ..Default::default()
        });
        assert_eq!(branch["goals"].as_array().unwrap().len(), 1);
        assert_eq!(branch["goals"][0]["id"], "goal-child");
        let sessions: Vec<&str> = branch["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|s| s["session_id"].as_str())
            .collect();
        assert_eq!(sessions, vec!["s-child"]);

        let bot = run_query(&WorldQuery {
            bot_id: Some("ember".to_string()),
            ..Default::default()
        });
        assert_eq!(bot["goals"].as_array().unwrap().len(), 1);
        assert_eq!(bot["goals"][0]["id"], "goal-child");
        // ember is the recipient of h1 on goal-root (owned by nova): a bot
        // filter is an inbox, so addressed handoffs are returned even outside
        // the bot's goal-owner scope.
        let bot_handoffs: Vec<&str> = bot["handoffs"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|h| h["id"].as_str())
            .collect();
        assert_eq!(bot_handoffs, vec!["h1"]);
    }

    #[test]
    fn kinds_filter_drops_unrequested_collections_and_reports_unknown_kinds() {
        let value = run_query(&WorldQuery {
            kinds: Some(vec!["goals".to_string(), "bogus".to_string()]),
            ..Default::default()
        });
        assert_eq!(value["goals"].as_array().unwrap().len(), 3);
        assert!(value["sessions"].as_array().unwrap().is_empty());
        assert!(value["leases"].as_array().unwrap().is_empty());
        assert_eq!(value["filter"]["ignored_kinds"], json!(["bogus"]));
    }

    #[test]
    fn status_filter_applies_to_each_collection() {
        let value = run_query(&WorldQuery {
            status: Some("completed".to_string()),
            ..Default::default()
        });
        assert_eq!(value["goals"].as_array().unwrap().len(), 1);
        assert_eq!(value["goals"][0]["id"], "goal-other");
        let sessions: Vec<&str> = value["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|s| s["session_id"].as_str())
            .collect();
        assert_eq!(sessions, vec!["s-other"]);
        let handoffs: Vec<&str> = value["handoffs"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|h| h["id"].as_str())
            .collect();
        assert_eq!(handoffs, vec!["h2"]);
    }
}
