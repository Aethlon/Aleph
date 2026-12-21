//! The harness ? world seam: registration, lifecycle, claims and the board.
//!
//! # Why this module exists
//!
//! The engine was complete and unreachable. `VantaService::register_agent`,
//! `claim_path`, `save_world` and `load_world` all existed, and the harness
//! called none of them, so every concurrent agent in a project was invisible to
//! every other one and two `delegate` sub-agents writing the same file
//! overwrote each other silently. This module is the wiring: it names an agent,
//! registers it, moves it through the twelve-state lifecycle, records the files
//! it holds, and renders what a sibling can see.
//!
//! # The in-memory trap, and why this is not cosmetic
//!
//! A claim is only worth making if the agents that need to see it share one
//! service. [`crate::vanta::service::VantaRegistry`] hands out one
//! `Arc<Mutex<VantaService>>` per normalised project root and caches it for the
//! life of the process, so *every* caller that goes through [`shared_service`]
//! observes the same world. That is what makes the wiring real rather than
//! decorative: a claim taken by a sub-agent is visible to the next harness
//! session in the same project, because there is only one world per directory.
//!
//! Across a restart the registry is cold, and then the nine `vanta_*` tables are
//! the continuity: `vanta_bootstrap` calls `load_world` and `vanta_shutdown`
//! calls `save_world`. This module does not persist on every mutation — a write
//! per claim would put the world tables on the hot path of every edit — so a
//! process that dies mid-run loses that run's claims, which the claim TTLs make
//! harmless anyway.
//!
//! # What this module is not
//!
//! It is not a lock. Nothing here refuses a write. The exclusive, path-prefix,
//! TTL'd arbitration that actually denies a conflicting write is
//! `crate::router::claims`, and a conflict recorded here is a *fact for a
//! sibling to read*, never a gate. That split is deliberate and matches the
//! engine's own posture: an observer that could stop an agent has to be right
//! about every call to stay available.

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use tauri::AppHandle;
use vanta_world::{TaskState, WorldEvent};

use super::service::{
    global_registry, AgentLimits, AgentProfile, Capability, HarnessLifecycle, VantaService,
};

/// A project's shared service, as the registry caches it.
pub type Shared = Arc<parking_lot::Mutex<VantaService>>;

/// Distinct id source for sub-agents.
///
/// A counter rather than a UUID because the id has to be *legible* in a board a
/// model reads, and a hash makes two agents indistinguishable in exactly the
/// message that exists to distinguish them. It only has to be unique inside one
/// process, which is the only place the world lives while the registry is warm.
static SUB_AGENT_SEQ: AtomicU64 = AtomicU64::new(1);

/// How many agents the board lists before it says how many it left out.
pub const BOARD_MAX_AGENTS: usize = 12;
/// How many claims the board lists.
pub const BOARD_MAX_CLAIMS: usize = 20;
/// How many tasks the board lists.
pub const BOARD_MAX_TASKS: usize = 10;
/// How many recent events the board lists.
pub const BOARD_MAX_EVENTS: usize = 8;
/// Hard character ceiling on the whole board, so a project with forty agents and
/// four hundred claims cannot push a page into every turn's context.
pub const BOARD_MAX_CHARS: usize = 2_400;
/// Hard character ceiling on the awareness line injected into a system prompt.
pub const AWARENESS_MAX_CHARS: usize = 700;

// -- ids ---------------------------------------------------------------------

/// The world's name for a harness session.
///
/// Prefixed so a sibling reading the board can tell a session from a sub-agent
/// without a lookup, which is the whole question the board exists to answer.
pub fn harness_agent_id(session_id: &str) -> String {
    format!("harness:{session_id}")
}

/// A distinct id for one sub-agent run.
///
/// `parent` is the caller's agent id when there is one. Two `delegate` calls in
/// the same turn get the same parent and different sequence numbers, which is
/// the case that would otherwise produce two world agents that are the same
/// agent — one registration, one claim set, two writers.
pub fn sub_agent_id(parent: &str, kind: &str) -> String {
    let seq = SUB_AGENT_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("sub:{kind}:{parent}:{seq}")
}

// -- service acquisition -----------------------------------------------------

/// The shared service for `dir`, opening it if no one has yet.
///
/// `get` first, then `open`, because `vanta_bootstrap` is what normally opens a
/// project and this must not hand out a *second* world for the same directory —
/// two services for one project means two claim sets and no collisions ever
/// reported, which is the failure mode this whole layer exists to remove.
pub fn shared_service(app: &AppHandle, dir: &str) -> Option<Shared> {
    let root = Path::new(dir);
    let registry = global_registry();
    if let Some(existing) = registry.get(root) {
        return Some(existing);
    }
    let db_path = crate::db::get_db_path(app, dir).ok()?;
    let parent = db_path.parent()?;
    match registry.open(root, &parent.join("vanta.db")) {
        Ok(service) => Some(service),
        Err(e) => {
            // A project whose Vanta store cannot be opened still has a working
            // agent loop; it just has no shared world. Degraded, not broken.
            tracing::warn!("vanta: no world for {}: {e}", root.display());
            None
        }
    }
}

// -- profiles ----------------------------------------------------------------

/// The profile a harness session registers with.
///
/// Every capability: this is the agent the user is talking to, and the profile
/// exists so [`VantaService::check_tool`] can say *why* a call was permitted.
/// Granting less here would report the user's own agent as under-privileged,
/// which is worse than granting the full set it actually has.
pub fn harness_profile(agent_id: &str) -> AgentProfile {
    let mut profile =
        AgentProfile::new(agent_id, "harness session").with_limits(AgentLimits::default());
    for capability in Capability::ALL {
        profile = profile.allow(capability);
    }
    profile
}

/// The capabilities a sub-agent of `kind` gets.
///
/// Derived from the per-kind tool set in [`crate::swarm::llm`] rather than
/// written out again here, so the two cannot drift: a sub-agent is granted
/// exactly what its schemas advertise, and adding a write tool to a kind's list
/// without granting `ModifyFiles` fails loudly at the router's capability stage
/// instead of silently doing nothing.
pub fn sub_agent_capabilities(kind: &str) -> Vec<Capability> {
    let mut out = vec![Capability::ReadFiles, Capability::SearchCode];
    match kind {
        "edit" | "create" => out.push(Capability::ModifyFiles),
        "verify" => out.push(Capability::ExecuteCommands),
        "research" | "knowledge" | "read" => {}
        _ => out.push(Capability::ModifyFiles),
    }
    out
}

/// The profile a sub-agent registers with.
///
/// No `SpawnAgent`: a sub-agent that could delegate would be able to grow the
/// tree without the harness's `max_sub_agents` ceiling counting it, and the
/// observer rule in `AGENTS.md` is that lifecycle belongs to the harness alone.
pub fn sub_agent_profile(agent_id: &str, kind: &str) -> AgentProfile {
    let mut profile = AgentProfile::new(agent_id, format!("sub-agent:{kind}"));
    for capability in sub_agent_capabilities(kind) {
        profile = profile.allow(capability);
    }
    let mut limits = if profile.can(Capability::ModifyFiles) {
        AgentLimits::default()
    } else {
        AgentLimits::read_only()
    };
    limits.max_sub_agents = 0;
    profile.with_limits(limits)
}

// -- registration and lifecycle ----------------------------------------------

/// A run that has registered itself in the world.
///
/// Settling is the point of this type. Every exit path — success, error, abort,
/// timeout, budget stop, panic, task cancellation — has to leave the world in a
/// state a sibling can trust, and an agent left `Running` forever is worse than
/// an agent that was never registered: it makes every later claim look
/// contested. [`Drop`] covers the paths a `return` cannot, so the guard is the
/// mechanism rather than a convention.
pub struct RunGuard {
    service: Shared,
    dir: String,
    agent: String,
    /// The world task this run opened, if any. Settled with the agent so a task
    /// cannot outlive the run that owns it.
    task: Option<u64>,
    /// Whether a terminal lifecycle has already been applied.
    settled: bool,
}

impl std::fmt::Debug for RunGuard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RunGuard")
            .field("dir", &self.dir)
            .field("agent", &self.agent)
            .field("task", &self.task)
            .field("settled", &self.settled)
            .finish()
    }
}

impl RunGuard {
    /// Register `profile` in `dir`'s world and start it at `lifecycle`.
    ///
    /// `None` when the project has no world available — a degraded session that
    /// still runs, which is the right outcome for a missing index rather than a
    /// refusal to start an agent.
    pub fn begin(
        app: &AppHandle,
        dir: &str,
        profile: &AgentProfile,
        lifecycle: HarnessLifecycle,
    ) -> Option<Self> {
        let service = shared_service(app, dir)?;
        Some(Self::from_service(service, dir, profile, lifecycle))
    }

    /// Register `profile` in an already-open world.
    ///
    /// Split out of [`RunGuard::begin`] so the guard's own behaviour — the part
    /// that decides whether an agent can be left `Running` — is testable without
    /// an `AppHandle` behind a project database.
    pub fn from_service(
        service: Shared,
        dir: &str,
        profile: &AgentProfile,
        lifecycle: HarnessLifecycle,
    ) -> Self {
        {
            let mut svc = service.lock();
            svc.register_agent(profile);
            svc.set_lifecycle(&profile.agent_id, lifecycle);
        }
        RunGuard {
            service,
            dir: dir.to_string(),
            agent: profile.agent_id.clone(),
            task: None,
            settled: lifecycle.is_terminal(),
        }
    }

    pub fn agent(&self) -> &str {
        &self.agent
    }

    /// Open the world task this run is working on, assigned to this agent.
    ///
    /// Idempotent: the first call wins and later calls return the same id. A
    /// `None` return means the world rejected the task (an unknown agent, which
    /// cannot happen after `begin`), not that the run should stop.
    pub fn track_task(&mut self, summary: &str) -> Option<u64> {
        if let Some(task) = self.task {
            return Some(task);
        }
        if self.settled {
            return None;
        }
        let summary: String = summary.trim().chars().take(200).collect();
        if summary.is_empty() {
            return None;
        }
        let mut svc = self.service.lock();
        let task = svc.create_task(&summary);
        if !svc.assign_task(task, &self.agent) {
            return None;
        }
        let _ = svc.set_task_state(task, TaskState::Running);
        self.task = Some(task);
        Some(task)
    }

    /// The world task this run tracks, if any.
    pub fn task(&self) -> Option<u64> {
        self.task
    }

    pub fn dir(&self) -> &str {
        &self.dir
    }

    /// The service this run registered in, for the claim and board reads.
    pub fn service(&self) -> &Shared {
        &self.service
    }

    /// Move the run to a non-terminal state (`Executing`, `Validating`, …).
    pub fn set(&mut self, lifecycle: HarnessLifecycle) {
        if self.settled || lifecycle.is_terminal() {
            return;
        }
        self.apply(lifecycle);
    }

    /// Move the run to a terminal state and release its claims.
    ///
    /// Idempotent, so the explicit end and the `Drop` cannot both log the same
    /// transition.
    pub fn finish(&mut self, lifecycle: HarnessLifecycle) {
        if self.settled {
            return;
        }
        self.apply(if lifecycle.is_terminal() {
            lifecycle
        } else {
            // Asking to finish without saying how is a programming error, not a
            // run state. `Cancelled` is the honest reading of "it stopped".
            HarnessLifecycle::Cancelled
        });
    }

    fn apply(&mut self, lifecycle: HarnessLifecycle) {
        let mut svc = self.service.lock();
        // Claims go first: a run that has stopped must not keep a file reserved,
        // and releasing before the status change means a sibling that reads the
        // board between the two never sees a terminal agent still holding one.
        svc.release_all_claims(&self.agent);
        svc.set_lifecycle(&self.agent, lifecycle);
        if let Some(task) = self.task {
            let state = match lifecycle {
                HarnessLifecycle::Done => TaskState::Done,
                HarnessLifecycle::Failed => TaskState::Failed,
                HarnessLifecycle::Cancelled => TaskState::Cancelled,
                // A non-terminal move leaves the task running; only a terminal
                // lifecycle says the work itself ended.
                _ => TaskState::Running,
            };
            let _ = svc.set_task_state(task, state);
        }
        self.settled = lifecycle.is_terminal();
    }
}

impl Drop for RunGuard {
    fn drop(&mut self) {
        if !self.settled {
            // Reached on a panic, a task abort, or a `?` that returned before the
            // caller could name a terminal state.
            self.apply(HarnessLifecycle::Cancelled);
        }
    }
}

/// Move a registered agent to a lifecycle without holding a guard.
///
/// For callers that own the registration elsewhere (a DAG node whose state
/// machine is not a `RunGuard`).
pub fn set_lifecycle(app: &AppHandle, dir: &str, agent: &str, lifecycle: HarnessLifecycle) {
    if let Some(service) = shared_service(app, dir) {
        service.lock().set_lifecycle(agent, lifecycle);
    }
}

// -- claims ------------------------------------------------------------------

/// How long a world claim lives before it is swept.
///
/// Matches `crate::router::claims::DEFAULT_CLAIM_TTL_MS`. The two stores are
/// independent and compared against different clocks, so the agreement is about
/// intent rather than arithmetic: a reservation the router has already dropped
/// should not still be advertised on the board.
pub const WORLD_CLAIM_TTL_MS: u64 = 300_000;

/// Record a claim in the world for `agent`, and report who else holds it.
///
/// `path` must be **project-relative**, which is what every tool's `path`
/// argument is. The world's claim keys come from `Index::direct`, which is keyed
/// the same way, so an absolute path here would name a different resource from
/// the one a reservation took and the two claims would never meet.
///
/// Advisory by construction: the outcome carries the conflict, it does not
/// refuse. Refusing here would leave the collision existing *and* invisible,
/// which is the failure mode `VantaService::claim_path`'s own docs call out.
pub fn claim(app: &AppHandle, dir: &str, agent: &str, path: &str) -> Option<ClaimNote> {
    let service = shared_service(app, dir)?;
    let outcome = service
        .lock()
        .claim_path(agent, path, Some(WORLD_CLAIM_TTL_MS))
        .ok()?;
    Some(ClaimNote {
        contested: outcome.is_contested(),
        path: outcome.path,
        holders: outcome.conflict.map(|c| c.agents).unwrap_or_default(),
    })
}

/// What a claim attempt found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaimNote {
    pub path: String,
    pub contested: bool,
    pub holders: Vec<String>,
}

/// Give every claim back, for callers without a [`RunGuard`].
pub fn release_all(app: &AppHandle, dir: &str, agent: &str) -> usize {
    match shared_service(app, dir) {
        Some(service) => service.lock().release_all_claims(agent),
        None => 0,
    }
}

/// Drop finished agents from the roster, keeping the `keep` most recent.
///
/// A finished agent's facts belong to the event log, which is bounded and
/// ring-backed; its *registration* does not, and without a prune the roster
/// grows by one row per session for the life of the process until the board is
/// a list of agents that left days ago.
pub fn prune_finished(service: &Shared, keep: usize) -> usize {
    let mut svc = service.lock();
    let mut finished: Vec<(u64, String)> = svc
        .list_agents()
        .into_iter()
        .filter(|agent| {
            svc.lifecycle_of(&agent.id)
                .is_some_and(|lifecycle| lifecycle.is_terminal())
        })
        .map(|agent| (agent.last_seen_ms, agent.id))
        .collect();
    if finished.len() <= keep {
        return 0;
    }
    // Newest first, so the tail is what goes. Id breaks timestamp ties, which
    // happen when two agents finish in the same millisecond: without it the
    // HashMap's iteration order would decide which one survives.
    finished.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
    let mut dropped = 0usize;
    for (_, id) in finished.into_iter().skip(keep) {
        if svc.remove_agent(&id) {
            dropped += 1;
        }
    }
    dropped
}

// -- rendering ---------------------------------------------------------------

/// One agent's line in the board.
fn agent_line(service: &VantaService, agent: &vanta_world::Agent, viewer: Option<&str>) -> String {
    let lifecycle = service
        .lifecycle_of(&agent.id)
        .unwrap_or_else(|| HarnessLifecycle::from_agent_status(agent.status));
    let you = if viewer == Some(agent.id.as_str()) {
        " (you)"
    } else {
        ""
    };
    let active = if lifecycle.is_participant() {
        ""
    } else {
        " [finished]"
    };
    format!(
        "- {} ({}) — {}{}{}",
        agent.id, agent.role, lifecycle, active, you
    )
}

/// A readable one-liner for a world event.
///
/// `None` for the events about the repository rather than the agents, which the
/// board has nothing to add to.
fn activity_line(event: &WorldEvent) -> Option<String> {
    let text = match event {
        WorldEvent::AgentRegistered { agent, role } => format!("{agent} joined as {role}"),
        WorldEvent::AgentStatusChanged { agent, to, .. } => format!("{agent} is now {to}"),
        WorldEvent::AgentRemoved { agent } => format!("{agent} left"),
        WorldEvent::Claimed { agent, .. } => format!("{agent} claimed a file"),
        WorldEvent::Released { agent, .. } => format!("{agent} released a file"),
        WorldEvent::TaskCreated { task, .. } => format!("task {task} created"),
        WorldEvent::TaskAssigned { task, agent } => format!("task {task} assigned to {agent}"),
        WorldEvent::TaskStateChanged { task, state, .. } => format!("task {task} is {state}"),
        _ => return None,
    };
    Some(text)
}

/// The world's current state as bounded markdown: who is here, what they hold,
/// who is fighting over what, and what just happened.
pub fn render_board(service: &Shared, viewer: Option<&str>) -> String {
    let mut svc = service.lock();
    let conflicts = svc.check_conflicts();

    let mut agents = svc.list_agents();
    agents.sort_by(|a, b| {
        // Running agents first: the point of the board is who is competing with
        // me right now, and a finished agent is history.
        let running = |a: &vanta_world::Agent| a.status.is_active();
        running(b).cmp(&running(a)).then_with(|| a.id.cmp(&b.id))
    });

    // Tasks are owned copies: `claims_of` below needs `&mut` for its TTL sweep,
    // and a task list held across that borrow would not compile.
    let mut tasks: Vec<(u64, String, Option<String>, &'static str)> = svc
        .world()
        .agents()
        .tasks()
        .map(|task| {
            (
                task.id,
                task.summary.clone(),
                task.assignee.clone(),
                task.state.as_str(),
            )
        })
        .collect();
    tasks.sort_by(|a, b| {
        // Open and running work first; within a state, newest first.
        let rank = |state: &str| match state {
            "running" => 0,
            "pending" => 1,
            _ => 2,
        };
        rank(a.3).cmp(&rank(b.3)).then_with(|| b.0.cmp(&a.0))
    });

    // `claims_of` needs `&mut` for the TTL sweep, so the per-agent claims are
    // collected before the immutable borrows.
    let mut claims: Vec<(String, String)> = Vec::new();
    for agent in &agents {
        for (_, path) in svc.claims_of(&agent.id) {
            let resource = path.unwrap_or_else(|| "<unindexed file>".to_string());
            claims.push((resource, agent.id.clone()));
        }
    }

    let events: Vec<String> = svc
        .recent_events(BOARD_MAX_EVENTS * 3)
        .iter()
        .filter_map(activity_line)
        .rev()
        .take(BOARD_MAX_EVENTS)
        .collect();

    let project = svc
        .root()
        .and_then(|root| root.file_name())
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| "this project".to_string());

    let mut out = format!("## World Board — {project}\n");
    out.push_str(
        "Read-only. Other agents here are running under the harness; you cannot start or stop \
         them. A file listed as claimed by someone else will be refused to you — pick another \
         file or wait.\n",
    );

    if agents.is_empty() {
        out.push_str("\nNo agent is registered in this project yet.\n");
        return out;
    }

    out.push_str("\nAgents:\n");
    for agent in agents.iter().take(BOARD_MAX_AGENTS) {
        out.push_str(&agent_line(&svc, agent, viewer));
        out.push('\n');
    }
    if agents.len() > BOARD_MAX_AGENTS {
        out.push_str(&format!(
            "- ... and {} more\n",
            agents.len() - BOARD_MAX_AGENTS
        ));
    }

    out.push_str("\nTasks:\n");
    if tasks.is_empty() {
        out.push_str("- none\n");
    } else {
        for (id, summary, assignee, state) in tasks.iter().take(BOARD_MAX_TASKS) {
            let summary: String = summary.chars().take(100).collect();
            let assignee = assignee.as_deref().unwrap_or("unassigned");
            out.push_str(&format!("- #{id} [{state}] {summary} — {assignee}\n"));
        }
        if tasks.len() > BOARD_MAX_TASKS {
            out.push_str(&format!(
                "- ... and {} more\n",
                tasks.len() - BOARD_MAX_TASKS
            ));
        }
    }

    out.push_str("\nFile claims:\n");
    if claims.is_empty() {
        out.push_str("- none\n");
    } else {
        for (path, agent) in claims.iter().take(BOARD_MAX_CLAIMS) {
            out.push_str(&format!("- {path} — {agent}\n"));
        }
        if claims.len() > BOARD_MAX_CLAIMS {
            out.push_str(&format!(
                "- ... and {} more\n",
                claims.len() - BOARD_MAX_CLAIMS
            ));
        }
    }

    let races: Vec<_> = conflicts
        .iter()
        .filter(|c| c.agents.len() > 1)
        .take(BOARD_MAX_CLAIMS)
        .collect();
    if !races.is_empty() {
        out.push_str("\nContested:\n");
        for conflict in races {
            let path = conflict.path.as_deref().unwrap_or("<unindexed file>");
            out.push_str(&format!("- {path} — {}\n", conflict.agents.join(", ")));
        }
    }

    if !events.is_empty() {
        out.push_str("\nRecent activity:\n");
        for event in &events {
            out.push_str(&format!("- {event}\n"));
        }
    }

    if out.chars().count() > BOARD_MAX_CHARS {
        out = out.chars().take(BOARD_MAX_CHARS).collect::<String>() + "\n... board truncated.\n";
    }
    out
}

/// The one-paragraph version, for a system prompt.
///
/// Deliberately not the board: this text is re-injected every turn, so it earns
/// its tokens only while the world is actually changing. An empty string means
/// "nothing to say", which is what lets the caller skip the injection entirely.
pub fn render_awareness(service: &Shared, viewer: Option<&str>) -> String {
    let mut svc = service.lock();
    let conflicts = svc.check_conflicts();
    let agents = svc.list_agents();

    let active: Vec<&vanta_world::Agent> = agents.iter().filter(|a| a.status.is_active()).collect();
    let mut claims: Vec<(String, String)> = Vec::new();
    for agent in &active {
        for (_, path) in svc.claims_of(&agent.id) {
            claims.push((
                path.unwrap_or_else(|| "<unindexed>".to_string()),
                agent.id.clone(),
            ));
        }
    }

    // A lone finished agent is not news. One *active* agent other than the
    // viewer is.
    let others: Vec<&&vanta_world::Agent> = active
        .iter()
        .filter(|a| viewer != Some(a.id.as_str()))
        .collect();
    if others.is_empty() && claims.is_empty() && conflicts.is_empty() {
        return String::new();
    }

    let mut out = String::from("World (live): ");
    if others.is_empty() {
        out.push_str("no other agent is running here");
    } else {
        let names: Vec<String> = others
            .iter()
            .take(3)
            .map(|a| {
                let lifecycle = svc
                    .lifecycle_of(&a.id)
                    .unwrap_or_else(|| HarnessLifecycle::from_agent_status(a.status));
                format!("{} ({})", a.id, lifecycle)
            })
            .collect();
        out.push_str(&format!("{} active: {}", others.len(), names.join(", ")));
    }
    if !claims.is_empty() {
        let named: Vec<String> = claims
            .iter()
            .take(4)
            .map(|(path, agent)| format!("{path} by {agent}"))
            .collect();
        out.push_str(&format!(
            "; claimed: {}{}",
            named.join(", "),
            if claims.len() > named.len() {
                format!(" (+{} more)", claims.len() - named.len())
            } else {
                String::new()
            }
        ));
    }
    let races = conflicts.iter().filter(|c| c.agents.len() > 1).count();
    if races > 0 {
        out.push_str(&format!(
            "; {races} contested file(s) — a write may be refused"
        ));
    }
    if out.chars().count() > AWARENESS_MAX_CHARS {
        out = out.chars().take(AWARENESS_MAX_CHARS).collect::<String>() + "...";
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use parking_lot::Mutex;

    /// An in-memory world over a throwaway project directory.
    ///
    /// In memory rather than on disk because these tests are about the world's
    /// *arithmetic* — who holds what, who can see whom — and a store file would
    /// only add a filesystem failure mode to a question that has none.
    fn world(tag: &str) -> Shared {
        let root = std::env::temp_dir().join(format!(
            "haru-agentlink-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("create the project root");
        let service = VantaService::in_memory_for(&root).expect("an in-memory service");
        Arc::new(Mutex::new(service))
    }

    /// Claim through the service, the way every caller does.
    fn claim_on(service: &Shared, agent: &str, path: &str) -> ClaimNote {
        let outcome = service
            .lock()
            .claim_path(agent, path, Some(WORLD_CLAIM_TTL_MS))
            .expect("claim_path does not fail on a live service");
        ClaimNote {
            contested: outcome.is_contested(),
            path: outcome.path,
            holders: outcome.conflict.map(|c| c.agents).unwrap_or_default(),
        }
    }

    #[test]
    fn a_tracked_task_is_assigned_running_and_settles_with_the_guard() {
        let service = world("task");
        let mut guard = RunGuard::from_service(
            service.clone(),
            "/repo",
            &harness_profile(&harness_agent_id("s1")),
            HarnessLifecycle::Planning,
        );
        let task = guard
            .track_task("  fix the parser  ")
            .expect("a world task");
        // Idempotent: a second call is the same task, not a second row.
        assert_eq!(guard.track_task("another summary"), Some(task));

        {
            let svc = service.lock();
            let row = svc.world().agents().task(task).expect("the task row");
            assert_eq!(row.summary, "fix the parser");
            assert_eq!(row.assignee.as_deref(), Some(guard.agent()));
            assert_eq!(row.state, TaskState::Running);
        }

        guard.finish(HarnessLifecycle::Done);
        let svc = service.lock();
        assert_eq!(
            svc.world().agents().task(task).expect("the task row").state,
            TaskState::Done,
            "a finished run must not leave its task running"
        );
    }

    #[test]
    fn a_dropped_guard_cancels_its_task_too() {
        let service = world("task-drop");
        let task = {
            let mut guard = RunGuard::from_service(
                service.clone(),
                "/repo",
                &harness_profile(&harness_agent_id("s1")),
                HarnessLifecycle::Executing,
            );
            guard.track_task("work that never finishes")
        };
        let svc = service.lock();
        assert_eq!(
            svc.world()
                .agents()
                .task(task.expect("a task"))
                .expect("the task row")
                .state,
            TaskState::Cancelled,
            "a guard dropped without an explicit finish must not leave its task running"
        );
    }

    #[test]
    fn the_board_lists_tasks_with_their_assignee() {
        let service = world("board-tasks");
        let mut guard = RunGuard::from_service(
            service.clone(),
            "/repo",
            &sub_agent_profile(&sub_agent_id("harness:s1", "edit"), "edit"),
            HarnessLifecycle::Executing,
        );
        guard.track_task("rewrite the auth middleware");
        let board = render_board(&service, Some(guard.agent()));
        assert!(
            board.contains("Tasks:"),
            "board omits the tasks section:\n{board}"
        );
        assert!(
            board.contains("rewrite the auth middleware"),
            "board omits the task summary:\n{board}"
        );
        assert!(
            board.contains(guard.agent()),
            "board omits the task assignee:\n{board}"
        );
    }

    #[test]
    fn two_agents_in_one_world_contend_for_a_file_and_both_see_each_other() {
        let service = world("contend");
        let dir = "/repo";

        // Agent A takes the file.
        let a = RunGuard::from_service(
            service.clone(),
            dir,
            &harness_profile(&harness_agent_id("s1")),
            HarnessLifecycle::Executing,
        );
        let a_id = a.agent().to_string();
        let first = claim_on(&service, &a_id, "src/auth/token.rs");
        assert!(!first.contested, "the first claim is uncontested");
        assert!(first.holders.is_empty());

        // Agent B, registered afterwards, tries the same file.
        let b = RunGuard::from_service(
            service.clone(),
            dir,
            &sub_agent_profile(&sub_agent_id(&a_id, "edit"), "edit"),
            HarnessLifecycle::Executing,
        );
        let b_id = b.agent().to_string();
        let second = claim_on(&service, &b_id, "src/auth/token.rs");
        assert!(second.contested, "B must be told A holds the file");
        assert!(
            second.holders.contains(&a_id),
            "the conflict must name A, got {:?}",
            second.holders
        );

        // B can SEE that A is running, in both renderings.
        let board = render_board(&service, Some(&b_id));
        assert!(board.contains(&a_id), "board omits A:\n{board}");
        assert!(board.contains(&b_id), "board omits B:\n{board}");
        assert!(
            board.contains("(you)"),
            "the viewer is not marked:\n{board}"
        );
        assert!(
            board.contains("src/auth/token.rs"),
            "the contested path is missing:\n{board}"
        );
        assert!(
            board.contains("Contested:"),
            "the contention is not reported:\n{board}"
        );

        let live = render_awareness(&service, Some(&b_id));
        assert!(
            live.contains(&a_id) && live.contains("claimed"),
            "B's awareness must name A and the claim: {live}"
        );
        // A must see B, which is the same fact from the other side.
        let a_view = render_awareness(&service, Some(&a_id));
        assert!(
            a_view.contains(&b_id),
            "A should see B as the other active agent: {a_view}"
        );
    }

    #[test]
    fn a_claim_on_a_file_the_index_does_not_know_still_carries_its_path() {
        // A file created moments ago has no index row, so `claims_of` used to
        // report it with no name — which is the most contested claim in a busy
        // run and the one a model most needs spelled out.
        let service = world("synthetic");
        let agent = "harness:s1";
        claim_on(&service, agent, "src/brand_new.rs");
        let mut svc = service.lock();
        let claims = svc.claims_of(agent);
        assert_eq!(claims.len(), 1);
        assert_eq!(
            claims[0].1.as_deref(),
            Some("src/brand_new.rs"),
            "the synthetic pairing must resolve to a path"
        );
    }

    #[test]
    fn finishing_releases_every_claim_and_is_idempotent() {
        let service = world("finish");
        let mut a = RunGuard::from_service(
            service.clone(),
            "/repo",
            &harness_profile(&harness_agent_id("s1")),
            HarnessLifecycle::Executing,
        );
        let id = a.agent().to_string();
        claim_on(&service, &id, "a.rs");
        claim_on(&service, &id, "b.rs");

        a.finish(HarnessLifecycle::Done);
        // A second finish must be a no-op, not a second transition.
        a.finish(HarnessLifecycle::Failed);
        let mut svc = service.lock();
        assert!(svc.claims_of(&id).is_empty(), "claims outlived the run");
        assert_eq!(
            svc.lifecycle_of(&id),
            Some(HarnessLifecycle::Done),
            "the second finish overwrote the first"
        );
    }

    #[test]
    fn a_dropped_guard_cancels_instead_of_leaving_the_agent_running() {
        let service = world("dropped");
        let id = harness_agent_id("s1");
        {
            let _guard = RunGuard::from_service(
                service.clone(),
                "/repo",
                &harness_profile(&id),
                HarnessLifecycle::Executing,
            );
            claim_on(&service, &id, "src/a.rs");
            let mut svc = service.lock();
            assert_eq!(svc.lifecycle_of(&id), Some(HarnessLifecycle::Executing));
            assert_eq!(svc.claims_of(&id).len(), 1);
        }
        let mut svc = service.lock();
        assert_eq!(
            svc.lifecycle_of(&id),
            Some(HarnessLifecycle::Cancelled),
            "a guard dropped without an explicit finish must not leave Running"
        );
        assert!(svc.claims_of(&id).is_empty());
        assert!(svc.check_conflicts().is_empty());
    }

    #[test]
    fn two_delegates_in_one_turn_are_two_agents() {
        let parent = harness_agent_id("s1");
        let first = sub_agent_id(&parent, "delegate");
        let second = sub_agent_id(&parent, "delegate");
        assert_ne!(first, second, "delegates must not collide");
        assert!(first.starts_with("sub:delegate:"));
        assert!(second.starts_with("sub:delegate:"));
        // And across parents, too.
        assert_ne!(
            sub_agent_id(&harness_agent_id("s2"), "delegate"),
            sub_agent_id(&harness_agent_id("s1"), "delegate")
        );
    }

    #[test]
    fn sub_agent_profiles_do_not_grant_a_sub_agent_the_power_to_spawn_one() {
        for kind in [
            "read",
            "research",
            "knowledge",
            "verify",
            "edit",
            "create",
            "unknown",
        ] {
            let profile = sub_agent_profile(&format!("sub:{kind}:x:1"), kind);
            assert!(
                !profile.can(Capability::SpawnAgent),
                "{kind} may spawn agents"
            );
            assert!(
                !profile.can(Capability::Network) && !profile.can(Capability::UseMcp),
                "{kind} left the sandbox"
            );
            assert!(profile.can(Capability::ReadFiles), "{kind} cannot read");
            assert_eq!(
                profile.can(Capability::ModifyFiles),
                matches!(kind, "edit" | "create" | "unknown"),
                "{kind} has the wrong write surface"
            );
            assert_eq!(
                profile.can(Capability::ExecuteCommands),
                kind == "verify",
                "{kind} has the wrong execute surface"
            );
        }
    }

    #[test]
    fn a_sub_agent_is_granted_exactly_what_its_schemas_advertise() {
        // The pairing that keeps the grant and the tool list from drifting: a
        // write tool in a kind's schema list with no `ModifyFiles` would fail at
        // the router's capability stage, which is loud; the reverse — a granted
        // capability with no tool — is the silent one, and it is what this checks.
        for kind in [
            "read",
            "research",
            "knowledge",
            "verify",
            "edit",
            "create",
            "unknown",
        ] {
            let profile = sub_agent_profile(&format!("sub:{kind}:x:1"), kind);
            let names = crate::swarm::llm::sub_agent_tool_names(kind);
            let offers_write = names.iter().any(|name| {
                matches!(
                    *name,
                    "edit_file"
                        | "apply_patch"
                        | "apply_multi_patch"
                        | "edit_lines"
                        | "write_to_file"
                )
            });
            assert_eq!(
                profile.can(Capability::ModifyFiles),
                offers_write,
                "{kind}: ModifyFiles disagrees with the schema list"
            );
            assert_eq!(
                profile.can(Capability::ExecuteCommands),
                names.contains(&"run_command"),
                "{kind}: ExecuteCommands disagrees with the schema list"
            );
            assert!(
                names.contains(&"world_board"),
                "{kind} cannot see the world it shares"
            );
        }
    }

    #[test]
    fn pruning_drops_the_oldest_finished_agents_and_keeps_the_rest() {
        let service = world("prune");
        let mut guards = Vec::new();
        for i in 0..5 {
            let id = format!("sub:edit:harness:s{i}:{i}");
            guards.push(RunGuard::from_service(
                service.clone(),
                "/repo",
                &sub_agent_profile(&id, "edit"),
                HarnessLifecycle::Executing,
            ));
            claim_on(&service, &id, &format!("src/f{i}.rs"));
        }
        assert_eq!(service.lock().list_agents().len(), 5);
        // Two finish; three are still running.
        guards[0].finish(HarnessLifecycle::Done);
        guards[1].finish(HarnessLifecycle::Failed);
        assert_eq!(
            prune_finished(&service, 1),
            1,
            "only one finished agent is kept"
        );
        let svc = service.lock();
        assert_eq!(svc.list_agents().len(), 4, "3 running + 1 kept");
        assert_eq!(svc.lifecycle_of("sub:edit:harness:s0:0"), None);
    }

    #[test]
    fn the_board_is_bounded_however_busy_the_project_is() {
        let service = world("bounded");
        for i in 0..(BOARD_MAX_AGENTS * 3) {
            let id = format!("sub:read:harness:s:{}", i);
            let guard = RunGuard::from_service(
                service.clone(),
                "/repo",
                &sub_agent_profile(&id, "read"),
                HarnessLifecycle::Executing,
            );
            for f in 0..(BOARD_MAX_CLAIMS / 2) {
                claim_on(&service, &id, &format!("src/a{i}/f{f}.rs"));
            }
            std::mem::forget(guard);
        }
        let board = render_board(&service, None);
        assert!(
            board.chars().count() <= BOARD_MAX_CHARS + 200,
            "the board grew to {} chars",
            board.chars().count()
        );
    }

    #[test]
    fn awareness_is_silent_for_a_lone_agent() {
        let service = world("lonely");
        let mut a = RunGuard::from_service(
            service.clone(),
            "/repo",
            &harness_profile(&harness_agent_id("s1")),
            HarnessLifecycle::Executing,
        );
        assert_eq!(
            render_awareness(&service, Some(a.agent())),
            "",
            "a session with no siblings must not pay for an awareness line"
        );
        a.finish(HarnessLifecycle::Done);
        assert_eq!(
            render_awareness(&service, None),
            "",
            "a finished roster with nothing claimed is still nothing to say"
        );
    }

    #[test]
    fn a_non_terminal_transition_moves_and_a_terminal_one_needs_finish() {
        // Guards the property the Drop relies on: `set` refuses terminal states,
        // so nothing can move *out* of one except a fresh `begin`.
        let service = world("lifecycle");
        let id = harness_agent_id("s1");
        let mut guard = RunGuard::from_service(
            service.clone(),
            "/repo",
            &harness_profile(&id),
            HarnessLifecycle::Planning,
        );
        for state in [
            HarnessLifecycle::Executing,
            HarnessLifecycle::Observing,
            HarnessLifecycle::Validating,
        ] {
            guard.set(state);
            assert_eq!(service.lock().lifecycle_of(&id), Some(state));
        }
        guard.set(HarnessLifecycle::Done);
        assert_eq!(
            service.lock().lifecycle_of(&id),
            Some(HarnessLifecycle::Validating),
            "`set` must refuse a terminal state"
        );
        guard.finish(HarnessLifecycle::Failed);
        assert_eq!(
            service.lock().lifecycle_of(&id),
            Some(HarnessLifecycle::Failed)
        );
        // A settled guard is immutable: a late `set` must not resurrect it (or
        // its task) after `Drop` has already settled everything.
        guard.set(HarnessLifecycle::Executing);
        assert_eq!(
            service.lock().lifecycle_of(&id),
            Some(HarnessLifecycle::Failed),
            "`set` must refuse a state after the guard has settled"
        );
    }
}
