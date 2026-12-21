//! The `VantaService` façade: one world, one index, one query engine per project.
//!
//! # What this layer owns that VANTA deliberately does not
//!
//! * **Agent policy.** `vanta_world::Agent` is `{id, role, status, last_seen_ms}`
//!   and `AgentStatus` has four states. HARU has a twelve-state lifecycle and a
//!   real tool policy — capabilities and budget ceilings — and neither belongs in
//!   an observer crate that has no power to enforce anything. So
//!   [`HarnessLifecycle`], [`Capability`], [`AgentLimits`] and [`AgentProfile`]
//!   live here, and are translated into the world's four states in both
//!   directions.
//! * **Project isolation.** [`VantaRegistry`] owns one service per project root.
//!   Two projects must never share a revision line, a claim set or an event log.
//! * **World persistence.** VANTA's world has no store behind it. The nine
//!   `vanta_*` world tables in [`super::schema`] plus
//!   [`VantaService::save_world`] / [`VantaService::load_world`] are the whole of
//!   it.
//! * **A wall clock for claim TTLs.** See [`VantaService::claim_path`] — this is
//!   the one place the engine's assumptions and a real app's disagree, and the
//!   resolution matters.
//!
//! # What it does not do
//!
//! **There is no planner and no retrieval here, and pretending otherwise would be
//! the most useful lie in the codebase.** [`VantaService::build_context`] takes a
//! name the caller already knows and asks `Index::direct().candidates` for the
//! symbols carrying it. It does not decide which symbols matter, does not rank
//! beyond the compiler's own `MatchKind` ordering, and has no semantic or
//! embedding search — `MatchKind::Semantic` exists in the vocabulary and nothing
//! here produces it. A caller that wants "the code responsible for X" still has
//! to resolve X to a name. Vanta compiles, ranks, bounds and invalidates; it does
//! not choose.
//!
//! # Claim expiry, and why the world does not own it
//!
//! `vanta_world::VantaWorld::seal` filters claims with `c.is_live(u64::MAX / 2)` —
//! a constant standing in for "now". `Claim::is_live` is `now < expires_ms`, so
//! *any* claim whose expiry is below `u64::MAX / 2` is invisible in every sealed
//! package, and `VantaWorld::restore` calls `expire_claims(u64::MAX / 2)` and
//! therefore discards *every* TTL claim on load. The engine is consistent with
//! itself — it is written for a clock living near the top of the range — but a
//! real app's milliseconds-since-epoch do not.
//!
//! So the service keeps TTLs itself, in `VantaService::expiries`, and passes
//! `None` to `World::claim`: the world sees a claim that is always live and can
//! therefore report it, detect the conflict and release it, and the service
//! decides when it has gone stale. This is the same division of labour as
//! everything else in the crate — the world observes, the host decides — applied
//! to one field the world would otherwise read against a clock it does not have.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use anyhow::{Context as _, Result};
use parking_lot::Mutex;
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};

use vanta_core::{
    ChangeClass, Channel, ContextPackage, EntityAllocator, EntityId, FileEntity, MatchKind,
    PackageLimits, Revision, SymbolEntity, SymbolFingerprint, SymbolKind,
};
use vanta_incremental::{classify_batch, ChangeRecord, ChangeSet, DeltaEngine};
use vanta_index::{Index, IndexStats, StoreBatch, StoreRow};
use vanta_parser::ir::{IrUnit, ReferenceKind};
use vanta_parser::ParseEngine;
use vanta_query::compile::{self, Candidate, CompilationInput, FileCandidate};
use vanta_query::{memo, Acceptance, DepSet, QueryEngine, Validity};
use vanta_world::{Conflict, VantaWorld, WorldEvent};
// `vanta_world` and `vanta_core` both define `Claim` and `Rule`, and the two are
// different types with different fields. Every one of them is aliased at the
// import so a reader never has to guess which is in scope.
use vanta_world::{AgentStatus, RuleKind, RuleSet, RuleViolation};
use vanta_world::{Claim as WorldClaim, Rule as WorldRule};

pub use vanta_world::{Agent as WorldAgent, Task as WorldTask, TaskState};

// -- Capability --------------------------------------------------------------

/// What an agent is permitted to do.
///
/// Deliberately HARU's, not VANTA's. `vanta_world` has no notion of a tool, and
/// the closest thing in it — `RuleSet::tool_permitted` — decides a single
/// boolean from the tool's *name* (see [`classify_tool`] for why that is not
/// enough). A capability set is the thing an operator wants to read in a config
/// file, and a permission decision wants to know *why*.
///
/// `ModifyFiles` is a superset of `ReadFiles` in practice but not in the type: a
/// profile granted only `ModifyFiles` is describing a program that patches files
/// it has already been given, not one that browses the repository. They are
/// independent so the policy stays legible.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Capability {
    /// Read file contents (`view_file`, `batch_read`).
    ReadFiles,
    /// Search the repository (`grep_search`, `find_files`, `list_dir`).
    SearchCode,
    /// Create or change file contents (`apply_patch`, `edit_lines`, `write_to_file`).
    ModifyFiles,
    /// Run a process (`run_command`).
    ExecuteCommands,
    /// Read git state (`git_status`, `git_diff`).
    GitRead,
    /// Move git state (commit, branch, push).
    GitWrite,
    /// Reach the network (`search_web`).
    Network,
    /// Call a connected MCP server (`mcp__<server>__<tool>`).
    UseMcp,
    /// Spawn a sub-agent (`delegate`).
    SpawnAgent,
}

impl Capability {
    /// Every capability, in declaration order. `Ord` follows the declaration, so
    /// this is also the order a profile's capability set serialises in — two
    /// profiles with the same capabilities therefore produce byte-identical JSON,
    /// which is what makes a config diffable.
    pub const ALL: [Capability; 9] = [
        Capability::ReadFiles,
        Capability::SearchCode,
        Capability::ModifyFiles,
        Capability::ExecuteCommands,
        Capability::GitRead,
        Capability::GitWrite,
        Capability::Network,
        Capability::UseMcp,
        Capability::SpawnAgent,
    ];

    /// The stable snake_case spelling, used in config, in `vanta_agents` and in
    /// prompt text. It is a wire format, so it is append-only.
    pub const fn as_str(self) -> &'static str {
        match self {
            Capability::ReadFiles => "read_files",
            Capability::SearchCode => "search_code",
            Capability::ModifyFiles => "modify_files",
            Capability::ExecuteCommands => "execute_commands",
            Capability::GitRead => "git_read",
            Capability::GitWrite => "git_write",
            Capability::Network => "network",
            Capability::UseMcp => "use_mcp",
            Capability::SpawnAgent => "spawn_agent",
        }
    }

    /// Parse the spelling from [`Capability::as_str`]. `None` for anything else,
    /// so a config typo is an error rather than a silently dropped permission.
    pub fn parse(name: &str) -> Option<Capability> {
        Capability::ALL.into_iter().find(|c| c.as_str() == name)
    }
}

impl fmt::Display for Capability {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

// -- Tool effects ------------------------------------------------------------

/// What a tool does to the world, which is what a permission actually governs.
///
/// Four classes and not nine capabilities, because the question a rule asks is
/// "may this agent do this *kind* of thing", and the kinds partition cleanly:
/// reading cannot damage, writing can, executing can do anything, and external
/// leaves the sandbox.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolEffect {
    /// Observes, changes nothing.
    Read,
    /// Changes a file in the project.
    Write,
    /// Runs a process, which can do anything that process can.
    Execute,
    /// Leaves the machine: network, MCP servers, another agent.
    External,
}

impl ToolEffect {
    /// The capabilities a tool of this effect requires.
    pub const fn required_capabilities(self) -> &'static [Capability] {
        match self {
            ToolEffect::Read => &[Capability::ReadFiles, Capability::SearchCode],
            ToolEffect::Write => &[Capability::ModifyFiles],
            ToolEffect::Execute => &[Capability::ExecuteCommands],
            ToolEffect::External => &[
                Capability::Network,
                Capability::UseMcp,
                Capability::SpawnAgent,
            ],
        }
    }

    /// Whether the effect can change the repository.
    pub const fn is_mutating(self) -> bool {
        matches!(self, ToolEffect::Write | ToolEffect::Execute)
    }
}

impl fmt::Display for ToolEffect {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = match self {
            ToolEffect::Read => "read",
            ToolEffect::Write => "write",
            ToolEffect::Execute => "execute",
            ToolEffect::External => "external",
        };
        f.write_str(name)
    }
}

/// HARU's read tools. Kept as an explicit list rather than a prefix rule,
/// because two of the three editing tools are caught by Vanta's `write_`/`edit_`
/// prefix test and the third is not. See [`classify_tool`].
const READ_TOOLS: &[&str] = &[
    "view_file",
    "batch_read",
    "list_dir",
    "grep_search",
    "find_files",
    "read_file",
    "check_diagnostics",
    "lsp_definition",
    "lsp_references",
    "lsp_hover",
    "lsp_document_symbols",
    "git_status",
    "git_diff",
    "memory_search",
    "memory_graph",
    "memory_overview",
    "world_status",
    "stage",
    "skill",
    "todo_write",
    // Prototype reads. Planning writes only an ignored plan artifact under
    // .haru/prototype/plans, so it stays a read for capability purposes; the
    // apply step is the write.
    "prototype.context",
    "prototype.search",
    "prototype.patch.plan",
    "prototype.validate",
    // The quality gate only reads the checkout; its baseline command is a
    // separate tool name and stays a write.
    "quality.check",
];

const WRITE_TOOLS: &[&str] = &[
    "edit_file",
    "apply_patch",
    "edit_lines",
    "write_to_file",
    "create_file",
    "delete_file",
    "rename_file",
    "fs_write",
    "fs_delete",
    "save_memory_item",
    "schedule_task",
    "diagram",
    "prototype.patch.apply",
];

const EXECUTE_TOOLS: &[&str] = &[
    "run_command",
    "code_mode",
    "run_tests",
    "terminal",
    "shell",
    "bash",
    // `delegate` runs a whole sub-agent in this sandbox, so it is a process
    // launch with a model attached. Classifying it as `Read` because its
    // *interface* takes a task string would be exactly the name-based reasoning
    // this function exists to stop doing.
    "delegate",
];

const EXTERNAL_TOOLS: &[&str] = &["search_web", "web_fetch", "fetch_url", "http_request"];

/// Classify a tool by what it does.
///
/// The reason this exists: `vanta_world::RuleSet::tool_permitted` decides
/// read-only-ness from the tool's *name*, testing the `write_` and `edit_`
/// prefixes. That works for `write_to_file` and `edit_lines` and silently fails
/// for `apply_patch`, which is the tool the system prompt recommends for most
/// edits — so a read-only rule would permit the primary editing tool. The
/// engine's behaviour is not wrong inside its own assumptions (a deliberately
/// permissive, prefix-based check with no tool registry), but it is not
/// sufficient here, so this function is the check HARU uses and
/// [`VantaService::check_tool`] uses it too.
///
/// `mcp__<server>__<tool>` is external whatever the tool is named, because a
/// server can write a file just as easily as this process can and nothing in the
/// name would say so. An unknown tool is [`ToolEffect::External`]: the default is
/// the effect that costs the most to have guessed wrong.
pub fn classify_tool(tool_name: &str) -> ToolEffect {
    let name = tool_name.trim();
    if name.is_empty() || name.starts_with("mcp__") {
        return ToolEffect::External;
    }
    if WRITE_TOOLS.contains(&name) {
        return ToolEffect::Write;
    }
    if EXECUTE_TOOLS.contains(&name) {
        return ToolEffect::Execute;
    }
    if READ_TOOLS.contains(&name) {
        return ToolEffect::Read;
    }
    if EXTERNAL_TOOLS.contains(&name) {
        return ToolEffect::External;
    }
    ToolEffect::External
}

// -- Agent limits ------------------------------------------------------------

/// Ceilings on one agent's run.
///
/// Every field is a ceiling and none is a reservation: exceeding one produces a
/// [`LimitBreach`] a coordinator or a human acts on, never a call that fails.
/// Same posture as claims and rules, for the same reason — an observer that
/// could stop an agent has to be right about every write to stay available, and
/// one wrong judgement becomes a deadlock.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentLimits {
    /// Wall-clock ceiling for the whole run.
    pub max_runtime_ms: u64,
    /// Turn ceiling.
    pub max_iterations: u32,
    /// Tool-call ceiling across the whole run, not per turn.
    pub max_tool_calls: u32,
    /// Total tokens billed to the run.
    pub max_tokens: u64,
    /// Total spend in USD.
    pub max_cost_usd: f64,
    /// Sub-agents this agent may spawn, transitively.
    pub max_sub_agents: u32,
    /// Child processes it may have alive at once.
    pub max_processes: u32,
}

impl Default for AgentLimits {
    /// Sized for a single task in one project: generous enough that a
    /// twenty-minute debugging run is not cut off, tight enough that a loop
    /// cannot spend a day.
    fn default() -> Self {
        AgentLimits {
            max_runtime_ms: 15 * 60 * 1_000,
            max_iterations: 40,
            max_tool_calls: 120,
            max_tokens: 200_000,
            max_cost_usd: 1.00,
            max_sub_agents: 4,
            max_processes: 8,
        }
    }
}

impl AgentLimits {
    /// Every ceiling lifted to something no realistic run reaches. For a trusted
    /// interactive session, and for tests.
    pub const fn permissive() -> Self {
        AgentLimits {
            max_runtime_ms: u64::MAX,
            max_iterations: u32::MAX,
            max_tool_calls: u32::MAX,
            max_tokens: u64::MAX,
            max_cost_usd: f64::MAX,
            max_sub_agents: u32::MAX,
            max_processes: u32::MAX,
        }
    }

    /// No writes, no commands, no network, no delegation. For a reviewer, a
    /// research sub-agent, or anything whose output is meant to be read rather
    /// than applied.
    pub const fn read_only() -> Self {
        AgentLimits {
            max_runtime_ms: 5 * 60 * 1_000,
            max_iterations: 20,
            max_tool_calls: 60,
            max_tokens: 120_000,
            max_cost_usd: 0.50,
            max_sub_agents: 0,
            max_processes: 0,
        }
    }

    /// Which ceilings `usage` has passed. `>` rather than `>=`: a limit is a
    /// ceiling, not a target, and a run that lands exactly on it has not broken
    /// it.
    pub fn breaches(&self, usage: &AgentUsage) -> Vec<LimitBreach> {
        let mut out = Vec::new();
        if usage.runtime_ms > self.max_runtime_ms {
            out.push(LimitBreach::Runtime);
        }
        if usage.iterations > self.max_iterations {
            out.push(LimitBreach::Iterations);
        }
        if usage.tool_calls > self.max_tool_calls {
            out.push(LimitBreach::ToolCalls);
        }
        if usage.tokens > self.max_tokens {
            out.push(LimitBreach::Tokens);
        }
        if usage.cost_usd > self.max_cost_usd {
            out.push(LimitBreach::Cost);
        }
        if usage.sub_agents > self.max_sub_agents {
            out.push(LimitBreach::SubAgents);
        }
        if usage.processes > self.max_processes {
            out.push(LimitBreach::Processes);
        }
        out
    }
}

/// What an agent has consumed so far. Counters saturate rather than wrap: a
/// wrapped counter reads as "nothing used" and silently lifts every limit.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct AgentUsage {
    pub runtime_ms: u64,
    pub iterations: u32,
    pub tool_calls: u32,
    pub tokens: u64,
    pub cost_usd: f64,
    pub sub_agents: u32,
    pub processes: u32,
}

/// Which ceiling was passed. A flat enum rather than a message, so a caller can
/// match on it and a test can assert on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LimitBreach {
    Runtime,
    Iterations,
    ToolCalls,
    Tokens,
    Cost,
    SubAgents,
    Processes,
}

impl fmt::Display for LimitBreach {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            LimitBreach::Runtime => "runtime",
            LimitBreach::Iterations => "iterations",
            LimitBreach::ToolCalls => "tool calls",
            LimitBreach::Tokens => "tokens",
            LimitBreach::Cost => "cost",
            LimitBreach::SubAgents => "sub-agents",
            LimitBreach::Processes => "processes",
        };
        f.write_str(text)
    }
}

// -- Agent profile -----------------------------------------------------------

/// Everything HARU knows about one agent's policy, in one value.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentProfile {
    pub agent_id: String,
    pub role: String,
    pub capabilities: BTreeSet<Capability>,
    pub limits: AgentLimits,
    /// Directory the agent is confined to, relative to the project root. Empty
    /// means the whole project. Stored so a coordinator can tell two agents in
    /// one project apart, and so a claim conflict can be reported as "in the same
    /// place" rather than as two bare entity ids.
    pub working_dir: String,
}

impl AgentProfile {
    /// A profile with no capabilities, default limits, and the whole project as
    /// its working directory.
    ///
    /// Empty is the *documented* default rather than a safe one, and
    /// [`VantaService::check_tool`] treats an agent with no registered profile as
    /// unrestricted. That mirrors `RuleSet::is_read_only`, which fails open on an
    /// unknown scope because "a rule system that fails closed by default makes
    /// every typo a deadlock". The difference is that the empty set here is
    /// visible — `capabilities: []` in the config — rather than implied by a
    /// missing rule.
    pub fn new(agent_id: impl Into<String>, role: impl Into<String>) -> Self {
        AgentProfile {
            agent_id: agent_id.into(),
            role: role.into(),
            capabilities: BTreeSet::new(),
            limits: AgentLimits::default(),
            working_dir: String::new(),
        }
    }

    /// The default ceilings. Named on the profile because that is where an
    /// operator changes them; `AgentLimits::default` is the same value.
    pub fn default_limits() -> AgentLimits {
        AgentLimits::default()
    }

    /// Grant a capability.
    pub fn allow(mut self, capability: Capability) -> Self {
        self.capabilities.insert(capability);
        self
    }

    /// Withdraw a capability.
    pub fn deny(mut self, capability: Capability) -> Self {
        self.capabilities.remove(&capability);
        self
    }

    /// Confine the agent to a subdirectory of the project.
    pub fn working_in(mut self, dir: impl Into<String>) -> Self {
        self.working_dir = dir.into();
        self
    }

    /// Override the limits wholesale.
    pub fn with_limits(mut self, limits: AgentLimits) -> Self {
        self.limits = limits;
        self
    }

    /// Whether the profile grants `capability`.
    pub fn can(&self, capability: Capability) -> bool {
        self.capabilities.contains(&capability)
    }

    /// The capabilities a tool of this effect needs and the profile lacks.
    pub fn permits(&self, effect: ToolEffect) -> Vec<Capability> {
        effect
            .required_capabilities()
            .iter()
            .copied()
            .filter(|c| !self.can(*c))
            .collect()
    }
}

// -- Harness lifecycle -------------------------------------------------------

/// The twelve states a harness session can be in.
///
/// HARU's, not VANTA's. `vanta_world::AgentStatus` is four states chosen for a
/// different question — "is this agent still a participant?" — and the harness's
/// states answer a different one. [`HarnessLifecycle::to_agent_status`] collapses
/// twelve into four, and the collapse is lossy in a specific way that
/// [`HarnessLifecycle::from_agent_status`] documents rather than hides: five
/// harness states map to `AgentStatus::Idle`, so reading a `Running` agent back
/// gives `Planning` and there is no way to recover that it was `Executing`.
///
/// The round trip is therefore not an identity and must not be used as one. The
/// exact state lives in `VantaService::lifecycles` and in `vanta_agents.lifecycle`;
/// the four-state view is what a `ContextPackage` reports to another agent, where
/// "is it still working?" is the only question being asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HarnessLifecycle {
    /// Registered, nothing started.
    Created,
    /// Reasoning about the task, no edits yet.
    Planning,
    /// Making changes.
    Executing,
    /// Reading results, not writing.
    Observing,
    /// Running checks.
    Validating,
    /// Finished successfully.
    Done,
    /// Needs a human decision.
    WaitingForUser,
    /// Needs a tool result or a permission.
    WaitingForTool,
    /// Cannot proceed.
    Blocked,
    /// Finished unsuccessfully.
    Failed,
    /// Stopped by the harness or the user.
    Cancelled,
    /// Suspended, resumable.
    Paused,
}

impl HarnessLifecycle {
    pub const ALL: [HarnessLifecycle; 12] = [
        HarnessLifecycle::Created,
        HarnessLifecycle::Planning,
        HarnessLifecycle::Executing,
        HarnessLifecycle::Observing,
        HarnessLifecycle::Validating,
        HarnessLifecycle::Done,
        HarnessLifecycle::WaitingForUser,
        HarnessLifecycle::WaitingForTool,
        HarnessLifecycle::Blocked,
        HarnessLifecycle::Failed,
        HarnessLifecycle::Cancelled,
        HarnessLifecycle::Paused,
    ];

    /// The stable spelling, used in `vanta_agents.lifecycle` and in the UI.
    pub const fn as_str(self) -> &'static str {
        match self {
            HarnessLifecycle::Created => "created",
            HarnessLifecycle::Planning => "planning",
            HarnessLifecycle::Executing => "executing",
            HarnessLifecycle::Observing => "observing",
            HarnessLifecycle::Validating => "validating",
            HarnessLifecycle::Done => "done",
            HarnessLifecycle::WaitingForUser => "waiting_for_user",
            HarnessLifecycle::WaitingForTool => "waiting_for_tool",
            HarnessLifecycle::Blocked => "blocked",
            HarnessLifecycle::Failed => "failed",
            HarnessLifecycle::Cancelled => "cancelled",
            HarnessLifecycle::Paused => "paused",
        }
    }

    pub fn parse(name: &str) -> Option<HarnessLifecycle> {
        HarnessLifecycle::ALL
            .into_iter()
            .find(|s| s.as_str() == name)
    }

    /// Collapse to the world's four states.
    ///
    /// The five non-`Running` harness states map to `Idle` rather than to
    /// `Stopped` because `Stopped` means *gone* in `vanta_world`: a `Stopped`
    /// agent is excluded from sealed packages entirely, and an agent waiting for
    /// a human is emphatically still in the room. Only `Cancelled` becomes
    /// `Stopped`, and `remove_agent` — which is how the harness really deletes an
    /// agent — is available for the rest.
    pub const fn to_agent_status(self) -> AgentStatus {
        match self {
            HarnessLifecycle::Created
            | HarnessLifecycle::WaitingForUser
            | HarnessLifecycle::WaitingForTool
            | HarnessLifecycle::Blocked
            | HarnessLifecycle::Paused => AgentStatus::Idle,
            HarnessLifecycle::Planning
            | HarnessLifecycle::Executing
            | HarnessLifecycle::Observing
            | HarnessLifecycle::Validating => AgentStatus::Running,
            HarnessLifecycle::Done | HarnessLifecycle::Failed => AgentStatus::Done,
            HarnessLifecycle::Cancelled => AgentStatus::Stopped,
        }
    }

    /// The canonical harness state for a world status.
    ///
    /// The canonical pick is the first in declaration order, which is arbitrary
    /// and therefore not to be trusted as a recovery. Use
    /// [`HarnessLifecycle::candidates_for`] when the difference matters.
    pub fn from_agent_status(status: AgentStatus) -> HarnessLifecycle {
        HarnessLifecycle::candidates_for(status)
            .first()
            .copied()
            // Unreachable: every `AgentStatus` variant is covered by
            // `candidates_for`. Falling back rather than panicking, because this
            // runs on a restored row a future build may have written.
            .unwrap_or(HarnessLifecycle::Created)
    }

    /// Every harness state that collapses to `status`.
    pub fn candidates_for(status: AgentStatus) -> &'static [HarnessLifecycle] {
        match status {
            AgentStatus::Idle => &[
                HarnessLifecycle::Created,
                HarnessLifecycle::WaitingForUser,
                HarnessLifecycle::WaitingForTool,
                HarnessLifecycle::Blocked,
                HarnessLifecycle::Paused,
            ],
            AgentStatus::Running => &[
                HarnessLifecycle::Planning,
                HarnessLifecycle::Executing,
                HarnessLifecycle::Observing,
                HarnessLifecycle::Validating,
            ],
            AgentStatus::Done => &[HarnessLifecycle::Done, HarnessLifecycle::Failed],
            AgentStatus::Stopped => &[HarnessLifecycle::Cancelled],
        }
    }

    /// Whether the agent is still a participant in the world.
    ///
    /// Delegates to the world's own definition rather than restating the mapping:
    /// this is the property that decides whether another agent is told about it,
    /// and the world's version is the one `seal` filters on.
    pub fn is_participant(self) -> bool {
        self.to_agent_status().is_active()
    }

    /// Whether the run is over, one way or another.
    pub const fn is_terminal(self) -> bool {
        matches!(
            self,
            HarnessLifecycle::Done | HarnessLifecycle::Failed | HarnessLifecycle::Cancelled
        )
    }
}

impl fmt::Display for HarnessLifecycle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

// -- Tool decisions ----------------------------------------------------------

/// Whether one agent may use one tool in one scope, and why.
///
/// One value rather than three booleans, because the three are not independent:
/// a rule violation and a missing capability are different failures with
/// different fixes, and a caller that sees only `permitted: false` cannot tell a
/// misconfigured rule from an over-tight profile.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolDecision {
    pub agent: String,
    /// The scope the rules were checked against. `"*"` means the wildcard rules
    /// only — `RuleSet::applicable("*")` selects exactly those, so it is not the
    /// same as "everywhere".
    pub scope: String,
    pub tool: String,
    pub effect: ToolEffect,
    /// What the tool's effect requires, whether or not the agent has it.
    pub required_capabilities: Vec<Capability>,
    /// Of those, the ones the agent's profile does not grant.
    pub missing_capabilities: Vec<Capability>,
    /// Violations from the rule set.
    pub rule_violations: Vec<RuleViolation>,
    /// Whether capabilities were consulted. `false` when the agent has no
    /// registered profile, in which case nothing is missing.
    pub capability_enforced: bool,
    /// The conjunction. Advisory: nothing here stops a tool call — the harness
    /// decides what to do with a `false`.
    pub permitted: bool,
}

// -- Claims ------------------------------------------------------------------

/// The result of claiming a path.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClaimOutcome {
    pub agent: String,
    pub path: String,
    pub resource: EntityId,
    /// Whether the id was synthesised because the file is not in the index. See
    /// [`VantaService::entity_for_path`].
    pub synthetic_id: bool,
    /// When the claim goes stale, on the service's monotonic clock.
    pub expires_ms: Option<u64>,
    /// Everyone now holding the resource, when there is more than one agent.
    pub conflict: Option<Conflict>,
}

impl ClaimOutcome {
    /// Whether another agent already holds this path.
    pub fn is_contested(&self) -> bool {
        self.conflict.as_ref().is_some_and(|c| c.is_race())
    }
}

/// A live conflict, with the path spelled out.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClaimConflict {
    pub resource: EntityId,
    /// The path, when the resource is a file the index knows.
    pub path: Option<String>,
    pub agents: Vec<String>,
}

// -- Context requests --------------------------------------------------------

/// What to build a context package for.
///
/// A struct rather than a dozen parameters, because the alternative is a
/// function whose arguments can be transposed without the compiler noticing — and
/// `floor` and `depth` transposed silently produce a wrong answer. Same
/// reasoning as `vanta_query::CompilationInput`, which this wraps.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ContextRequest {
    /// Free text, carried into the package and used as the memo key. This is
    /// *not* searched: see [`VantaService::build_context`].
    pub query: String,
    /// The symbol name to resolve. `None` builds a package with no matches,
    /// which is still worth having — the world state, the rules and the claims
    /// are all real information.
    pub name: Option<String>,
    /// Extra memo-key component, for callers that want two questions about the
    /// same name kept apart.
    pub scope: Option<String>,
    pub limits: Option<PackageLimits>,
    pub floor: Option<f64>,
    pub depth: Option<u32>,
    /// Inline source for the top-ranked files. Off by default: a context block
    /// carrying source goes stale on every keystroke, and the spans are enough.
    pub include_content: bool,
    /// Ceiling on how many lines of a file are read when `include_content` is set.
    pub content_lines: u32,
    /// Cache the result in the query engine's memo.
    pub memoize: bool,
}

impl ContextRequest {
    /// A request for `name`, with the compiler's defaults.
    pub fn for_name(query: impl Into<String>, name: impl Into<String>) -> Self {
        ContextRequest {
            query: query.into(),
            name: Some(name.into()),
            scope: None,
            limits: None,
            floor: None,
            depth: None,
            include_content: false,
            content_lines: 120,
            memoize: true,
        }
    }

    /// A request with no name: world state, rules and claims only.
    pub fn ambient(query: impl Into<String>) -> Self {
        ContextRequest {
            query: query.into(),
            name: None,
            ..ContextRequest::for_name("", "")
        }
    }

    fn to_input(&self, revision: Revision) -> CompilationInput {
        CompilationInput {
            revision,
            limits: self.limits,
            floor: self.floor,
            depth: self.depth,
            rules: Vec::new(),
            include_content: self.include_content,
            content_lines: self.content_lines,
        }
    }

    /// The memo key. The resolved name is folded in as a "domain" so two agents
    /// asking different questions with the same prose do not share an entry.
    fn memo_key(&self) -> String {
        let domains: Vec<&str> = self
            .name
            .as_deref()
            .into_iter()
            .chain(self.scope.as_deref())
            .collect();
        memo::memo_key(&self.query, &domains)
    }
}

// -- Results -----------------------------------------------------------------

/// What indexing one file produced.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IndexedFile {
    pub path: String,
    pub file: EntityId,
    pub language: String,
    pub symbols: usize,
    pub edges: usize,
    /// References the parser saw that resolved to no declaration in the project.
    /// Counted rather than dropped silently: a high number means the index is
    /// answering "not found" for reasons the caller should know about.
    pub unresolved: usize,
    /// Declarations this file used to make and no longer does, retired by the
    /// write. Always `0` from [`VantaService::index_sources`], which only ever
    /// upserts; only [`VantaService::reindex_source`] retracts, and it is the
    /// number that distinguishes a real re-index from a re-parse.
    pub retracted: usize,
}

/// A task as read back from `vanta_tasks`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TaskRecord {
    pub id: u64,
    pub summary: String,
    pub assignee: Option<String>,
    pub state: TaskState,
}

/// What one commit cost.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CommitOutcome {
    pub revision: Revision,
    pub files: Vec<EntityId>,
    /// Domains whose epoch moved, in name order.
    pub epochs_moved: Vec<String>,
    /// Cached contexts evicted by the commit.
    pub invalidated: u32,
    /// Whether the invalidation limit was hit, so `invalidated` is a floor.
    pub invalidation_overflow: bool,
    /// Events appended to the world's log by this commit.
    pub world_events: usize,
}

// -- Internals ---------------------------------------------------------------

/// Symbol metadata the store holds but exposes only through `load_all`.
///
/// Derived, and rebuildable from the store: the store is authoritative and this
/// is a mirror kept so `build_context` can name a symbol's file, span and
/// qualified name without re-reading every row per query. `VantaWorld` has no
/// such table, and `Index::direct()` returns a `NameHit` with no name, no span
/// and no qualified name — not enough to compile a package.
#[derive(Debug, Clone, PartialEq)]
struct SymbolMeta {
    file: EntityId,
    name: String,
    qualified_name: String,
    kind: SymbolKind,
    start_line: u32,
    end_line: u32,
    fingerprint: SymbolFingerprint,
}

/// A monotonic clock, kept apart so nothing can pass a wall-clock value to a
/// place that expects monotonicity.
#[derive(Debug)]
struct MonotonicClock {
    origin: Instant,
}

impl MonotonicClock {
    fn new() -> Self {
        MonotonicClock {
            origin: Instant::now(),
        }
    }

    /// Milliseconds since the service was constructed. Saturating, so a clock
    /// that has been up longer than `u64` milliseconds reads as "very old" rather
    /// than wrapping to zero and un-expiring every claim.
    fn now_ms(&self) -> u64 {
        u64::try_from(self.origin.elapsed().as_millis()).unwrap_or(u64::MAX)
    }
}

impl Default for MonotonicClock {
    fn default() -> Self {
        Self::new()
    }
}

// -- The service -------------------------------------------------------------

/// One project's Vanta: world, index, query engine and parser, behind one lock.
///
/// Every method takes the whole service, and the registry hands out an
/// `Arc<Mutex<…>>`. That is coarse on purpose: a claim, a commit and a context
/// build all read the same revision, and a finer-grained design would have to
/// make them agree rather than letting one lock do it.
pub struct VantaService {
    /// Project root, for reading source when a package inlines content. `None`
    /// for a service with no project behind it, which then never inlines.
    root: Option<PathBuf>,
    /// Where the index store lives, for diagnostics. `None` when in memory.
    store_path: Option<PathBuf>,
    world: VantaWorld,
    /// The service's own delta engine.
    ///
    /// Held rather than borrowed from the world because `VantaWorld` exposes
    /// `engine()` as `&DeltaEngine` and has no `engine_mut`, and
    /// `VantaWorld::commit` only appends events — it does not advance anything.
    /// A revision means "a set of changes a reader can be told about", and only
    /// this engine can produce one.
    engine: DeltaEngine,
    index: Index,
    query: QueryEngine,
    /// `None` when the six bundled grammars failed their ABI check. Parsing is
    /// then unavailable and every other operation still works, because an
    /// unparseable language must not take the world down with it.
    parser: Option<ParseEngine>,
    /// Id source, shared by store rows and synthesised claim ids so a
    /// synthesised id can never alias a real entity.
    ids: EntityAllocator,
    meta: BTreeMap<u64, SymbolMeta>,
    /// `(file id, qualified name) -> symbol id`, so re-indexing a file keeps its
    /// symbols' identities — which is what makes a rename a rename rather than a
    /// delete plus a create.
    by_qualified: BTreeMap<(u64, String), u64>,
    /// Paths with no index row, and the id minted for them. See
    /// [`VantaService::entity_for_path`].
    synthetic: BTreeMap<String, EntityId>,
    profiles: BTreeMap<String, AgentProfile>,
    lifecycles: BTreeMap<String, HarnessLifecycle>,
    /// Tasks read from `vanta_tasks` but not adopted into the world yet. See
    /// [`VantaService::adopt_tasks`] for why they are not adopted on load.
    restored_tasks: Vec<TaskRecord>,
    /// `(agent, resource) -> the monotonic time the claim goes stale`.
    ///
    /// The service's, not the world's: `VantaWorld::seal` and
    /// `VantaWorld::restore` test expiry against `u64::MAX / 2`, so a TTL claim
    /// built on a real clock would be invisible to every sealed package and
    /// discarded on every load. See the module docs.
    expiries: BTreeMap<(String, EntityId), u64>,
    clock: MonotonicClock,
    /// Id source for memoised results, which the dependency graph addresses
    /// numerically.
    result_seq: u64,
}

impl VantaService {
    /// A service over an in-memory index. Nothing survives the drop, which is
    /// what a test wants and what a project that has not chosen a store path
    /// gets.
    pub fn in_memory() -> Result<Self> {
        let index = Index::in_memory().map_err(vanta_store_error)?;
        VantaService::assemble(index, None, None)
    }

    /// A service over an index store at `path`, creating and migrating it if it
    /// is new.
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() && !parent.exists() {
                std::fs::create_dir_all(parent)
                    .with_context(|| format!("creating {}", parent.display()))?;
            }
        }
        let (index, rows) = Index::open_with_rows(&path.to_string_lossy(), false)
            .map_err(vanta_store_error)
            .with_context(|| format!("opening the Vanta index store at {}", path.display()))?;
        VantaService::assemble_with_rows(index, rows, None, Some(path.to_path_buf()))
    }

    /// A service over an `Index` the caller built.
    ///
    /// The general constructor: everything else here is a thin wrapper over it.
    /// Use it when the store has to be opened in some way this crate does not
    /// offer — read-only, or shared between services.
    pub fn from_index(
        index: Index,
        root: Option<PathBuf>,
        store_path: Option<PathBuf>,
    ) -> Result<Self> {
        VantaService::assemble(index, root, store_path)
    }

    /// A service that can read project source to inline into a package.
    pub fn open_in(root: &Path, store_path: &Path) -> Result<Self> {
        let mut service = VantaService::open(store_path)?;
        service.root = Some(root.to_path_buf());
        Ok(service)
    }

    /// An in-memory service that can read project source. For tests, and for
    /// "show me a package" without a store file.
    pub fn in_memory_for(root: &Path) -> Result<Self> {
        let mut service = VantaService::in_memory()?;
        service.root = Some(root.to_path_buf());
        Ok(service)
    }

    fn assemble(index: Index, root: Option<PathBuf>, store_path: Option<PathBuf>) -> Result<Self> {
        let rows = index.store().load_all().map_err(vanta_store_error)?;
        VantaService::assemble_with_rows(index, rows, root, store_path)
    }

    fn assemble_with_rows(
        index: Index,
        rows: StoreRow,
        root: Option<PathBuf>,
        store_path: Option<PathBuf>,
    ) -> Result<Self> {
        let parser = match ParseEngine::builtin() {
            Ok(engine) => Some(engine),
            Err(e) => {
                // Not fatal, and deliberately not an error: the world, the
                // claims, the rules and the event log are all still useful without
                // a parser, and refusing to start would make one bad grammar
                // indistinguishable from a broken install.
                tracing::warn!(
                    "vanta: bundled grammars unavailable ({}); parsing disabled",
                    e
                );
                None
            }
        };
        let mut service = VantaService {
            root,
            store_path,
            world: VantaWorld::new(),
            engine: DeltaEngine::new(),
            index,
            query: QueryEngine::default(),
            parser,
            meta: BTreeMap::new(),
            by_qualified: BTreeMap::new(),
            synthetic: BTreeMap::new(),
            profiles: BTreeMap::new(),
            lifecycles: BTreeMap::new(),
            restored_tasks: Vec::new(),
            expiries: BTreeMap::new(),
            clock: MonotonicClock::new(),
            result_seq: 0,
            // Resumed past the store's highest id, so a synthesised claim id can
            // never be handed to an entity that already exists. Assigned in
            // `adopt_store_rows` once the rows are in hand.
            ids: EntityAllocator::new(0),
        };
        service.adopt_store_rows(&rows);
        Ok(service)
    }

    /// Rebuild the derived metadata mirrors from authoritative store rows.
    fn adopt_store_rows(&mut self, rows: &StoreRow) {
        self.meta.clear();
        self.by_qualified.clear();
        for symbol in &rows.symbols {
            self.meta.insert(
                symbol.id.raw(),
                SymbolMeta {
                    file: symbol.file,
                    name: symbol.name.clone(),
                    qualified_name: symbol.qualified_name.clone(),
                    kind: symbol.kind,
                    start_line: symbol.start_line,
                    end_line: symbol.end_line,
                    fingerprint: symbol.fingerprint,
                },
            );
            self.by_qualified.insert(
                (symbol.file.raw(), symbol.qualified_name.clone()),
                symbol.id.raw(),
            );
        }
        if let Some(highest) = highest_entity_id(rows) {
            self.ids = EntityAllocator::resume_from(0, highest);
        }
    }

    // -- Accessors ----------------------------------------------------------

    /// The project root, when the service has one.
    pub fn root(&self) -> Option<&Path> {
        self.root.as_deref()
    }

    /// Point the service at a project root, so it can read source to inline.
    pub fn set_root(&mut self, root: impl Into<PathBuf>) {
        self.root = Some(root.into());
    }

    /// Where the index store lives, or `None` for an in-memory service.
    pub fn store_path(&self) -> Option<&Path> {
        self.store_path.as_deref()
    }

    pub fn index(&self) -> &Index {
        &self.index
    }

    pub fn index_mut(&mut self) -> &mut Index {
        &mut self.index
    }

    pub fn world(&self) -> &VantaWorld {
        &self.world
    }

    /// The world, mutably. Every mutation of agent state, rules or tasks goes
    /// through here, and every one of them logs.
    pub fn world_mut(&mut self) -> &mut VantaWorld {
        &mut self.world
    }

    pub fn query(&self) -> &QueryEngine {
        &self.query
    }

    pub fn query_mut(&mut self) -> &mut QueryEngine {
        &mut self.query
    }

    /// The engine that owns this project's revision line and epoch table.
    pub fn engine(&self) -> &DeltaEngine {
        &self.engine
    }

    /// The current revision. The engine's, because the engine is the only thing
    /// that advances one.
    pub fn revision(&self) -> Revision {
        self.engine.revision()
    }

    /// The epoch table, for a reader recording what it observed.
    pub fn epochs(&self) -> &vanta_core::EpochTable {
        self.engine.epochs()
    }

    /// Whether a parser is available. `false` means the six bundled grammars
    /// failed their ABI check, and only parsing is affected.
    pub fn can_parse(&self) -> bool {
        self.parser.is_some()
    }

    /// Index statistics, for a status readout.
    pub fn index_stats(&self) -> IndexStats {
        self.index.stats()
    }

    /// The shape the graph derivation is keyed on.
    ///
    /// [`Self::index_stats`] reports the number of rows in `vanta_edges`; a
    /// derived graph has one edge per *non-self* row, because a self-edge is
    /// containment rather than a relationship and the influence matrix refuses
    /// to store one. The matrix stores both directions of every relationship
    /// (`add_symmetric`), so halving its entry count is the same number without
    /// a table scan. A persisted graph record is stamped with that derived
    /// count; checking it against the raw row count made every record
    /// unloadable on an index that contains even one self-edge, so the graph
    /// stage could never be recorded complete and every cold start rebuilt
    /// Louvain and Tarjan over the whole index.
    pub fn graph_shape(&self) -> (usize, u64, usize) {
        let stats = self.index_stats();
        (
            stats.files,
            stats.symbols,
            self.index.influence().edge_count() / 2,
        )
    }

    /// The world's one-line summary, as `vanta_world::summary` renders it.
    pub fn world_summary(&self) -> String {
        vanta_world::summary(&self.world)
    }

    // -- Agents and profiles ------------------------------------------------

    /// Register an agent with its full policy.
    ///
    /// Returns `true` when the agent was new. A re-registration is a heartbeat:
    /// it refreshes `last_seen_ms` and updates the profile, and deliberately does
    /// *not* move the agent back to `Running`, because "still alive" and "still
    /// working" are different claims and only the harness can make the second.
    pub fn register_agent(&mut self, profile: &AgentProfile) -> bool {
        let now = self.clock.now_ms();
        let existed = self.world.agents().agent(&profile.agent_id).is_some();
        self.world
            .register_agent(&profile.agent_id, &profile.role, now);
        self.profiles
            .insert(profile.agent_id.clone(), profile.clone());
        // A new agent starts where the profile's own record says, not where the
        // world defaulted to: `VantaWorld::register_agent` sets `Running` for a
        // fresh agent, which is the wrong answer for one that has not started.
        let lifecycle = self
            .lifecycles
            .get(&profile.agent_id)
            .copied()
            .unwrap_or(HarnessLifecycle::Created);
        self.lifecycles.insert(profile.agent_id.clone(), lifecycle);
        self.world
            .set_agent_status(&profile.agent_id, lifecycle.to_agent_status());
        !existed
    }

    /// Move an agent to a harness state. `false` when the agent is unknown, in
    /// which case nothing changes and nothing is logged.
    pub fn set_lifecycle(&mut self, agent: &str, lifecycle: HarnessLifecycle) -> bool {
        let applied = self
            .world
            .set_agent_status(agent, lifecycle.to_agent_status());
        if applied {
            self.lifecycles.insert(agent.to_string(), lifecycle);
        }
        applied
    }

    /// The exact harness state, which the world's four states cannot express.
    pub fn lifecycle_of(&self, agent: &str) -> Option<HarnessLifecycle> {
        self.lifecycles.get(agent).copied()
    }

    /// Every agent the world holds, in id order.
    pub fn list_agents(&self) -> Vec<WorldAgent> {
        self.world.agents().agents().cloned().collect()
    }

    /// The registered profile for an agent.
    pub fn profile(&self, agent: &str) -> Option<&AgentProfile> {
        self.profiles.get(agent)
    }

    /// Replace an agent's policy without touching its lifecycle or its claims.
    pub fn set_profile(&mut self, profile: AgentProfile) {
        let now = self.clock.now_ms();
        self.world
            .register_agent(&profile.agent_id, &profile.role, now);
        self.profiles.insert(profile.agent_id.clone(), profile);
    }

    /// Which of an agent's ceilings its usage has passed. Empty for an agent with
    /// no registered profile, because there is no policy to be measured against.
    pub fn limit_breaches(&self, agent: &str, usage: &AgentUsage) -> Vec<LimitBreach> {
        self.profiles
            .get(agent)
            .map(|p| p.limits.breaches(usage))
            .unwrap_or_default()
    }

    /// Remove an agent, releasing its claims and its unfinished tasks.
    ///
    /// Also drops its profile, lifecycle and TTLs, because a claim the removed
    /// agent no longer holds must not keep a deadline in a table nobody reads.
    pub fn remove_agent(&mut self, agent: &str) -> bool {
        self.expiries.retain(|(a, _), _| a != agent);
        self.profiles.remove(agent);
        self.lifecycles.remove(agent);
        self.world.remove_agent(agent)
    }

    // -- Claims -------------------------------------------------------------

    /// Claim a path for an agent, for `ttl_ms` if given.
    ///
    /// A claim is **recorded even when it conflicts** — that is the point of the
    /// design. A second agent claiming a held file shows up in
    /// [`VantaService::check_conflicts`] with both names, which a human or a
    /// coordinator can resolve. If the claim were refused instead, the second
    /// agent would proceed unrecorded, which is strictly worse: the collision
    /// would exist and be invisible.
    ///
    /// The TTL is held by the service, not by the world — see the module docs for
    /// why. `expires_ms` in the returned outcome is on the service's monotonic
    /// clock, which is not comparable with wall-clock milliseconds and is not
    /// meant to be.
    ///
    /// The agent does not have to be registered. A claim is a fact about a file,
    /// and requiring a profile in order to state one would mean an unregistered
    /// agent cannot be stopped from touching a file another agent is editing.
    pub fn claim_path(
        &mut self,
        agent: &str,
        path: &str,
        ttl_ms: Option<u64>,
    ) -> Result<ClaimOutcome> {
        let now = self.clock.now_ms();
        let (resource, synthetic_id) = self.entity_for_path(path);
        // The TTL goes to the world as well as to `self.expiries`. The world used
        // to receive `None` because `seal`/`restore` compared expiry against a
        // stand-in clock that reported every TTL'd claim as expired; both now take
        // the clock explicitly, so handing it the real TTL means a sealed package
        // and a restored world agree with this service about which claims are
        // live. `self.expiries` is still consulted, because the world is in-memory
        // and a claim made in another session is not in its table.
        let conflict = self.world.claim(agent, resource, now, ttl_ms);
        let expires_ms = ttl_ms.map(|ttl| now.saturating_add(ttl));
        if let Some(expiry) = expires_ms {
            self.expiries.insert((agent.to_string(), resource), expiry);
        }
        Ok(ClaimOutcome {
            agent: agent.to_string(),
            path: path.to_string(),
            resource,
            synthetic_id,
            expires_ms,
            conflict,
        })
    }

    /// Release one agent's claim on a path. `false` when it held nothing, which
    /// is normal rather than an error: two agents releasing the same resource is
    /// a thing that happens.
    pub fn release_path(&mut self, agent: &str, path: &str) -> Result<bool> {
        let Some(resource) = self.entity_id_of(path) else {
            return Ok(false);
        };
        self.expiries.remove(&(agent.to_string(), resource));
        Ok(self.world.release(agent, resource))
    }

    /// Drop every claim whose TTL has passed, and report how many went.
    ///
    /// Released rather than silently removed, so the log says the reservation
    /// went away — a coordinator that only watched claims would otherwise keep
    /// believing the file is held.
    pub fn expire_claims(&mut self) -> usize {
        let now = self.clock.now_ms();
        let expired: Vec<(String, EntityId)> = self
            .expiries
            .iter()
            .filter(|(_, expiry)| **expiry <= now)
            .map(|((agent, resource), _)| (agent.clone(), *resource))
            .collect();
        for (agent, resource) in &expired {
            self.expiries.remove(&(agent.clone(), *resource));
            self.world.release(agent, *resource);
        }
        expired.len()
    }

    /// Live conflicts, each with its path spelled out.
    ///
    /// Expiry is swept first, because a conflict against a claim that has gone
    /// stale is a conflict against nothing.
    pub fn check_conflicts(&mut self) -> Vec<ClaimConflict> {
        self.expire_claims();
        let now = self.clock.now_ms();
        self.world
            .agents()
            .conflicts(now)
            .into_iter()
            .map(|conflict: Conflict| {
                let path = self
                    .index
                    .direct()
                    .path_of_id(conflict.resource)
                    .map(|p| p.to_string())
                    .or_else(|| {
                        self.synthetic
                            .iter()
                            .find(|(_, id)| **id == conflict.resource)
                            .map(|(path, _)| path.clone())
                    });
                ClaimConflict {
                    resource: conflict.resource,
                    path,
                    agents: conflict.agents,
                }
            })
            .collect()
    }

    /// The live claims an agent holds.
    ///
    /// The path falls back to the `synthetic` pairing, exactly as
    /// [`VantaService::check_conflicts`] does. A claim on a file the index does
    /// not know has no row to resolve against, so without the fallback the most
    /// interesting claim in a busy run — the one on a file that was just
    /// created — is the only one reported without a name.
    pub fn claims_of(&mut self, agent: &str) -> Vec<(EntityId, Option<String>)> {
        self.expire_claims();
        let now = self.clock.now_ms();
        let synthetic = self.synthetic.clone();
        self.world
            .agents()
            .held_by(agent, now)
            .into_iter()
            .map(|resource| {
                let path = self
                    .index
                    .direct()
                    .path_of_id(resource)
                    .map(|p| p.to_string())
                    .or_else(|| {
                        synthetic
                            .iter()
                            .find(|(_, id)| **id == resource)
                            .map(|(path, _)| path.clone())
                    });
                (resource, path)
            })
            .collect()
    }

    /// Drop every claim an agent holds, and report how many went.
    ///
    /// Deliberately path-free: resolving each claim back to a string to feed
    /// [`VantaService::release_path`] would silently drop the claims whose file
    /// the index has no row for, which are exactly the ones a departing
    /// sub-agent most needs to give up.
    pub fn release_all_claims(&mut self, agent: &str) -> usize {
        let now = self.clock.now_ms();
        let held = self.world.agents().held_by(agent, now);
        self.expiries.retain(|(a, _), _| a != agent);
        let mut released = 0usize;
        for resource in held {
            if self.world.release(agent, resource) {
                released += 1;
            }
        }
        released
    }

    /// Whether an agent may proceed on a path, and who else holds it.
    pub fn may_proceed(&mut self, agent: &str, path: &str) -> Result<Option<Conflict>> {
        self.expire_claims();
        let Some(resource) = self.entity_id_of(path) else {
            // Nothing holds a resource that does not exist.
            return Ok(None);
        };
        let now = self.clock.now_ms();
        Ok(self.world.agents().may_proceed(agent, resource, now).err())
    }

    /// The entity id for a path, without allocating one.
    fn entity_id_of(&self, path: &str) -> Option<EntityId> {
        self.index
            .direct()
            .id_of_path(path)
            .or_else(|| self.synthetic.get(path).copied())
    }

    /// The entity id for a path, allocating a stable one if the file is not
    /// indexed.
    ///
    /// **The fallback, and why it is safe.** An unindexed path has no
    /// `EntityId`, and a claim needs one to exist at all. Rather than refusing,
    /// the service mints one from the same [`EntityAllocator`] that issued the
    /// store's ids, so it can never collide with a real entity, and remembers the
    /// pairing in `synthetic` so the same path resolves to the same id for the
    /// life of the service. That matters because a claim's whole value is that
    /// two agents naming the same path name the same resource; an id derived from
    /// the string would alias on a rename, and one derived per call would never
    /// collide at all — and the second failure is the one that hides a race.
    ///
    /// The alternative, refusing the claim, was rejected because it is the unsafe
    /// direction: an agent about to write a new file is exactly the agent another
    /// agent most needs to know about, and "no id, no claim" means "no collision,
    /// ever reported". The id is flagged as `synthetic_id` in the outcome so a
    /// caller can tell the two cases apart, and `vanta_claims.path` stores the
    /// path alongside it so the pairing survives a restart.
    fn entity_for_path(&mut self, path: &str) -> (EntityId, bool) {
        if let Some(id) = self.index.direct().id_of_path(path) {
            return (id, false);
        }
        if let Some(id) = self.synthetic.get(path) {
            return (*id, true);
        }
        let id = self.ids.allocate();
        self.synthetic.insert(path.to_string(), id);
        (id, true)
    }

    // -- Rules --------------------------------------------------------------

    /// Add a rule. `false` when an identical rule was already present, which is
    /// how a config reload and a per-task overlay can both add the same rule
    /// without a violation report naming it twice.
    pub fn set_rule(&mut self, kind: RuleKind, scope: &str, detail: Option<&str>) -> bool {
        let mut rule = WorldRule::new(kind, scope);
        if let Some(detail) = detail {
            if !detail.trim().is_empty() {
                rule = rule.with_detail(detail);
            }
        }
        self.world.add_rule(rule)
    }

    /// Remove a rule. `false` when it was not there.
    pub fn remove_rule(&mut self, kind: RuleKind, scope: &str) -> bool {
        self.world.rules_mut().remove(kind, scope)
    }

    /// Every rule, in the rule set's own order.
    pub fn list_rules(&self) -> Vec<WorldRule> {
        self.world.rules().rules().to_vec()
    }

    /// The rule set, for the checks below and for a caller that wants to walk it.
    pub fn rules(&self) -> &RuleSet {
        self.world.rules()
    }

    /// Whether a scope is read-only. Fails *open* on an unknown scope, as
    /// `RuleSet::is_read_only` does: a rule system that fails closed by default
    /// makes every typo a deadlock.
    pub fn is_read_only(&self, scope: &str) -> bool {
        self.world.rules().is_read_only(scope)
    }

    /// Check one agent's write to a scope.
    pub fn check_write(&self, agent: &str, scope: &str) -> Vec<RuleViolation> {
        self.world.rules().check_write(agent, scope)
    }

    /// Check a task's footprint against a scope's file budget.
    pub fn check_footprint(&self, scope: &str, files: usize) -> Vec<RuleViolation> {
        self.world.rules().check_footprint(scope, files)
    }

    /// Decide whether `agent` may use `tool` in `scope`.
    ///
    /// Two checks, and both are advisory:
    ///
    /// 1. The rule set's `tool_permitted`, which decides from the tool's *name*.
    ///    That check misses `apply_patch` — see [`classify_tool`].
    /// 2. The profile's capabilities, against [`ToolEffect::required_capabilities`].
    ///    Skipped, and `capability_enforced` reported `false`, when the agent has
    ///    no registered profile: an unknown agent is unrestricted, the same
    ///    fail-open posture the rule set takes and for the same reason.
    pub fn check_tool(&self, agent: &str, scope: &str, tool: &str) -> ToolDecision {
        let effect = classify_tool(tool);
        let required: Vec<Capability> = effect.required_capabilities().to_vec();
        let (missing, enforced) = match self.profiles.get(agent) {
            Some(profile) => (profile.permits(effect), true),
            None => (Vec::new(), false),
        };
        let mut violations = Vec::new();
        if !self.world.rules().tool_permitted(scope, tool) {
            violations.push(RuleViolation {
                kind: RuleKind::ReadOnly,
                scope: scope.to_string(),
                agent: Some(agent.to_string()),
                detail: format!("{tool} is not permitted in this scope"),
            });
        }
        // A mutating effect is also a write, and `check_write` covers the
        // exclusive-writer allow-list and the read-only rule with the *agent*
        // named rather than the tool.
        if effect.is_mutating() {
            for violation in self.world.rules().check_write(agent, scope) {
                if !violations.contains(&violation) {
                    violations.push(violation);
                }
            }
        }
        let permitted = missing.is_empty() && violations.is_empty();
        ToolDecision {
            agent: agent.to_string(),
            scope: scope.to_string(),
            tool: tool.to_string(),
            effect,
            required_capabilities: required,
            missing_capabilities: missing,
            rule_violations: violations,
            capability_enforced: enforced,
            permitted,
        }
    }

    /// Decide a tool against the wildcard rules only.
    ///
    /// `RuleSet::applicable("*")` selects exactly the rules scoped `"*"`, so this
    /// is *not* "check every scope" — it is the global policy, which is the thing
    /// a call with no scope in hand can actually ask about.
    pub fn check_tool_wildcard(&self, agent: &str, tool: &str) -> ToolDecision {
        self.check_tool(agent, "*", tool)
    }

    // -- Events -------------------------------------------------------------

    /// The most recent `count` events, oldest first.
    pub fn recent_events(&self, count: usize) -> Vec<WorldEvent> {
        self.world.log().tail(count).into_iter().cloned().collect()
    }

    /// A histogram of event names, for a status readout.
    pub fn event_histogram(&self) -> BTreeMap<&'static str, usize> {
        self.world.log().histogram()
    }

    /// The log's monotonic sequence, which advances even for events the ring has
    /// already dropped — so a consumer can tell "nothing happened" from "this
    /// aged out".
    pub fn event_sequence(&self) -> u64 {
        self.world.log().sequence()
    }

    /// How many events the ring has dropped. Non-zero means the persisted tail
    /// is incomplete, and a reader must be told rather than left to assume.
    pub fn events_dropped(&self) -> u64 {
        self.world.log().dropped()
    }

    /// Record a change classification.
    ///
    /// Routed through `VantaWorld::commit` because that is the only door onto the
    /// world's event log: `VantaWorld` exposes `log()` as `&EventLog` and has no
    /// `log_mut`, so an event cannot be pushed without going through one of the
    /// world's own recording methods. The cost is that a `Classified` event
    /// arrives with a `Committed` event for the same revision, which is honest —
    /// a classification is only ever made about a batch that was committed.
    pub fn record_classified(&mut self, revision: Revision, path: &str, class: ChangeClass) {
        let record = ChangeRecord {
            revision,
            path: path.to_string(),
            file: self.index.direct().id_of_path(path),
            class,
            symbols: Vec::new(),
        };
        self.world.commit(revision, &[record], &[]);
    }

    /// Record that a context was served from cache, and by which tier.
    pub fn record_reuse(&mut self, query: &str, by: Acceptance) {
        self.world.record_reuse(query, by);
    }

    /// Record that a context had to be recompiled, naming the reason the world
    /// computed — which includes which domains moved.
    pub fn record_invalidation(&mut self, query: &str, validity: &Validity) {
        let freshness = self.world.freshness_of(validity);
        self.world.record_invalidation(query, &freshness);
    }

    /// Whether a cached package would be reused right now.
    pub fn would_reuse(&self, validity: &Validity) -> bool {
        self.world.would_reuse(validity)
    }

    // -- Commits ------------------------------------------------------------

    /// Commit a change set: advance the revision, the epochs, the query engine's
    /// invalidations and the world's event log, in that order.
    ///
    /// The order is the design. The engine first, because a revision the engine
    /// has not adopted does not exist; the query engine second, so a cached
    /// context about a changed entity is evicted before anyone is handed the new
    /// revision; the world last, because its events describe what the other two
    /// have already done.
    ///
    /// `changeset.base_revision` must equal [`VantaService::revision`]. A
    /// mismatch is a `VantaError::RevisionUnavailable` surfaced as an error, not a
    /// silent rebase, because a batch built against a state that never existed
    /// would compute its impact against the wrong graph.
    pub fn commit_batch(&mut self, changeset: &ChangeSet) -> Result<CommitOutcome> {
        let classification = classify_batch(changeset);
        let mut ids: BTreeMap<String, EntityId> = BTreeMap::new();
        for file in &changeset.files {
            let id = match self.index.direct().id_of_path(&file.path) {
                Some(id) => id,
                None => self.ids.allocate(),
            };
            ids.insert(file.path.clone(), id);
        }
        let transaction = self.engine.build(changeset, &classification, &ids);
        let revision = self
            .engine
            .commit(&transaction)
            .map_err(anyhow::Error::from)
            .context("committing the delta transaction")?;

        let files: Vec<EntityId> = transaction.impact.files.iter().copied().collect();
        let report = self.query.on_commit(revision, self.engine.epochs(), &files);
        let epochs_moved: Vec<String> = transaction
            .affected_domains()
            .iter()
            .map(|d| d.as_str().to_string())
            .collect();
        // The engine's history is the record of what moved; the batch's own
        // revision selects just this commit's rows out of it.
        let changed: Vec<ChangeRecord> = self
            .engine
            .history()
            .iter()
            .filter(|record| record.revision == revision)
            .cloned()
            .collect();
        let before = self.world.log().len();
        self.world.commit(revision, &changed, &files);
        Ok(CommitOutcome {
            revision,
            files,
            epochs_moved,
            invalidated: report.invalidated,
            invalidation_overflow: report.overflow,
            world_events: self.world.log().len() - before,
        })
    }

    // -- Indexing -----------------------------------------------------------

    /// Parse one file and write its rows to the store.
    ///
    /// Does not advance the revision. A revision means "a set of changes a reader
    /// can be told about", and writing rows is not that: the harness decides when
    /// a burst of edits is one batch, and that decision belongs to
    /// [`VantaService::commit_batch`].
    ///
    /// Note the cost. `Index::apply` re-derives every index from the store after
    /// writing, so indexing N files one at a time costs N repository-wide
    /// rebuilds. [`VantaService::index_sources`] builds one batch for the whole
    /// set and is the path to use for a cold index.
    pub fn index_source(&mut self, path: &str, content: &str) -> Result<IndexedFile> {
        let items = vec![(path.to_string(), content.to_string())];
        self.index_sources(&items)?
            .pop()
            .ok_or_else(|| anyhow::anyhow!("indexing {path} produced no result"))
    }

    /// Parse several files and write them in one batch.
    ///
    /// The efficient path: one store write, one index re-derivation, one
    /// revision's worth of ids. `items` is `(repository-relative path, content)`.
    pub fn index_sources(&mut self, items: &[(String, String)]) -> Result<Vec<IndexedFile>> {
        if items.is_empty() {
            return Ok(Vec::new());
        }
        if self.parser.is_none() {
            anyhow::bail!("vanta: no parser available; the bundled grammars did not verify");
        }
        let revision = self.revision();
        let mut batch = StoreBatch {
            revision,
            committed_ms: self.clock.now_ms(),
            ..Default::default()
        };
        let mut results = Vec::with_capacity(items.len());
        // File and symbol ids assigned inside this batch, so an in-batch
        // reference resolves without a round trip through the not-yet-written
        // index.
        let mut batch_files: BTreeMap<String, EntityId> = BTreeMap::new();
        let mut batch_symbols: BTreeMap<String, EntityId> = BTreeMap::new();

        for (path, content) in items {
            let unit = self.parse_unit(path, content)?;
            let file_id = self.file_id_for(path, &mut batch_files);
            let mut file = FileEntity::new(file_id, path.clone(), unit.language.clone());
            file.size = content.len() as u64;
            file.fingerprint = narrow_file_fingerprint(&unit.fingerprint);
            batch.files.push(file);

            for symbol in &unit.symbols {
                let symbol_id = self.symbol_id_for(file_id, &symbol.qualified_name);
                batch_symbols.insert(symbol.qualified_name.clone(), symbol_id);
                let mut entity = SymbolEntity::new(
                    symbol_id,
                    file_id,
                    symbol.name.clone(),
                    symbol.kind,
                    symbol.start_line,
                    symbol.end_line,
                );
                entity.qualified_name = symbol.qualified_name.clone();
                entity.fingerprint = narrow_symbol_fingerprint(&symbol.fingerprint());
                if let Some(container) = &symbol.container {
                    if let Some(id) = batch_symbols.get(container).copied() {
                        entity.container = Some(id);
                    }
                }
                batch.symbols.push(entity);
            }

            let mut edges = 0usize;
            let mut unresolved = 0usize;
            // Nothing this batch retracts: `index_sources` only ever upserts, so
            // the set is empty by construction rather than merely unexamined.
            let no_retractions: HashSet<u64> = HashSet::new();
            for reference in &unit.references {
                let target =
                    self.resolve_reference(&unit, reference, &batch_symbols, &no_retractions);
                let enclosing = unit
                    .symbol_at(reference.line)
                    .and_then(|s| batch_symbols.get(&s.qualified_name).copied());
                let (Some(target), Some(source)) = (target, enclosing) else {
                    unresolved += 1;
                    continue;
                };
                if target == source {
                    // A self-edge is containment, and an edge saying "this calls
                    // itself" is telling a reader something false.
                    continue;
                }
                batch.edges.push(vanta_core::Edge::new(
                    source,
                    target,
                    channel_for(reference.kind),
                    reference.evidence.clone(),
                    revision,
                ));
                edges += 1;
            }

            results.push(IndexedFile {
                path: path.clone(),
                file: file_id,
                language: unit.language.clone(),
                symbols: unit.symbols.len(),
                edges,
                unresolved,
                // An upserting batch retracts nothing by construction, and saying
                // so here keeps the two entry points on one record type.
                retracted: 0,
            });
        }

        self.index
            .apply(&batch)
            .map_err(vanta_store_error)
            .context("writing the index batch")?;
        self.adopt_batch_metadata(&batch);
        self.query.reset();
        Ok(results)
    }

    /// Re-index exactly one file, retracting what it no longer declares.
    ///
    /// The incremental counterpart to [`VantaService::index_sources`], and the
    /// answer to "a file changed, so update its slice rather than rebuild the
    /// graph". It is deliberately a *separate* entry point from
    /// `index_sources` rather than a flag on it, because the two answer different
    /// questions and only one of them can answer correctly:
    ///
    /// * `index_sources` upserts. Given a file that lost a declaration it leaves
    ///   the old row behind, so the name index keeps resolving a symbol that no
    ///   longer exists and every frontier keeps reaching through it.
    /// * `reindex_source` retracts. It asks the store for the difference
    ///   ([`vanta_index::Store::reindex_scope`]) and writes the retirement and the
    ///   new rows in **one** [`StoreBatch`], so there is no moment in which the
    ///   file is half re-indexed and a reader could be handed a graph with a
    ///   dangling edge.
    ///
    /// What is rewritten, and nothing else:
    ///
    /// * the file row and the symbols it declares now, at their existing ids;
    /// * the declarations it used to make and does not make any more;
    /// * every edge with one of its symbols at the **source** end — those are the
    ///   ones the new parse re-derives, and an out-edge it no longer produces has
    ///   to be deleted or it survives forever;
    /// * every edge with a **retracted** symbol at the target end, including
    ///   edges owned by other files. Those are stale precisely because the
    ///   declaration is leaving, and nothing else will ever remove them.
    ///
    /// An edge *into* a kept declaration from another file is left alone: it is
    /// still a true statement about a file that did not change.
    ///
    /// No revision is committed here — same contract as `index_sources`. The
    /// caller decides when a burst of edits is one batch; [`ingest`] commits one
    /// `ChangeSet` per incremental update.
    ///
    /// The parse happens under whatever lock the caller holds, and the store
    /// write is a single transaction, so the lock is held for one file rather
    /// than for a repository. That is what keeps a UI poll interleaving.
    pub fn reindex_source(&mut self, path: &str, content: &str) -> Result<IndexedFile> {
        if self.parser.is_none() {
            anyhow::bail!("vanta: no parser available; the bundled grammars did not verify");
        }
        let revision = self.revision();
        let unit = self.parse_unit(path, content)?;

        let mut batch_files: BTreeMap<String, EntityId> = BTreeMap::new();
        let mut batch_symbols: BTreeMap<String, EntityId> = BTreeMap::new();
        let file_id = self.file_id_for(path, &mut batch_files);

        let mut file = FileEntity::new(file_id, path.to_string(), unit.language.clone());
        file.size = content.len() as u64;
        file.fingerprint = narrow_file_fingerprint(&unit.fingerprint);

        let mut symbols = Vec::with_capacity(unit.symbols.len());
        for symbol in &unit.symbols {
            let symbol_id = self.symbol_id_for(file_id, &symbol.qualified_name);
            batch_symbols.insert(symbol.qualified_name.clone(), symbol_id);
            let mut entity = SymbolEntity::new(
                symbol_id,
                file_id,
                symbol.name.clone(),
                symbol.kind,
                symbol.start_line,
                symbol.end_line,
            );
            entity.qualified_name = symbol.qualified_name.clone();
            entity.fingerprint = narrow_symbol_fingerprint(&symbol.fingerprint());
            if let Some(container) = &symbol.container {
                if let Some(id) = batch_symbols.get(container).copied() {
                    entity.container = Some(id);
                }
            }
            symbols.push(entity);
        }

        let keep: Vec<EntityId> = symbols.iter().map(|s| s.id).collect();
        // Read before anything is written: the scope is a fact about the rows as
        // they are *now*, and a batch that has already been applied cannot answer
        // it.
        let scope = self
            .index
            .store()
            .reindex_scope(path, &keep)
            .map_err(vanta_store_error)
            .context("reading what this file's re-index has to retire")?;

        let mut edges = 0usize;
        let mut unresolved = 0usize;
        let mut new_edges = Vec::new();
        // Resolution happens against the index as it is *now*, which still holds
        // the declarations this batch is about to retire. They are excluded by id
        // for exactly that reason — see `resolve_reference`.
        let retracted: HashSet<u64> = scope.symbols.iter().map(|id| id.raw()).collect();
        for reference in &unit.references {
            let target = self.resolve_reference(&unit, reference, &batch_symbols, &retracted);
            let enclosing = unit
                .symbol_at(reference.line)
                .and_then(|s| batch_symbols.get(&s.qualified_name).copied());
            let (Some(target), Some(source)) = (target, enclosing) else {
                unresolved += 1;
                continue;
            };
            if target == source {
                // A self-edge is containment, and an edge saying "this calls
                // itself" is telling a reader something false.
                continue;
            }
            new_edges.push(vanta_core::Edge::new(
                source,
                target,
                channel_for(reference.kind),
                reference.evidence.clone(),
                revision,
            ));
            edges += 1;
        }

        let batch = StoreBatch {
            files: vec![file],
            symbols,
            edges: new_edges,
            removed_edges: scope.edges,
            removed_symbols: scope.symbols.clone(),
            revision,
            committed_ms: self.clock.now_ms(),
            ..Default::default()
        };
        self.index
            .apply(&batch)
            .map_err(vanta_store_error)
            .context("writing the incremental index batch")?;
        self.adopt_batch_metadata(&batch);

        // Memoised packages that named a retracted declaration are the same stale
        // answer a fresh query would no longer produce. Evicted by the ids the
        // store actually retired, not by the ones the mirror used to hold.
        for symbol in &scope.symbols {
            self.query.invalidate_entity(*symbol);
        }
        self.query.invalidate_entity(file_id);
        // The per-entity path is an optimization; a reset is the correctness
        // backstop. The memo is a cache, not a record, so dropping it on a
        // mutation is cheap compared with serving a package that names a row the
        // store just retired.
        self.query.reset();

        Ok(IndexedFile {
            path: path.to_string(),
            file: file_id,
            language: unit.language.clone(),
            symbols: unit.symbols.len(),
            edges,
            unresolved,
            retracted: scope.symbols.len(),
        })
    }

    /// Remove a file from the index, completely.
    ///
    /// Four things go, and the list is the whole of what "a file was deleted"
    /// means for a reader:
    ///
    /// 1. **Its rows.** `vanta_symbols.file` is declared
    ///    `REFERENCES vanta_files(id) ON DELETE CASCADE`, so the symbols go with
    ///    the file row.
    /// 2. **Its edges, in both directions.** `vanta_edges` has no foreign key, so
    ///    nothing cascades them. [`vanta_index::Store::removal_scope`] names every
    ///    edge with one of the file's symbols at either end and they go into the
    ///    same batch as `removed_edges`, which retires them in the table *and* in
    ///    the influence matrix. Leaving the in-edges behind is the half that
    ///    matters: those are the ones a "who depends on this" walk reads, so it
    ///    terminates at a symbol the store no longer holds and reports a
    ///    dependency on a file that is not there.
    /// 3. **The service's own mirrors** — `meta`, `by_qualified`, `synthetic` —
    ///    which exist so `build_context` can name a symbol without re-reading
    ///    every row, and which would otherwise keep naming deleted ones.
    /// 4. **Everything derived from them**: every memoised `ContextPackage` that
    ///    depended on the file or on any of its symbols is evicted, and the
    ///    project's whole-graph snapshot is dropped. A cached package naming a
    ///    deleted file is the same stale answer a fresh query would no longer
    ///    produce.
    ///
    /// `false` for a path the index never had, which is the ordinary outcome of a
    /// watcher event for a file that was never indexed — not an error.
    ///
    /// This is a whole-file removal. A *symbol* deleted from a file that still
    /// exists is a different question and is not answered here; see the module
    /// docs in [`crate::vanta`].
    pub fn remove_path(&mut self, path: &str) -> Result<bool> {
        let Some(file_id) = self.index.direct().id_of_path(path) else {
            return Ok(false);
        };
        let scope = self
            .index
            .store()
            .removal_scope(path)
            .map_err(vanta_store_error)
            .context("reading what a file's removal takes with it")?;
        let batch = StoreBatch {
            removed_edges: scope.edges,
            removed_symbols: scope.symbols.clone(),
            removed_files: vec![path.to_string()],
            revision: self.revision(),
            committed_ms: self.clock.now_ms(),
            ..Default::default()
        };
        self.index
            .apply(&batch)
            .map_err(vanta_store_error)
            .context("removing the file")?;
        let removed: Vec<u64> = self
            .meta
            .iter()
            .filter(|(_, meta)| meta.file == file_id)
            .map(|(id, _)| *id)
            .collect();
        for id in removed {
            self.meta.remove(&id);
        }
        self.by_qualified
            .retain(|(file, _), _| *file != file_id.raw());
        self.synthetic.remove(path);
        // The store's answer rather than the mirror's: the memo dependency graph is
        // keyed by entity, so evicting by the ids the store actually retired is
        // what guarantees no cached package still names one of them.
        for symbol in &scope.symbols {
            self.query.invalidate_entity(*symbol);
        }
        self.query.invalidate_entity(file_id);
        self.query.reset();
        if let Some(root) = self.root.as_deref() {
            super::graph::invalidate(&root.to_string_lossy());
        }
        Ok(true)
    }

    /// Re-derive every index and metadata mirror from the store.
    pub fn rebuild(&mut self) -> Result<()> {
        // One read: the rows `rebuild` loaded are exactly the rows `adopt` needs.
        let rows = self.index.rebuild_with_rows().map_err(vanta_store_error)?;
        self.adopt_store_rows(&rows);
        Ok(())
    }

    fn parse_unit(&mut self, path: &str, content: &str) -> Result<IrUnit> {
        let parser = self
            .parser
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("vanta: no parser available"))?;
        parser
            .parse_file(Path::new(path), content)
            .map_err(|e| anyhow::anyhow!("parsing {path}: {e}"))
    }

    /// The id for a file, allocating one if it is new.
    fn file_id_for(
        &mut self,
        path: &str,
        batch_files: &mut BTreeMap<String, EntityId>,
    ) -> EntityId {
        if let Some(id) = batch_files.get(path).copied() {
            return id;
        }
        let id = match self.index.direct().id_of_path(path) {
            Some(id) => id,
            None => self.ids.allocate(),
        };
        batch_files.insert(path.to_string(), id);
        id
    }

    /// The id for a symbol in a file, reusing it when the name is already known.
    ///
    /// Keyed on `(file, qualified name)`, which is what makes re-indexing a file
    /// a re-parse rather than a delete plus a create. A rename of the *file* keeps
    /// the file id and every symbol id; a rename of the *symbol* allocates a new
    /// one, because the qualified name is the resolution key and it moved.
    fn symbol_id_for(&mut self, file: EntityId, qualified_name: &str) -> EntityId {
        let key = (file.raw(), qualified_name.to_string());
        if let Some(id) = self.by_qualified.get(&key) {
            return EntityId::from_raw(*id);
        }
        let id = self.ids.allocate();
        self.by_qualified.insert(key, id.raw());
        id
    }

    /// Resolve a reference to a declaration, in this file first.
    ///
    /// A cross-file resolution is a name lookup in the direct index, which is
    /// exact-or-nothing: the index reports an unresolved name as unresolved rather
    /// than guessing, because in that index a wrong answer is a wrong answer and
    /// not a missed optimisation. So a reference that does not resolve produces no
    /// edge, and is counted in `IndexedFile::unresolved`.
    ///
    /// ## Why a path is retried by its last segment
    ///
    /// Exact matching alone resolves almost nothing across files, and it fails in a
    /// way that is invisible rather than wrong. A Rust call site reads
    /// `crate::auth::verify_token(…)`, so the reference's name is the whole path.
    /// The declaration it names is indexed as `verify_token`, because
    /// `qualified_name` is `container.name` and a module is not a container — a
    /// module is a *file*. So the qualified lookup misses, the bare lookup misses
    /// (the key is the whole path), and no edge is written.
    ///
    /// That single mismatch is why a large repository produced a graph of a few dozen
    /// edges: the extractors were working, the resolution was not, and every miss is
    /// counted in `unresolved` where nothing surfaces it.
    ///
    /// So a path is retried segment by segment from the left. This is still
    /// exact-or-nothing — each attempt is a real index lookup, never a prefix or a
    /// fuzzy match — and the first candidate wins, so a fully-qualified reference
    /// still resolves to the declaration it actually names rather than to a
    /// same-named one elsewhere.
    ///
    /// **`retracted` is not an optimisation, it is the whole reason this takes an
    /// argument.** A re-index resolves against an index that still holds the
    /// declarations this file is *about to drop* — they are retracted in the same
    /// batch, after the resolution has already happened. So a file that deleted a
    /// helper it used to call would resolve that helper, and the batch would then
    /// write a new edge to a symbol it had just deleted, in the same transaction,
    /// after the deletion. That is precisely the dangling edge `vanta_edges` has
    /// no foreign key to prevent, reintroduced through the back door.
    fn resolve_reference(
        &self,
        unit: &IrUnit,
        reference: &vanta_parser::ir::IrReference,
        batch_symbols: &BTreeMap<String, EntityId>,
        retracted: &HashSet<u64>,
    ) -> Option<EntityId> {
        if let Some(target) = unit.resolve(reference) {
            if let Some(id) = batch_symbols.get(&target.qualified_name) {
                return Some(*id);
            }
        }

        // The current batch is not in the store yet, so a reference to a file
        // written earlier in this batch must be looked up here too. Without
        // this, a cross-file call only resolves on a second ingest pass.
        if let Some(id) = batch_symbols.get(&reference.name) {
            return Some(*id);
        }

        // The whole name first: it is the precise answer whenever the extractor
        // recorded a name that matches an indexed declaration exactly.
        if let Some(hit) = self.lookup(&reference.name, retracted) {
            return Some(hit);
        }
        // Then each suffix of a path expression, shortest-last, so `a::b::c`
        // tries `b::c` before `c` and the most specific interpretation wins.
        for suffix in path_suffixes(&reference.name) {
            if let Some(id) = batch_symbols.get(suffix) {
                return Some(*id);
            }
            if let Some(hit) = self.lookup(suffix, retracted) {
                return Some(hit);
            }
        }
        None
    }

    /// One exact lookup in the direct index, skipping anything already retracted.
    fn lookup(&self, name: &str, retracted: &HashSet<u64>) -> Option<EntityId> {
        if name.is_empty() {
            return None;
        }
        // `candidates` prefers a qualified hit and falls back to the bare index,
        // so `Server.serve` never picks up `Client.serve`.
        self.index
            .direct()
            .candidates(name)
            .into_iter()
            .find(|hit| !retracted.contains(&hit.symbol.raw()))
            .map(|hit| hit.symbol)
    }

    /// Fold a written batch into the derived metadata mirrors.
    ///
    /// Mirrors the store in both directions. A retraction is a row leaving, and a
    /// mirror that only ever grows is a mirror that keeps naming declarations the
    /// store no longer holds — `build_context` would keep attributing an answer
    /// to a file, and the next re-index would allocate a *new* id for a name the
    /// mirror still believes it owns.
    /// Fold a written batch into the derived metadata mirrors.
    ///
    /// Mirrors the store in both directions. A retraction is a row leaving, and a
    /// mirror that only ever grows is a mirror that keeps naming declarations the
    /// store no longer holds — `build_context` would keep attributing an answer
    /// to a file, and the next re-index would mint a *second* id for a
    /// `(file, name)` pair the mirror still believes it owns.
    fn adopt_batch_metadata(&mut self, batch: &StoreBatch) {
        for file in &batch.files {
            // The index now knows this path, so the synthesised pairing is dead.
            self.synthetic.remove(&file.path);
        }
        if !batch.removed_symbols.is_empty() {
            // One pass over the mirror rather than one per retracted symbol: a file
            // that loses forty declarations must not cost forty scans of the whole
            // map.
            let retracted: HashSet<u64> = batch.removed_symbols.iter().map(|s| s.raw()).collect();
            self.meta.retain(|id, _| !retracted.contains(id));
            self.by_qualified.retain(|_, id| !retracted.contains(id));
        }
        for symbol in &batch.symbols {
            self.meta.insert(
                symbol.id.raw(),
                SymbolMeta {
                    file: symbol.file,
                    name: symbol.name.clone(),
                    qualified_name: symbol.qualified_name.clone(),
                    kind: symbol.kind,
                    start_line: symbol.start_line,
                    end_line: symbol.end_line,
                    fingerprint: symbol.fingerprint,
                },
            );
            self.by_qualified.insert(
                (symbol.file.raw(), symbol.qualified_name.clone()),
                symbol.id.raw(),
            );
        }
    }

    // -- Context ------------------------------------------------------------

    /// Build a bounded `ContextPackage` for a request.
    ///
    /// **There is no planner and no retrieval here.** The candidates come from
    /// `Index::direct().candidates(name)`, which is an exact-or-bare name
    /// lookup; the service does not decide which symbols matter, does not rank
    /// beyond the compiler's own `MatchKind` ordering, and cannot do semantic
    /// search — `MatchKind::Semantic` is in the vocabulary and nothing here
    /// produces it. A caller that wants "the code responsible for X" still has to
    /// resolve X to a name first. What this method *does* do is everything after
    /// gathering: deduplicate, rank, bound, split relationships at the confidence
    /// floor, fold the live world in, and hand back a package that knows which
    /// revision it was compiled against.
    ///
    /// The package is sealed by `VantaWorld::seal`, so its `active_agents`,
    /// `active_claims` and `rules` describe the instant it was handed over rather
    /// than the instant it was compiled, and its `revision` is the world's current
    /// one.
    pub fn build_context(&mut self, request: &ContextRequest) -> Result<ContextPackage> {
        let key = request.memo_key();
        if request.memoize && !key.is_empty() {
            if let Some(cached) = self.take_cached(&key) {
                let validity = self.query.memo().validity_of(&key);
                if let Some(validity) = validity {
                    let freshness = self.world.freshness_of(&validity);
                    if let Some(by) = freshness.acceptance() {
                        self.world.record_reuse(&request.query, by);
                        return Ok(cached);
                    }
                    self.world.record_invalidation(&request.query, &freshness);
                }
            }
        }

        let revision = self.revision();
        let candidates = self.gather_candidates(request);
        let files = self.gather_files(&candidates, request);
        let relationships = self.gather_relationships(&candidates, request);
        let compiled = compile::compile(
            &request.query,
            candidates,
            files,
            relationships,
            &request.to_input(revision),
        )
        .map_err(anyhow::Error::from)
        .context("compiling the context package")?;

        // Sealed at this service's clock, so a claim it considers live appears in
        // the package and one it considers stale does not. `VantaWorld::seal`
        // (the no-TTL variant) would drop every claim carrying an expiry.
        let mut package = self.world.seal_at(compiled, self.clock.now_ms());
        // `seal` adds agents, claims, rules and changes, so the compiler's
        // estimate is stale by the time it returns.
        package.trace.approx_tokens = compile::approx_tokens(&package);

        if request.memoize {
            self.store_cached(&key, &package);
        }
        Ok(package)
    }

    /// Build a package and render it, which is what a caller injecting context
    /// into a prompt actually wants.
    pub fn render_context(
        &mut self,
        request: &ContextRequest,
        budget: super::context::RenderBudget,
    ) -> Result<super::context::RenderedPackage> {
        let package = self.build_context(request)?;
        Ok(super::context::render_package_bounded(&package, budget))
    }

    /// The candidates the index has for a request's name.
    ///
    /// `filter_map` over the metadata mirror rather than `map`: a `NameHit` with
    /// no `SymbolMeta` means the index resolved a name the service has no row
    /// for, which can only happen if the mirror and the store have diverged.
    /// Returning a candidate built from nothing would be a package naming a
    /// symbol with an empty qualified name, so it is skipped and the
    /// divergence shows up as a missing match instead.
    fn gather_candidates(&self, request: &ContextRequest) -> Vec<Candidate> {
        let Some(name) = request.name.as_deref().filter(|n| !n.trim().is_empty()) else {
            return Vec::new();
        };
        self.index
            .direct()
            .candidates(name)
            .into_iter()
            .filter_map(|hit| {
                let meta = self.meta.get(&hit.symbol.raw())?;
                let qualified_match = meta.qualified_name == name;
                Some(Candidate {
                    symbol: hit.symbol,
                    name: meta.name.clone(),
                    qualified_name: meta.qualified_name.clone(),
                    kind: hit.kind,
                    file: hit.file,
                    start_line: meta.start_line,
                    end_line: meta.end_line,
                    // A qualified hit is an exact resolution; a bare one is a name
                    // match. The compiler ranks the two differently and the
                    // renderer labels them, and both need this to be honest.
                    match_kind: if qualified_match {
                        MatchKind::Exact
                    } else {
                        MatchKind::Lexical
                    },
                    via: None,
                })
            })
            .collect()
    }

    /// A file candidate per distinct file a candidate lives in.
    ///
    /// Span-only by default: `content` is read from disk when the request asked
    /// for it and a project root is known, and the compiler decides how many
    /// files keep their content.
    fn gather_files(
        &self,
        candidates: &[Candidate],
        request: &ContextRequest,
    ) -> Vec<FileCandidate> {
        let mut by_file: BTreeMap<u64, FileCandidate> = BTreeMap::new();
        for candidate in candidates {
            let path = self
                .index
                .direct()
                .path_of_id(candidate.file)
                .unwrap_or_default()
                .to_string();
            let entry = by_file
                .entry(candidate.file.raw())
                .or_insert_with(|| FileCandidate {
                    file: candidate.file,
                    path: path.clone(),
                    start_line: candidate.start_line,
                    end_line: candidate.end_line,
                    content: if request.include_content {
                        self.read_source(&path, request.content_lines)
                    } else {
                        None
                    },
                    matches: 0,
                });
            entry.matches += 1;
            entry.start_line = entry.start_line.min(candidate.start_line);
            entry.end_line = entry.end_line.max(candidate.end_line);
        }
        by_file.into_values().collect()
    }

    /// Up to `depth` hops of edges out of the candidates, on every channel.
    ///
    /// `edges_from` respects propagation direction, so a `Callers` edge stored
    /// callee?caller reads back as (caller, callee) and the relationship reads
    /// the right way round in the prompt.
    fn gather_relationships(
        &self,
        candidates: &[Candidate],
        request: &ContextRequest,
    ) -> Vec<vanta_core::Edge> {
        let floor = request
            .floor
            .unwrap_or(vanta_core::DEFAULT_CONFIDENCE_FLOOR);
        // Below a quarter of the floor there is no evidence at all — the edge is
        // a name coincidence with a dynamic dispatch on top — and `compile`
        // would carry it as a caveat, which is a slot in a prompt an agent is
        // supposed to spend on something it can act on.
        let keep_below = floor * 0.25;
        let depth = request.depth.unwrap_or(1).max(1);
        let mut seen: BTreeSet<(EntityId, EntityId, Channel)> = BTreeSet::new();
        let mut out: Vec<vanta_core::Edge> = Vec::new();
        let mut frontier: Vec<EntityId> = candidates.iter().map(|c| c.symbol).collect();
        let mut visited: BTreeSet<EntityId> = frontier.iter().copied().collect();

        for _ in 0..depth {
            let mut next: Vec<EntityId> = Vec::new();
            for symbol in &frontier {
                for channel in Channel::ALL {
                    for (source, target, channel) in
                        self.index.influence().edges_from(*symbol, channel)
                    {
                        if source == target || !seen.insert((source, target, channel)) {
                            continue;
                        }
                        let detail = self.index.influence().detail(source, target, channel);
                        let evidence = detail
                            .map(|d| d.evidence.clone())
                            .unwrap_or(vanta_core::Evidence::ResolvedSymbol { symbol: target });
                        let mut edge = vanta_core::Edge::new(
                            source,
                            target,
                            channel,
                            evidence,
                            self.revision(),
                        );
                        if let Some(detail) = detail {
                            edge.confidence = detail.confidence;
                        }
                        if edge.confidence < keep_below {
                            continue;
                        }
                        if visited.insert(target) {
                            next.push(target);
                        }
                        out.push(edge);
                    }
                }
            }
            if next.is_empty() {
                break;
            }
            frontier = next;
        }
        out
    }

    /// Read up to `lines` lines of a repository-relative path.
    fn read_source(&self, path: &str, lines: u32) -> Option<String> {
        if path.is_empty() {
            return None;
        }
        let root = self.root.as_ref()?;
        let content = std::fs::read_to_string(root.join(path)).ok()?;
        Some(
            content
                .lines()
                .take(lines.max(1) as usize)
                .collect::<Vec<_>>()
                .join("\n"),
        )
    }

    /// Take a memoised package out of the query engine, if there is one.
    fn take_cached(&mut self, key: &str) -> Option<ContextPackage> {
        self.query.memo_mut().get(key).ok().cloned()
    }

    /// Put a package in the memo, with its validity, and register the
    /// dependencies a later commit has to re-validate.
    fn store_cached(&mut self, key: &str, package: &ContextPackage) {
        if key.is_empty() {
            // An empty query is a legitimate request, but an empty memo key is
            // not a storable one. The package is still correct, it just will not
            // be reused.
            return;
        }
        let validity = self.world.validity_for(package);
        self.result_seq = self.result_seq.saturating_add(1);
        let result = self.result_seq;
        if let Err(e) = self.query.memo_mut().insert(key, package.clone(), validity) {
            tracing::debug!("vanta: not memoizing context: {e}");
            return;
        }
        let mut deps = DepSet::new();
        deps.record_all(package.matches.iter().map(|m| m.symbol));
        deps.record_all(package.matches.iter().map(|m| m.file));
        deps.record_all(package.files.iter().map(|f| f.file));
        deps.record_all(
            package
                .relationships
                .confirmed
                .iter()
                .chain(package.relationships.caveats.iter())
                .flat_map(|e| [e.source, e.target]),
        );
        self.query.register(result, deps);
    }

    // -- Persistence --------------------------------------------------------

    /// Write the world — agents, tasks, claims, rules and the event log — to a
    /// project database. Returns the number of rows written.
    ///
    /// Not one transaction, and that is a considered omission. A claim and a rule
    /// that disagree about a file is recoverable — a coordinator sees the claim
    /// and the rule and resolves it — whereas a half-applied save that holds the
    /// project's write lock through a rollback is not. The event log goes last,
    /// so a crash mid-save leaves a *shorter* log rather than a log describing an
    /// event that never happened; `seq` is monotonic, so a gap is legible as a
    /// gap.
    pub fn save_world(&self, conn: &Connection) -> Result<usize> {
        super::schema::ensure_vanta_tables(conn)?;
        let now = self.clock.now_ms();
        let mut rows = 0usize;

        for agent in self.world.agents().agents() {
            let profile = self.profiles.get(&agent.id);
            let lifecycle = self
                .lifecycles
                .get(&agent.id)
                .copied()
                .unwrap_or_else(|| HarnessLifecycle::from_agent_status(agent.status));
            let capabilities: Vec<&str> = profile
                .map(|p| p.capabilities.iter().map(|c| c.as_str()).collect())
                .unwrap_or_default();
            rows += conn.execute(
                "INSERT INTO vanta_agents (agent_id, role, lifecycle, capabilities, limits_json, \
                 profile_json, working_dir, registered_ms, last_seen_ms) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9) \
                 ON CONFLICT(agent_id) DO UPDATE SET role = ?2, lifecycle = ?3, \
                 capabilities = ?4, limits_json = ?5, profile_json = ?6, working_dir = ?7, \
                 last_seen_ms = ?9",
                params![
                    agent.id,
                    agent.role,
                    lifecycle.as_str(),
                    serde_json::to_string(&capabilities)?,
                    profile.and_then(|p| serde_json::to_string(&p.limits).ok()),
                    profile.and_then(|p| serde_json::to_string(p).ok()),
                    profile.map(|p| p.working_dir.as_str()).unwrap_or(""),
                    agent.last_seen_ms as i64,
                    agent.last_seen_ms as i64,
                ],
            )?;
        }

        for task in self.world.agents().tasks() {
            rows += conn.execute(
                "INSERT INTO vanta_tasks (task_id, summary, assignee, state, created_ms, updated_ms) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?5) \
                 ON CONFLICT(task_id) DO UPDATE SET summary = ?2, assignee = ?3, state = ?4, \
                 updated_ms = ?5",
                params![
                    task.id as i64,
                    task.summary,
                    task.assignee,
                    task.state.as_str(),
                    now as i64,
                ],
            )?;
        }

        // Replace rather than upsert: a claim released since the last save must
        // *disappear* from the table, and an upsert would leave it there
        // forever. Same for rules removed between saves.
        conn.execute("DELETE FROM vanta_claims", [])?;
        for claim in self.world.agents().all_claims() {
            let path = self
                .index
                .direct()
                .path_of_id(claim.resource)
                .map(|p| p.to_string())
                .or_else(|| {
                    self.synthetic
                        .iter()
                        .find(|(_, id)| **id == claim.resource)
                        .map(|(path, _)| path.clone())
                });
            // Stored as a TTL *offset* from acquisition rather than as a raw
            // monotonic reading, so a restart — which resets the monotonic clock
            // to zero — can restore the remaining time instead of comparing a
            // number from a previous process against a number from this one.
            let remaining_ms = self
                .expiries
                .get(&(claim.agent.clone(), claim.resource))
                .map(|expiry| expiry.saturating_sub(now));
            rows += conn.execute(
                "INSERT INTO vanta_claims (agent, resource, path, reason, acquired_ms, expires_ms) \
                 VALUES (?1, ?2, ?3, NULL, ?4, ?5)",
                params![
                    claim.agent,
                    claim.resource.raw() as i64,
                    path,
                    claim.acquired_ms as i64,
                    remaining_ms.map(|ms| (claim.acquired_ms + ms) as i64),
                ],
            )?;
        }

        conn.execute("DELETE FROM vanta_rules", [])?;
        for rule in self.world.rules().rules() {
            rows += conn.execute(
                "INSERT INTO vanta_rules (kind, scope, detail, created_ms) VALUES (?1, ?2, ?3, ?4)",
                params![
                    rule_kind_label(rule.kind),
                    rule.scope,
                    rule.detail,
                    now as i64,
                ],
            )?;
        }

        rows += self.save_events(conn)?;
        Ok(rows)
    }

    /// Write the world's event log to `vanta_events`.
    ///
    /// The whole retained log is rewritten, numbered backwards from
    /// `EventLog::sequence`, which is the newest sequence plus one. The numbering
    /// is therefore stable across saves as long as nothing has been dropped, and
    /// when something *has* the `seq` values shift by the number dropped — which
    /// is why `VantaService::events_dropped` is reported alongside and must be
    /// persisted by whoever needs a gap-free history.
    pub fn save_events(&self, conn: &Connection) -> Result<usize> {
        let now = self.clock.now_ms();
        let base = self
            .event_sequence()
            .saturating_sub(self.world.log().len() as u64);
        let mut rows = 0usize;
        for (offset, event) in self.world.log().iter().enumerate() {
            let payload = serde_json::to_string(event)?;
            rows += conn.execute(
                "INSERT OR REPLACE INTO vanta_events (seq, name, revision, is_fact, payload_json, \
                 recorded_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    (base + offset as u64) as i64,
                    event.name(),
                    event.revision().map(|r| r.value() as i64),
                    i64::from(event.is_fact()),
                    payload,
                    now as i64,
                ],
            )?;
        }
        Ok(rows)
    }

    /// Restore the world from a project database. Returns the number of rows read.
    ///
    /// The exact twelve-state lifecycle is restored from `vanta_agents.lifecycle`
    /// rather than recovered from the world's four states, so a round trip is an
    /// identity and the collapse is only ever a projection.
    ///
    /// Claims come back without a world-side TTL — see the module docs — and the
    /// service's deadline table is rebuilt from the stored offset.
    ///
    /// **Tasks are read but not adopted.** `VantaWorld::restore` mints a new task
    /// id per task via `World::create_task` and then applies each task's state to
    /// the id it was *given*, so a non-contiguous set of ids has its states
    /// applied to the wrong rows. Rather than write wrong data, tasks are left in
    /// [`VantaService::restored_tasks`] for
    /// [`VantaService::adopt_tasks`] to place deliberately, or for the harness —
    /// which owns task lifecycle — to rebuild from its own record. Agents, claims,
    /// rules and the event log all restore through paths that are correct.
    pub fn load_world(&mut self, conn: &Connection) -> Result<usize> {
        super::schema::init_vanta_tables(conn)?;
        let mut read = 0usize;
        let now = self.clock.now_ms();

        let mut agents: Vec<WorldAgent> = Vec::new();
        let mut profiles: BTreeMap<String, AgentProfile> = BTreeMap::new();
        {
            let mut stmt = conn.prepare(
                "SELECT agent_id, role, lifecycle, capabilities, limits_json, profile_json, \
                 working_dir, last_seen_ms FROM vanta_agents ORDER BY agent_id",
            )?;
            let rows = stmt.query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, Option<String>>(4)?,
                    row.get::<_, Option<String>>(5)?,
                    row.get::<_, Option<String>>(6)?,
                    row.get::<_, i64>(7)?,
                ))
            })?;
            for row in rows {
                read += 1;
                let (
                    agent_id,
                    role,
                    lifecycle,
                    capabilities,
                    limits,
                    profile_json,
                    working_dir,
                    seen,
                ) = row?;
                let mut agent = WorldAgent::new(agent_id.clone(), role.clone(), seen.max(0) as u64);
                // The stored lifecycle is authoritative; the four-state view is
                // derived from it rather than trusted, so a row written by a build
                // with a different collapse still restores exactly.
                let parsed = HarnessLifecycle::parse(&lifecycle);
                agent.status = parsed
                    .unwrap_or(HarnessLifecycle::Created)
                    .to_agent_status();
                agents.push(agent);
                if let Some(parsed) = parsed {
                    self.lifecycles.insert(agent_id.clone(), parsed);
                }
                let stored_profile: Option<AgentProfile> = profile_json
                    .as_deref()
                    .and_then(|raw| serde_json::from_str(raw).ok());
                profiles.insert(
                    agent_id.clone(),
                    AgentProfile {
                        agent_id,
                        role,
                        // An unknown capability name is dropped rather than
                        // guessed at: a permission this build cannot name is one it
                        // cannot enforce, and pretending otherwise would report a
                        // profile as more capable than it is.
                        capabilities: serde_json::from_str::<Vec<String>>(&capabilities)
                            .unwrap_or_default()
                            .iter()
                            .filter_map(|name| Capability::parse(name))
                            .collect(),
                        limits: limits
                            .as_deref()
                            .and_then(|raw| serde_json::from_str(raw).ok())
                            .unwrap_or_default(),
                        working_dir: working_dir
                            .or_else(|| stored_profile.as_ref().map(|p| p.working_dir.clone()))
                            .unwrap_or_default(),
                    },
                );
            }
        }

        self.restored_tasks = Vec::new();
        let mut tasks: Vec<vanta_world::Task> = Vec::new();
        {
            let mut stmt = conn.prepare(
                "SELECT task_id, summary, assignee, state FROM vanta_tasks ORDER BY task_id",
            )?;
            let rows = stmt.query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, String>(3)?,
                ))
            })?;
            for row in rows {
                read += 1;
                let (task_id, summary, assignee, state) = row?;
                let id = task_id.max(0) as u64;
                let task_state = task_state_from_label(&state);
                // An assignee naming an agent the restored rows did not include is
                // dropped rather than refused: the task is available work, and an
                // unassigned task is a state, not an error.
                let assignee = assignee.filter(|a| agents.iter().any(|x| &x.id == a));
                // Restored under the id the row carries. `World::restore_task`
                // exists for this, so a task's id is stable across a restart and a
                // harness holding one is still holding the right work.
                tasks.push(vanta_world::Task {
                    id,
                    summary,
                    assignee,
                    state: task_state,
                });
            }
        }

        let mut claims: Vec<WorldClaim> = Vec::new();
        self.expiries.clear();
        {
            let mut stmt = conn.prepare(
                "SELECT agent, resource, path, acquired_ms, expires_ms FROM vanta_claims \
                 ORDER BY agent, resource",
            )?;
            let rows = stmt.query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, Option<i64>>(4)?,
                ))
            })?;
            for row in rows {
                read += 1;
                let (agent, resource, path, acquired, expires) = row?;
                let resource = EntityId::from_raw(resource.max(0) as u64);
                let acquired = acquired.max(0) as u64;
                claims.push(WorldClaim {
                    agent: agent.clone(),
                    resource,
                    acquired_ms: acquired,
                    // `None`: a world-side expiry would be compared against
                    // `u64::MAX / 2` by `seal` and dropped by `restore`.
                    expires_ms: None,
                });
                if let Some(path) = path.filter(|p| !p.is_empty()) {
                    if self.index.direct().id_of_path(&path).is_none() {
                        // A claim on a file this project has not indexed keeps its
                        // pairing, so the same path resolves to the same id after a
                        // restart and the collision is still a collision.
                        self.synthetic.insert(path, resource);
                    }
                }
                if let Some(expires) = expires.filter(|e| *e > 0) {
                    let remaining = (expires as u64).saturating_sub(acquired);
                    self.expiries
                        .insert((agent, resource), now.saturating_add(remaining));
                }
            }
        }

        let mut rules = RuleSet::new();
        {
            let mut stmt = conn.prepare("SELECT kind, scope, detail FROM vanta_rules")?;
            let rows = stmt.query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                ))
            })?;
            for row in rows {
                read += 1;
                let (kind, scope, detail) = row?;
                let Some(kind) = rule_kind_from_label(&kind) else {
                    // A kind a future build introduced. Skipped rather than
                    // failed, so a wider vocabulary does not become an outage; the
                    // row stays in the table for the build that knows it.
                    continue;
                };
                let mut rule = WorldRule::new(kind, scope);
                if let Some(detail) = detail.filter(|d| !d.trim().is_empty()) {
                    rule = rule.with_detail(detail);
                }
                rules.add(rule);
            }
        }

        let mut events: Vec<WorldEvent> = Vec::new();
        {
            let mut stmt = conn.prepare("SELECT payload_json FROM vanta_events ORDER BY seq")?;
            let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
            for row in rows {
                read += 1;
                let payload = row?;
                match serde_json::from_str::<WorldEvent>(&payload) {
                    Ok(event) => events.push(event),
                    Err(e) => {
                        // A row this build cannot decode is from a build with a
                        // wider event vocabulary. Skipping it keeps the rest of the
                        // world restorable.
                        tracing::debug!("vanta: undecodable persisted event: {e}");
                    }
                }
            }
        }

        // Agents, claims, rules and events go through `WorldSnapshot`. The
        // snapshot's `revision` and `epochs` describe the engine, and the engine
        // is rebuilt by commits rather than adopted from a database: claiming a
        // revision from a row would be an assertion about history the engine
        // cannot corroborate.
        self.world.restore(vanta_world::WorldSnapshot {
            agents,
            // Restored under the ids the rows carry. `World::restore_task` now
            // exists for exactly this, so the tasks no longer have to be parked in
            // `restored_tasks` for `adopt_tasks` to place by hand.
            tasks: tasks.clone(),
            claims,
            rules,
            events,
            revision: self.revision(),
            epochs: self.engine.epoch_snapshot(),
        });
        // Only a task the world refused is "unrestored". In practice empty; the
        // list is a diagnostic, not the restore path.
        self.restored_tasks = tasks
            .into_iter()
            .filter(|task| self.world.agents().task(task.id).is_none())
            .map(|task| TaskRecord {
                id: task.id,
                summary: task.summary,
                assignee: task.assignee,
                state: task.state,
            })
            .collect();
        // Expiry is the caller's decision, with a real clock. Restoring no longer
        // prunes, so a claim that was already stale when the process died is
        // dropped here rather than surviving until the next restart.
        self.world.prune_expired_claims(self.clock.now_ms());
        self.profiles = profiles;
        Ok(read)
    }

    /// Tasks read from the store but not present in the world.
    ///
    /// Almost always empty. `load_world` restores tasks under their stored ids via
    /// `World::restore_task`, so they land in the world directly; this is non-empty
    /// only when a stored task names an id the world could not take, which cannot
    /// currently happen.
    pub fn unrestored_tasks(&self) -> &[TaskRecord] {
        &self.restored_tasks
    }

    /// Create a task in the world and return its id.
    pub fn create_task(&mut self, summary: &str) -> u64 {
        self.world.agents_mut().create_task(summary)
    }

    /// Assign a task to an agent. `false` when the task is unknown, the agent is
    /// unknown, or the task has already finished.
    pub fn assign_task(&mut self, task: u64, agent: &str) -> bool {
        self.world.agents_mut().assign_task(task, agent).is_ok()
    }

    /// Advance a task's state. `false` when the task is unknown.
    pub fn set_task_state(&mut self, task: u64, state: TaskState) -> bool {
        self.world.agents_mut().set_task_state(task, state).is_ok()
    }
}

// -- Free helpers ------------------------------------------------------------

/// `vanta_index::StoreError` is a "display and convert" situation rather than an
/// `anyhow` one at each call site; this keeps every `.map_err` in this file to
/// one line and names the failure once.
fn vanta_store_error(error: vanta_index::StoreError) -> anyhow::Error {
    anyhow::anyhow!("vanta store: {error}")
}

/// The largest value SQLite can store as an `INTEGER`.
///
/// Kept because it is the boundary that made the old masking shim look
/// necessary: a `u64` above this cannot be written as a signed integer, and
/// `vanta-index` reaches it with a bit reinterpretation rather than a clamp. A
/// value that survives a store round trip may still exceed this, which is exactly
/// the point — see [`narrow_file_fingerprint`].
///
/// `#[cfg(test)]` because its only reader is the round-trip test below, and a
/// constant nothing in the binary reads is not documentation of a boundary - it
/// is a dead item that the compiler goes on warning about.
#[cfg(test)]
const STORE_INTEGER_MAX: u64 = i64::MAX as u64;

/// Successive suffixes of a path expression, longest first.
///
/// `crate::auth::verify_token` yields `auth::verify_token`, then `verify_token`.
/// Separators are the ones the supported languages actually write: `::` (Rust,
/// C++), `.` (Python attribute access, JS member access) and `/` (a path).
///
/// This is what makes a cross-file reference resolve at all — see
/// [`VantaService::resolve_reference`] for why exact matching alone produced a
/// graph of a few dozen edges on a large repository.
///
/// A suffix is only produced when it would still contain a name, so `::a` does
/// not yield an empty segment and try to resolve the empty string.
fn path_suffixes(name: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = name;
    // Terminates because every iteration shortens `rest` by at least one
    // character, so it cannot outlast the name's length.
    while let Some(cut) = rest.find([':', '.', '/']) {
        // `::` is two characters; skipping a trailing `:` avoids an empty segment.
        let next = &rest[cut + 1..];
        let next = next.strip_prefix(':').unwrap_or(next);
        if next.is_empty() {
            break;
        }
        out.push(next);
        rest = next;
    }
    out
}

/// Pass a fingerprint through to the store unchanged.
///
/// This used to clear the top bit. It was a shim over a real defect in
/// `vanta-index`: `Store::apply` bound `u64` fingerprints straight into
/// `params![]`, so rusqlite refused any value above `i64::MAX` — about half of all
/// real hashes, meaning roughly every second file failed to index. The store now
/// narrows with `narrow_u64` and widens with `widen_u64` on read, which is a
/// bit reinterpretation and therefore lossless.
///
/// The masking that used to live here was not: any map from 2^64 values into 2^63
/// collides for one pair in two, so two *different* revisions of a file could be
/// recorded as identical and an edit went undetected about half the time. It is
/// worth keeping a check here rather than trusting the store to be the only thing
/// that ever narrows — a silent fingerprint regression is invisible by
/// construction, since the thing it breaks is change *detection*.
fn narrow_file_fingerprint(
    fingerprint: &vanta_core::FileFingerprint,
) -> vanta_core::FileFingerprint {
    debug_assert_eq!(
        fingerprint.content,
        narrow_roundtrip(fingerprint.content),
        "vanta-index must preserve a full-width u64 fingerprint; see its narrow_u64"
    );
    *fingerprint
}

/// The identity a store round trip has to preserve for a fingerprint level.
fn narrow_roundtrip(value: u64) -> u64 {
    (value as i64) as u64
}

/// [`narrow_for_store`] for a symbol fingerprint, for the same reason and with
/// the same cost.
fn narrow_symbol_fingerprint(fingerprint: &SymbolFingerprint) -> SymbolFingerprint {
    for level in [
        fingerprint.identity,
        fingerprint.structure,
        fingerprint.interface,
        fingerprint.dependency,
        fingerprint.behavior,
    ] {
        debug_assert_eq!(
            level,
            narrow_roundtrip(level),
            "vanta-index must preserve a full-width u64 fingerprint; see its narrow_u64"
        );
    }
    *fingerprint
}

/// The highest local id in a set of store rows, for resuming the allocator past
/// every id the store has already issued.
fn highest_entity_id(rows: &StoreRow) -> Option<u32> {
    rows.files
        .iter()
        .map(|f| f.id.local())
        .chain(rows.symbols.iter().map(|s| s.id.local()))
        .max()
}

/// The channel an extracted reference is stored on.
///
/// Only channels that do **not** propagate in reverse are written, except
/// `TypeUsers`, where the stored direction is user?type and the matrix's reverse
/// read is what answers "who type-uses me". Writing an edge the same way round as
/// the channel's propagation direction is the mistake that silently breaks
/// traversal: `edges_from` reads the matrix in the stored direction for forward
/// channels and scans it for reverse ones, so a backwards edge is either
/// unreachable or reported reversed.
fn channel_for(kind: ReferenceKind) -> Channel {
    match kind {
        ReferenceKind::Call => Channel::Callees,
        ReferenceKind::TypeUse | ReferenceKind::Inherit => Channel::TypeUsers,
        ReferenceKind::ValueRead | ReferenceKind::Decorator => Channel::Dependencies,
    }
}

/// A `RuleKind` from the label `vanta_rules.kind` stores.
///
/// `RuleSet` serialises its rules as structured JSON while the table stores the
/// variant name, so the two representations have to agree; the name is what both
/// sides write and read. An unknown label is skipped on read rather than mapped
/// onto the nearest kind: a rule that means something other than what it says is
/// worse than a rule that is missing.
fn rule_kind_from_label(label: &str) -> Option<RuleKind> {
    match label {
        "ReadOnly" => Some(RuleKind::ReadOnly),
        "MandatoryTests" => Some(RuleKind::MandatoryTests),
        "ExclusiveWrite" => Some(RuleKind::ExclusiveWrite),
        "FileBudget" => Some(RuleKind::FileBudget),
        "Advisory" => Some(RuleKind::Advisory),
        _ => None,
    }
}

/// The label [`rule_kind_from_label`] reads. The inverse, and a total function:
/// every `RuleKind` is a unit variant, and adding one is a compile error here
/// rather than a row that no reader can decode.
fn rule_kind_label(kind: RuleKind) -> &'static str {
    match kind {
        RuleKind::ReadOnly => "ReadOnly",
        RuleKind::MandatoryTests => "MandatoryTests",
        RuleKind::ExclusiveWrite => "ExclusiveWrite",
        RuleKind::FileBudget => "FileBudget",
        RuleKind::Advisory => "Advisory",
    }
}

/// A `TaskState` from the label `vanta_tasks.state` stores. Unknown labels read
/// as `Pending`, which is the state a task with no record is in.
fn task_state_from_label(label: &str) -> TaskState {
    match label {
        "running" => TaskState::Running,
        "done" => TaskState::Done,
        "failed" => TaskState::Failed,
        "cancelled" => TaskState::Cancelled,
        _ => TaskState::Pending,
    }
}

// -- Registry ----------------------------------------------------------------

/// How many projects' [`VantaService`]s stay resident.
///
/// Each service holds the whole index in memory, so this is the difference
/// between "one project" and "every project ever opened". Two rather than one
/// because the IDE and the agent window are separate webviews sharing one Rust
/// process and can be on different projects, and because switching back to the
/// previous project should not rebuild its index. Eviction happens on
/// bootstrap (see `commands::evict_surplus_services`), which saves the world
/// before dropping a service; the registry itself only tracks recency.
pub const MAX_OPEN_PROJECTS: usize = 2;

#[derive(Default)]
struct RegistryState {
    services: HashMap<String, Arc<Mutex<VantaService>>>,
    /// Project keys, least recently opened first. One entry per service.
    order: Vec<String>,
}

/// One [`VantaService`] per project root, created on first use.
///
/// Keyed by a normalised path so `C:\repo`, `c:\repo\` and `\\?\C:\repo` are one
/// project rather than three with three separate worlds, three separate revision
/// lines and three separate claim sets. `parking_lot::Mutex` rather than
/// `std::sync::Mutex` because a panic inside a holder of the latter poisons it,
/// and a poisoned world registry would take the whole app with it.
#[derive(Default)]
pub struct VantaRegistry {
    state: Mutex<RegistryState>,
}

impl VantaRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Mark `key` as the most recently opened project.
    fn touch(state: &mut RegistryState, key: &str) {
        state.order.retain(|k| k != key);
        state.order.push(key.to_string());
    }

    /// The service for `dir`, opened at `store_path` if it does not exist yet.
    ///
    /// A failed open is not cached, so the next call retries: a store that was
    /// locked, or on a drive that was not mounted, must not permanently poison
    /// the entry for that project.
    pub fn open(&self, dir: &Path, store_path: &Path) -> Result<Arc<Mutex<VantaService>>> {
        let key = normalise_dir(dir);
        let mut state = self.state.lock();
        if let Some(existing) = state.services.get(&key) {
            let existing = Arc::clone(existing);
            Self::touch(&mut state, &key);
            return Ok(existing);
        }
        let service = Arc::new(Mutex::new(VantaService::open_in(dir, store_path)?));
        state.services.insert(key.clone(), Arc::clone(&service));
        Self::touch(&mut state, &key);
        Ok(service)
    }

    /// An in-memory service for `dir`, for tests and for "just show me".
    pub fn in_memory_for(&self, dir: &Path) -> Result<Arc<Mutex<VantaService>>> {
        let key = normalise_dir(dir);
        let mut state = self.state.lock();
        if let Some(existing) = state.services.get(&key) {
            let existing = Arc::clone(existing);
            Self::touch(&mut state, &key);
            return Ok(existing);
        }
        let service = Arc::new(Mutex::new(VantaService::in_memory_for(dir)?));
        state.services.insert(key.clone(), Arc::clone(&service));
        Self::touch(&mut state, &key);
        Ok(service)
    }

    /// The service for `dir`, if one has been opened.
    ///
    /// A read does not count as opening: recency is activation, and a poll of
    /// an old project must not keep it resident.
    pub fn get(&self, dir: &Path) -> Option<Arc<Mutex<VantaService>>> {
        self.state.lock().services.get(&normalise_dir(dir)).cloned()
    }

    /// Drop a project's service. Its store file is untouched; only the in-memory
    /// world goes.
    pub fn remove(&self, dir: &Path) -> bool {
        let key = normalise_dir(dir);
        let mut state = self.state.lock();
        state.order.retain(|k| k != &key);
        state.services.remove(&key).is_some()
    }

    /// Projects that have to be closed to get back under `cap`, oldest first.
    ///
    /// Returns the victims without removing them: dropping a service discards
    /// its unsaved world, so the caller saves first and removes after. This is
    /// also why the cap is enforced by the caller and not here.
    pub fn lru_victims(&self, cap: usize) -> Vec<String> {
        let state = self.state.lock();
        let order = &state.order;
        if order.len() <= cap {
            return Vec::new();
        }
        order[..order.len() - cap].to_vec()
    }

    /// How many projects are open.
    pub fn len(&self) -> usize {
        self.state.lock().services.len()
    }

    pub fn is_empty(&self) -> bool {
        self.state.lock().services.is_empty()
    }

    /// Every open project, in key order.
    pub fn dirs(&self) -> Vec<String> {
        let mut out: Vec<String> = self.state.lock().services.keys().cloned().collect();
        out.sort();
        out
    }

    /// Drop every project's service.
    pub fn clear(&self) {
        let mut state = self.state.lock();
        state.services.clear();
        state.order.clear();
    }
}

lazy_static::lazy_static! {
    /// The process-wide registry. `lazy_static` rather than `OnceLock` because a
    /// `OnceLock<Mutex<…>>` cannot be initialised from a non-const expression,
    /// and the alternative — threading a registry through every call site — is
    /// the thing this module exists to avoid.
    static ref GLOBAL: VantaRegistry = VantaRegistry::new();
}

/// The process-wide registry.
pub fn global_registry() -> &'static VantaRegistry {
    &GLOBAL
}

/// A project's registry key: the same directory always produces the same key.
///
/// Strips the `\\?\` UNC prefix that Windows APIs hand back, and any trailing
/// separator. Case is *not* folded: on a case-sensitive filesystem `Readme` and
/// `readme` are different directories, and merging them would be the bug. On
/// Windows the filesystem is case-insensitive and two spellings of one path
/// would otherwise be two worlds, so it *is* folded there.
///
/// `pub(crate)` because the graph snapshot cache keys on the same thing: a cache
/// that spelled a project two ways would hold two snapshots of one repository and
/// never notice.
pub(crate) fn normalise_dir(dir: &Path) -> String {
    let raw = dir.to_string_lossy();
    let trimmed = raw.trim_end_matches(['/', '\\']);
    let without_unc = trimmed.strip_prefix(r"\\?\").unwrap_or(trimmed);
    if !cfg!(windows) {
        return without_unc.to_string();
    }
    // Windows accepts `/`, `\`, doubled separators and mixed case for one
    // directory. `db::hash_path` already folds all four, so a registry that
    // only folded case gave one project two Vanta worlds — and the graph cache
    // two snapshots of the same repository.
    let mut out = String::with_capacity(without_unc.len());
    let mut previous_separator = false;
    for ch in without_unc.chars() {
        if ch == '/' || ch == '\\' {
            if previous_separator {
                continue;
            }
            previous_separator = true;
            out.push('/');
        } else {
            previous_separator = false;
            out.extend(ch.to_lowercase());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;
    use vanta_core::fingerprint::FileFingerprint;
    use vanta_incremental::changeset::{FileChange, FileEvent};

    const SERVER_RS: &str = "\
pub struct Server {
    port: u16,
}

impl Server {
    pub fn serve(&self) -> u16 {
        self.port
    }
}
";

    // -- Capability ---------------------------------------------------------

    #[test]
    fn every_capability_round_trips_through_its_spelling() {
        for capability in Capability::ALL {
            let parsed = Capability::parse(capability.as_str())
                .unwrap_or_else(|| panic!("{} did not parse", capability.as_str()));
            assert_eq!(parsed, capability);
            assert_eq!(capability.to_string(), capability.as_str());
        }
    }

    #[test]
    fn capability_spellings_are_unique_and_snake_case() {
        // They are persisted in `vanta_agents.capabilities` and written into
        // config, so uniqueness and format are both correctness properties.
        let mut seen: BTreeSet<&str> = BTreeSet::new();
        for capability in Capability::ALL {
            let name = capability.as_str();
            assert!(seen.insert(name), "{name} appears twice");
            assert!(
                name.chars().all(|c| c.is_ascii_lowercase() || c == '_'),
                "{name} is not snake_case"
            );
        }
        assert_eq!(seen.len(), Capability::ALL.len());
    }

    #[test]
    fn a_capability_survives_serde_and_the_set_order_is_stable() {
        // The set is a `BTreeSet<Capability>`, so its order is the declaration
        // order and two equal sets produce identical JSON.
        let a: BTreeSet<Capability> = [Capability::Network, Capability::ReadFiles]
            .into_iter()
            .collect();
        let b: BTreeSet<Capability> = [Capability::ReadFiles, Capability::Network]
            .into_iter()
            .collect();
        let ja = serde_json::to_string(&a).expect("serialize");
        let jb = serde_json::to_string(&b).expect("serialize");
        assert_eq!(ja, jb, "the same set must serialise identically");
        let back: BTreeSet<Capability> = serde_json::from_str(&ja).expect("deserialize");
        assert_eq!(back, a);
    }

    #[test]
    fn an_unknown_capability_is_refused_rather_than_dropped() {
        // A typo in a config file must not become a missing permission that reads
        // as "nothing was granted", nor a guessed one that reads as more.
        assert!(Capability::parse("readfile").is_none());
        assert!(Capability::parse("ReadFiles").is_none());
        assert!(Capability::parse("").is_none());
    }

    // -- Tool classification ------------------------------------------------

    #[test]
    fn harus_own_tools_classify_by_what_they_do() {
        assert_eq!(classify_tool("view_file"), ToolEffect::Read);
        assert_eq!(classify_tool("grep_search"), ToolEffect::Read);
        assert_eq!(classify_tool("check_diagnostics"), ToolEffect::Read);
        // LSP navigation is a read: a read-only rule must not refuse it, and it
        // must not acquire a ModifyFiles claim just because the name is unknown.
        assert_eq!(classify_tool("lsp_definition"), ToolEffect::Read);
        assert_eq!(classify_tool("lsp_references"), ToolEffect::Read);
        assert_eq!(classify_tool("lsp_hover"), ToolEffect::Read);
        assert_eq!(classify_tool("lsp_document_symbols"), ToolEffect::Read);
        assert_eq!(classify_tool("apply_patch"), ToolEffect::Write);
        assert_eq!(classify_tool("edit_lines"), ToolEffect::Write);
        assert_eq!(classify_tool("write_to_file"), ToolEffect::Write);
        assert_eq!(classify_tool("run_command"), ToolEffect::Execute);
        assert_eq!(classify_tool("code_mode"), ToolEffect::Execute);
        assert_eq!(classify_tool("delegate"), ToolEffect::Execute);
        assert_eq!(classify_tool("search_web"), ToolEffect::External);
    }

    #[test]
    fn an_mcp_tool_is_external_whatever_it_is_named() {
        // A server can write a file exactly as easily as this process can, and
        // nothing in the name would say so.
        assert_eq!(
            classify_tool("mcp__github__write_issue"),
            ToolEffect::External
        );
        assert_eq!(classify_tool("mcp__fs__read_file"), ToolEffect::External);
    }

    #[test]
    fn an_unknown_tool_is_external_because_that_is_the_expensive_mistake() {
        assert_eq!(classify_tool("brand_new_tool"), ToolEffect::External);
        assert_eq!(classify_tool(""), ToolEffect::External);
        assert_eq!(classify_tool("   "), ToolEffect::External);
    }

    #[test]
    fn classification_catches_the_tool_the_prefix_rule_misses() {
        // `RuleSet::tool_permitted` tests the `write_` and `edit_` prefixes, so
        // it permits `apply_patch` in a read-only scope. That hole is the reason
        // this function exists, and this test is the reason it stays.
        assert!(!ToolEffect::Read.is_mutating());
        let patch = classify_tool("apply_patch");
        assert!(patch.is_mutating());
        assert!(patch
            .required_capabilities()
            .contains(&Capability::ModifyFiles));

        // The quality gate reads the checkout and runs bounded validators.
        // Recording a baseline is a different tool name and stays a write.
        let quality = classify_tool("quality.check");
        assert_eq!(quality, ToolEffect::Read);
        assert!(!quality.is_mutating());
        assert!(quality
            .required_capabilities()
            .contains(&Capability::ReadFiles));
        assert!(!quality
            .required_capabilities()
            .contains(&Capability::ModifyFiles));
    }

    // -- Limits -------------------------------------------------------------

    #[test]
    fn the_default_limits_are_bounded_and_nonzero() {
        let limits = AgentProfile::default_limits();
        assert_eq!(limits, AgentLimits::default());
        for (name, value) in [
            ("runtime", limits.max_runtime_ms),
            ("iterations", limits.max_iterations as u64),
            ("tool_calls", limits.max_tool_calls as u64),
            ("tokens", limits.max_tokens),
            ("sub_agents", limits.max_sub_agents as u64),
            ("processes", limits.max_processes as u64),
        ] {
            assert!(value > 0, "{name} limit is zero, which blocks everything");
        }
        assert!(limits.max_cost_usd > 0.0);
    }

    #[test]
    fn a_read_only_profile_lifts_nothing() {
        let limits = AgentLimits::read_only();
        assert_eq!(limits.max_sub_agents, 0);
        assert_eq!(limits.max_processes, 0);
    }

    #[test]
    fn permissive_limits_report_no_breach() {
        let usage = AgentUsage {
            runtime_ms: u64::MAX / 4,
            iterations: 10_000,
            tool_calls: 10_000,
            tokens: u64::MAX / 4,
            cost_usd: 1_000.0,
            sub_agents: 50,
            processes: 50,
        };
        assert!(AgentLimits::permissive().breaches(&usage).is_empty());
    }

    #[test]
    fn a_breach_is_reported_once_per_exceeded_ceiling() {
        let limits = AgentLimits {
            max_iterations: 5,
            max_tool_calls: 10,
            ..AgentLimits::default()
        };
        let one = limits.breaches(&AgentUsage {
            iterations: 6,
            tool_calls: 3,
            ..AgentUsage::default()
        });
        assert_eq!(one, vec![LimitBreach::Iterations]);

        let both = limits.breaches(&AgentUsage {
            iterations: 9,
            tool_calls: 11,
            ..AgentUsage::default()
        });
        assert!(both.contains(&LimitBreach::Iterations));
        assert!(both.contains(&LimitBreach::ToolCalls));
    }

    #[test]
    fn usage_exactly_at_the_ceiling_is_not_a_breach() {
        // A limit is a ceiling, not a target: strictly greater, not greater or
        // equal.
        let limits = AgentLimits {
            max_iterations: 5,
            ..AgentLimits::default()
        };
        let usage = AgentUsage {
            iterations: 5,
            ..AgentUsage::default()
        };
        assert!(limits.breaches(&usage).is_empty());
    }

    #[test]
    fn a_profile_reports_exactly_what_a_tool_is_missing() {
        let profile = AgentProfile::new("a1", "implementer").allow(Capability::ReadFiles);
        // `Read` needs `ReadFiles` and `SearchCode`; only the first is granted.
        assert_eq!(
            profile.permits(ToolEffect::Read),
            vec![Capability::SearchCode]
        );
        assert!(profile
            .permits(ToolEffect::Write)
            .contains(&Capability::ModifyFiles));
        assert!(profile
            .permits(ToolEffect::External)
            .contains(&Capability::Network));
    }

    #[test]
    fn a_denial_removes_a_previous_grant() {
        let profile = AgentProfile::new("a1", "r")
            .allow(Capability::Network)
            .deny(Capability::Network);
        assert!(!profile.can(Capability::Network));
    }

    // -- Lifecycle ----------------------------------------------------------

    #[test]
    fn every_lifecycle_spelling_round_trips_and_is_unique() {
        let mut seen: BTreeSet<&str> = BTreeSet::new();
        for state in HarnessLifecycle::ALL {
            let name = state.as_str();
            assert!(seen.insert(name), "{name} appears twice");
            assert_eq!(HarnessLifecycle::parse(name), Some(state));
            assert_eq!(state.to_string(), name);
        }
        assert_eq!(seen.len(), 12);
    }

    #[test]
    fn every_lifecycle_maps_to_a_world_status_and_all_four_are_reachable() {
        // The point of the mapping: no harness state is unrepresentable, because
        // an unmapped state would be a state the world silently hides from every
        // other agent. Many-to-one is expected — four statuses, twelve states.
        let mut seen: BTreeSet<&str> = BTreeSet::new();
        for state in HarnessLifecycle::ALL {
            let status = state.to_agent_status();
            seen.insert(status.as_str());
            assert_eq!(
                state.is_participant(),
                status.is_active(),
                "{state}: the local predicate must agree with the world's"
            );
        }
        assert_eq!(seen.len(), 4, "all four world statuses are reachable");
    }

    #[test]
    fn the_lifecycle_mapping_round_trips_for_every_state() {
        // Not an identity — see the next test — but no state may land somewhere
        // that maps to a *different* world status, or the projection would be
        // wrong rather than merely lossy.
        for state in HarnessLifecycle::ALL {
            let status = state.to_agent_status();
            assert_eq!(
                HarnessLifecycle::from_agent_status(status).to_agent_status(),
                status,
                "{state} did not round trip"
            );
        }
    }

    #[test]
    fn the_collapse_is_lossy_and_says_which_states_it_lost() {
        // Five harness states become `Idle`. Reporting one of them as *the* answer
        // would be a lie a caller could act on, so the whole set is available.
        let candidates = HarnessLifecycle::candidates_for(AgentStatus::Idle);
        assert_eq!(candidates.len(), 5);
        assert!(candidates.contains(&HarnessLifecycle::Created));
        assert!(candidates.contains(&HarnessLifecycle::WaitingForUser));
        assert!(!candidates.contains(&HarnessLifecycle::Executing));
        assert_eq!(
            HarnessLifecycle::from_agent_status(AgentStatus::Idle),
            HarnessLifecycle::Created
        );
        assert_eq!(
            HarnessLifecycle::candidates_for(AgentStatus::Running).len(),
            4
        );
    }

    #[test]
    fn a_waiting_agent_is_still_a_participant_and_a_cancelled_one_is_not() {
        // `Stopped` means *gone* to the world: it is excluded from sealed
        // packages. An agent waiting for a human is emphatically still in the room.
        assert!(HarnessLifecycle::WaitingForUser.is_participant());
        assert!(HarnessLifecycle::Blocked.is_participant());
        assert!(HarnessLifecycle::Paused.is_participant());
        assert!(!HarnessLifecycle::Cancelled.is_participant());
        assert!(!HarnessLifecycle::Done.is_participant());
    }

    #[test]
    fn only_finished_states_are_terminal() {
        for state in HarnessLifecycle::ALL {
            assert_eq!(
                state.is_terminal(),
                matches!(
                    state,
                    HarnessLifecycle::Done | HarnessLifecycle::Failed | HarnessLifecycle::Cancelled
                ),
                "{state}"
            );
        }
    }

    // -- Construction -------------------------------------------------------

    #[test]
    fn an_in_memory_service_starts_empty() {
        let mut service = VantaService::in_memory().expect("service");
        assert_eq!(service.revision(), Revision::ZERO);
        assert_eq!(service.index_stats().files, 0);
        assert!(service.list_agents().is_empty());
        assert!(service.check_conflicts().is_empty());
        assert!(service.world_summary().contains("rev 0"));
    }

    #[test]
    fn an_in_memory_service_still_has_a_parser() {
        // The six grammars are vendored, so this must hold; a failure would mean
        // indexing is unavailable and `can_parse` is the only signal.
        let service = VantaService::in_memory().expect("service");
        assert!(service.can_parse(), "the bundled grammars did not verify");
    }

    #[test]
    fn a_service_adopts_the_rows_of_an_index_it_was_given() {
        // `from_index` is the constructor that works today; the store is
        // authoritative and everything the service knows beyond it is derived.
        let mut index = Index::in_memory().expect("index");
        let mut batch = StoreBatch {
            revision: Revision::new(3),
            committed_ms: 1,
            ..Default::default()
        };
        batch.files.push(FileEntity::new(
            EntityId::new(0, 1),
            "src/server.rs",
            "rust",
        ));
        batch.symbols.push(SymbolEntity::new(
            EntityId::new(0, 10),
            EntityId::new(0, 1),
            "serve",
            SymbolKind::Method,
            7,
            9,
        ));
        index.apply(&batch).expect("apply");

        let mut service = VantaService::from_index(index, None, None).expect("service");
        assert_eq!(service.index_stats().files, 1);
        assert!(!service.index().direct().candidates("serve").is_empty());
        // The derived mirror, rebuilt from the store rows rather than carried in.
        let package = service
            .build_context(&ContextRequest::for_name("q", "serve"))
            .expect("package");
        assert_eq!(package.matches.len(), 1);
        assert_eq!(package.matches[0].file, EntityId::new(0, 1));
        assert_eq!(package.matches[0].start_line, 7);
    }

    #[test]
    fn a_derived_id_is_never_handed_out_for_one_the_store_already_issued() {
        // The allocator is resumed past the store's highest id, so a synthesised
        // claim id cannot alias a real entity.
        let mut index = Index::in_memory().expect("index");
        let mut batch = StoreBatch {
            revision: Revision::new(1),
            committed_ms: 1,
            ..Default::default()
        };
        batch
            .files
            .push(FileEntity::new(EntityId::new(0, 900), "src/a.rs", "rust"));
        index.apply(&batch).expect("apply");

        let mut service = VantaService::from_index(index, None, None).expect("service");
        let synthetic = service
            .claim_path("a1", "src/never.rs", None)
            .expect("claim");
        assert!(synthetic.synthetic_id);
        assert_ne!(synthetic.resource, EntityId::new(0, 900));
    }

    // -- Agents -------------------------------------------------------------

    #[test]
    fn registering_a_new_agent_says_so_and_a_heartbeat_does_not() {
        let mut service = VantaService::in_memory().expect("service");
        let profile = AgentProfile::new("a1", "implementer");
        assert!(
            service.register_agent(&profile),
            "first registration is new"
        );
        assert!(
            !service.register_agent(&profile),
            "a heartbeat is not a new agent"
        );
        assert_eq!(service.list_agents().len(), 1);
        assert_eq!(service.world().log().by_name("agent_registered").len(), 1);
    }

    #[test]
    fn a_new_agent_starts_at_its_lifecycle_not_at_running() {
        // `VantaWorld::register_agent` defaults a fresh agent to `Running`, which
        // is the wrong answer for one that has not started — every other agent
        // would be told it is working.
        let mut service = VantaService::in_memory().expect("service");
        service.register_agent(&AgentProfile::new("a1", "implementer"));
        let agent = service.world().agents().agent("a1").expect("registered");
        assert_eq!(agent.status, AgentStatus::Idle);
        assert_eq!(service.lifecycle_of("a1"), Some(HarnessLifecycle::Created));
    }

    #[test]
    fn a_heartbeat_does_not_restart_a_finished_agent() {
        // "Still alive" and "still working" are different claims, and only the
        // harness can make the second.
        let mut service = VantaService::in_memory().expect("service");
        let profile = AgentProfile::new("a1", "implementer");
        service.register_agent(&profile);
        service.set_lifecycle("a1", HarnessLifecycle::Done);
        service.register_agent(&profile);
        assert_eq!(
            service
                .world()
                .agents()
                .agent("a1")
                .expect("still there")
                .status,
            AgentStatus::Done
        );
    }

    #[test]
    fn moving_an_unknown_agent_changes_nothing() {
        let mut service = VantaService::in_memory().expect("service");
        assert!(!service.set_lifecycle("ghost", HarnessLifecycle::Executing));
        assert!(service
            .world()
            .log()
            .by_name("agent_status_changed")
            .is_empty());
    }

    #[test]
    fn removing_an_agent_drops_its_profile_and_its_claims() {
        let mut service = VantaService::in_memory().expect("service");
        service.register_agent(&AgentProfile::new("a1", "implementer"));
        service
            .claim_path("a1", "src/server.rs", None)
            .expect("claim");
        assert_eq!(service.world().agents().claim_count(), 1);
        assert!(service.remove_agent("a1"));
        assert_eq!(service.world().agents().claim_count(), 0);
        assert!(service.profile("a1").is_none());
        assert!(service.lifecycle_of("a1").is_none());
        // The deadline table is a service concern and must not outlive the claim.
        assert!(service.claims_of("a1").is_empty());
    }

    #[test]
    fn a_removed_agent_is_no_longer_in_a_sealed_package() {
        let mut service = VantaService::in_memory().expect("service");
        service.register_agent(&AgentProfile::new("a1", "implementer"));
        service.register_agent(&AgentProfile::new("a2", "reviewer"));
        service.set_lifecycle("a1", HarnessLifecycle::Executing);
        service.set_lifecycle("a2", HarnessLifecycle::Executing);
        service.remove_agent("a1");
        let package = service
            .build_context(&ContextRequest::ambient("state"))
            .expect("package");
        let names: Vec<&str> = package
            .active_agents
            .iter()
            .map(|a| a.agent.as_str())
            .collect();
        assert_eq!(names, vec!["a2"]);
    }

    #[test]
    fn a_waiting_agent_is_still_reported_to_its_peers() {
        // The mapping's whole point: `WaitingForUser` is not `Stopped`, so the
        // agent is still in the package.
        let mut service = VantaService::in_memory().expect("service");
        service.register_agent(&AgentProfile::new("a1", "implementer"));
        service.set_lifecycle("a1", HarnessLifecycle::WaitingForUser);
        let package = service
            .build_context(&ContextRequest::ambient("state"))
            .expect("package");
        assert_eq!(package.active_agents.len(), 1);
        assert_eq!(package.active_agents[0].status, "idle");
    }

    // -- Claims -------------------------------------------------------------

    #[test]
    fn a_first_claim_reports_no_conflict_and_a_second_reports_a_race() {
        // The whole point of the design: the second claim is *recorded*, so the
        // collision exists and is visible.
        let mut service = VantaService::in_memory().expect("service");
        let first = service
            .claim_path("a1", "src/server.rs", None)
            .expect("claim");
        assert!(!first.is_contested());
        assert!(first.conflict.is_none());

        let second = service
            .claim_path("a2", "src/server.rs", None)
            .expect("claim");
        assert!(second.is_contested(), "the collision must be reported");
        let conflict = second.conflict.as_ref().expect("conflict");
        assert!(conflict.is_race());
        assert_eq!(conflict.agents, vec!["a1", "a2"], "both agents are named");

        let conflicts = service.check_conflicts();
        assert_eq!(conflicts.len(), 1);
        assert_eq!(conflicts[0].agents, vec!["a1", "a2"]);
    }

    #[test]
    fn a_single_claimant_is_not_a_conflict() {
        // One agent holding a file is not a race, and a conflict list that grew
        // with every claim would bury the real ones.
        let mut service = VantaService::in_memory().expect("service");
        service
            .claim_path("a1", "src/server.rs", None)
            .expect("claim");
        assert!(service.check_conflicts().is_empty());
    }

    #[test]
    fn releasing_clears_the_conflict_and_the_log_says_so() {
        let mut service = VantaService::in_memory().expect("service");
        service
            .claim_path("a1", "src/server.rs", None)
            .expect("claim");
        service
            .claim_path("a2", "src/server.rs", None)
            .expect("claim");
        assert_eq!(service.world().log().by_name("released").len(), 0);
        assert!(service
            .release_path("a1", "src/server.rs")
            .expect("release"));
        assert!(service.check_conflicts().is_empty());
        assert_eq!(service.world().log().by_name("released").len(), 1);
    }

    #[test]
    fn releasing_a_claim_nobody_holds_is_not_an_error() {
        let mut service = VantaService::in_memory().expect("service");
        assert!(!service.release_path("a1", "src/never.rs").expect("release"));
    }

    #[test]
    fn the_same_unindexed_path_always_resolves_to_the_same_id() {
        // The property that makes a claim on a not-yet-indexed file worth
        // anything: two agents naming the same path must name the same resource.
        let mut service = VantaService::in_memory().expect("service");
        let a = service.claim_path("a1", "src/new.rs", None).expect("claim");
        let b = service.claim_path("a2", "src/new.rs", None).expect("claim");
        assert!(a.synthetic_id);
        assert!(b.synthetic_id);
        assert_eq!(a.resource, b.resource);
        assert!(b.is_contested(), "the collision must still be detected");
    }

    #[test]
    fn a_synthesised_claim_id_never_aliases_a_real_entity() {
        let mut service = VantaService::in_memory().expect("service");
        let indexed = service
            .index_source("src/server.rs", SERVER_RS)
            .expect("index");
        let real = service
            .index()
            .direct()
            .id_of_path("src/server.rs")
            .expect("indexed path");
        assert_eq!(indexed.file, real);
        let synthetic = service
            .claim_path("a1", "src/never.rs", None)
            .expect("claim");
        assert_ne!(synthetic.resource, real, "one allocator, no aliases");
    }

    #[test]
    fn an_indexed_path_claims_under_its_real_id() {
        let mut service = VantaService::in_memory().expect("service");
        service
            .index_source("src/server.rs", SERVER_RS)
            .expect("index");
        let outcome = service
            .claim_path("a1", "src/server.rs", None)
            .expect("claim");
        assert!(!outcome.synthetic_id);
        let conflicts = service.check_conflicts();
        assert!(conflicts.is_empty());
    }

    #[test]
    fn a_claim_on_an_indexed_file_names_the_path_in_a_conflict() {
        // A coordinator that sees two bare entity ids cannot act; it needs the
        // path.
        let mut service = VantaService::in_memory().expect("service");
        service
            .index_source("src/server.rs", SERVER_RS)
            .expect("index");
        service
            .claim_path("a1", "src/server.rs", None)
            .expect("claim");
        service
            .claim_path("a2", "src/server.rs", None)
            .expect("claim");
        let conflicts = service.check_conflicts();
        assert_eq!(conflicts.len(), 1);
        assert_eq!(conflicts[0].path.as_deref(), Some("src/server.rs"));
    }

    #[test]
    fn an_expired_claim_stops_blocking() {
        // A crashed agent must not hold a file forever. The TTL is the service's
        // rather than the world's precisely because the world cannot see a real
        // clock — see the module docs.
        let mut service = VantaService::in_memory().expect("service");
        service
            .claim_path("a1", "src/server.rs", Some(0))
            .expect("claim");
        service
            .claim_path("a2", "src/server.rs", None)
            .expect("claim");
        // A zero TTL is already due, so the sweep reclaims it on first read.
        assert!(service.check_conflicts().is_empty());
    }

    #[test]
    fn a_claim_with_no_ttl_never_goes_stale() {
        let mut service = VantaService::in_memory().expect("service");
        let outcome = service
            .claim_path("a1", "src/server.rs", None)
            .expect("claim");
        assert!(outcome.expires_ms.is_none());
        assert_eq!(service.expire_claims(), 0);
        assert_eq!(service.world().agents().claim_count(), 1);
    }

    #[test]
    fn may_proceed_names_the_other_holder() {
        // The answer a caller needs is "you are the second agent here", not "no".
        let mut service = VantaService::in_memory().expect("service");
        service
            .claim_path("a1", "src/server.rs", None)
            .expect("claim");
        let free = service
            .may_proceed("a2", "src/elsewhere.rs")
            .expect("may proceed");
        assert!(free.is_none(), "an unclaimed path is free");
        let blocked = service
            .may_proceed("a2", "src/server.rs")
            .expect("may proceed");
        let conflict = blocked.expect("conflict");
        assert_eq!(conflict.agents, vec!["a1", "a2"]);
    }

    #[test]
    fn an_agent_is_not_in_conflict_with_itself() {
        let mut service = VantaService::in_memory().expect("service");
        service
            .claim_path("a1", "src/server.rs", None)
            .expect("claim");
        assert!(service
            .may_proceed("a1", "src/server.rs")
            .expect("may proceed")
            .is_none());
    }

    #[test]
    fn a_ttl_claim_is_visible_in_a_sealed_package() {
        // The whole reason the service owns TTLs: a world-side expiry is compared
        // against `u64::MAX / 2` by `seal`, so a claim built on a real clock would
        // never appear in a package any agent reads.
        let mut service = VantaService::in_memory().expect("service");
        service
            .claim_path("a1", "src/server.rs", Some(60_000))
            .expect("claim");
        let package = service
            .build_context(&ContextRequest::ambient("state"))
            .expect("package");
        assert_eq!(
            package.active_claims.len(),
            1,
            "a live TTL claim must reach the package"
        );
    }

    // -- Rules --------------------------------------------------------------

    #[test]
    fn a_duplicate_rule_is_not_added_twice() {
        let mut service = VantaService::in_memory().expect("service");
        assert!(service.set_rule(RuleKind::ReadOnly, "src/auth", None));
        assert!(!service.set_rule(RuleKind::ReadOnly, "src/auth", None));
        assert_eq!(service.list_rules().len(), 1);
    }

    #[test]
    fn a_blank_detail_is_stored_as_no_detail() {
        // A `ReadOnly` rule with an empty allow-list means "no tools at all",
        // which is a different rule from "no allow-list, so no writes".
        let mut service = VantaService::in_memory().expect("service");
        service.set_rule(RuleKind::ReadOnly, "src/auth", Some("   "));
        assert!(service.list_rules()[0].detail.is_none());
    }

    #[test]
    fn a_read_only_rule_refuses_a_write_and_permits_a_read() {
        let mut service = VantaService::in_memory().expect("service");
        service.set_rule(RuleKind::ReadOnly, "src/auth", None);
        assert!(service.is_read_only("src/auth"));
        assert!(
            !service.is_read_only("src/db"),
            "fails open on an unknown scope"
        );
        assert_eq!(service.check_write("a1", "src/auth/token.rs").len(), 1);
        assert!(service.check_write("a1", "src/db").is_empty());
    }

    #[test]
    fn a_file_budget_is_reported_only_when_exceeded() {
        let mut service = VantaService::in_memory().expect("service");
        service.set_rule(RuleKind::FileBudget, "*", Some("5"));
        assert!(service.check_footprint("src/a.rs", 3).is_empty());
        let violations = service.check_footprint("src/a.rs", 9);
        assert_eq!(violations.len(), 1);
        assert!(violations[0].detail.contains('9'));
        assert!(violations[0].detail.contains('5'));
    }

    #[test]
    fn a_rule_can_be_removed() {
        let mut service = VantaService::in_memory().expect("service");
        service.set_rule(RuleKind::ReadOnly, "src/auth", None);
        assert!(service.remove_rule(RuleKind::ReadOnly, "src/auth"));
        assert!(!service.is_read_only("src/auth"));
        assert!(!service.remove_rule(RuleKind::ReadOnly, "src/auth"));
    }

    #[test]
    fn a_tool_decision_names_what_is_missing_and_why() {
        let mut service = VantaService::in_memory().expect("service");
        service.set_rule(RuleKind::ReadOnly, "src/auth", None);
        service.register_agent(&AgentProfile::new("a1", "reviewer").allow(Capability::ReadFiles));

        let read = service.check_tool("a1", "src/auth", "view_file");
        assert!(read.capability_enforced);
        // `Read` needs SearchCode too, and the profile does not grant it.
        assert_eq!(read.missing_capabilities, vec![Capability::SearchCode]);
        assert!(!read.permitted);
        assert_eq!(read.effect, ToolEffect::Read);

        let patch = service.check_tool("a1", "src/auth", "apply_patch");
        assert_eq!(patch.effect, ToolEffect::Write);
        assert_eq!(patch.missing_capabilities, vec![Capability::ModifyFiles]);
        assert!(patch
            .rule_violations
            .iter()
            .any(|v| v.kind == RuleKind::ReadOnly));
    }

    #[test]
    fn a_write_outside_a_read_only_scope_is_permitted_for_a_writer() {
        let mut service = VantaService::in_memory().expect("service");
        service.set_rule(RuleKind::ReadOnly, "src/auth", None);
        service
            .register_agent(&AgentProfile::new("a1", "implementer").allow(Capability::ModifyFiles));
        let decision = service.check_tool("a1", "src/db", "apply_patch");
        assert!(decision.permitted, "{decision:?}");
        assert!(decision.rule_violations.is_empty());
    }

    #[test]
    fn an_exclusive_write_rule_names_the_permitted_agents() {
        let mut service = VantaService::in_memory().expect("service");
        service.set_rule(RuleKind::ExclusiveWrite, "src/auth", Some("a1, a2"));
        service.register_agent(&AgentProfile::new("a1", "i").allow(Capability::ModifyFiles));
        assert!(
            service
                .check_tool("a1", "src/auth", "write_to_file")
                .permitted
        );
        let refused = service.check_tool("a3", "src/auth", "write_to_file");
        assert!(!refused.permitted);
        assert!(refused
            .rule_violations
            .iter()
            .any(|v| v.kind == RuleKind::ExclusiveWrite));
    }

    #[test]
    fn an_unregistered_agent_is_unrestricted_but_says_so() {
        // Fail open, as the rule set does, and report that the check did not
        // happen — a caller must be able to tell "allowed" from "not checked".
        let service = VantaService::in_memory().expect("service");
        let decision = service.check_tool("ghost", "src/auth", "view_file");
        assert!(!decision.capability_enforced);
        assert!(decision.missing_capabilities.is_empty());
        assert!(decision.permitted);
    }

    #[test]
    fn the_wildcard_check_sees_the_wildcard_rules_only() {
        // `RuleSet::applicable("*")` selects exactly the rules scoped "*", so
        // this is the global policy and not "every scope".
        let mut service = VantaService::in_memory().expect("service");
        service.set_rule(RuleKind::ReadOnly, "*", None);
        service.set_rule(RuleKind::ReadOnly, "src/auth", None);
        assert!(!service.check_tool_wildcard("a1", "write_to_file").permitted);
        service.remove_rule(RuleKind::ReadOnly, "*");
        assert!(service.check_tool_wildcard("a1", "write_to_file").permitted);
    }

    // -- Events -------------------------------------------------------------

    #[test]
    fn a_classification_reaches_the_log() {
        // Routed through `commit`, which is the only door onto the world's log —
        // and which therefore also emits the `Committed` it belongs to.
        let mut service = VantaService::in_memory().expect("service");
        service.record_classified(
            Revision::new(4),
            "src/auth/token.rs",
            ChangeClass::InterfaceChange,
        );
        let classified = service.world().log().by_name("classified");
        assert_eq!(classified.len(), 1);
        assert_eq!(service.world().log().by_name("committed").len(), 1);
        assert_eq!(service.event_histogram().get("classified"), Some(&1));
    }

    #[test]
    fn a_reuse_is_recorded_with_the_tier_that_accepted_it() {
        let mut service = VantaService::in_memory().expect("service");
        service.record_reuse("q", Acceptance::Cutoff);
        let events = service.recent_events(1);
        assert!(events.len() == 1);
        assert_eq!(events[0].name(), "context_reused");
    }

    #[test]
    fn the_event_sequence_advances_with_the_log() {
        let mut service = VantaService::in_memory().expect("service");
        assert_eq!(service.event_sequence(), 0);
        service
            .claim_path("a1", "src/server.rs", None)
            .expect("claim");
        assert!(service.event_sequence() >= 1);
    }

    // -- Commits ------------------------------------------------------------

    #[test]
    fn a_commit_advances_the_revision_the_epochs_and_the_log() {
        let mut service = VantaService::in_memory().expect("service");
        let changeset = ChangeSet {
            batch_id: 1,
            base_revision: Revision::ZERO,
            files: vec![
                FileChange::new("src/server.rs", FileEvent::Modified).with_fingerprints(
                    Some(FileFingerprint::new(1, 1)),
                    Some(FileFingerprint::new(2, 2)),
                ),
            ],
        };
        let outcome = service.commit_batch(&changeset).expect("commit");
        assert_eq!(outcome.revision, Revision::new(1));
        assert_eq!(service.revision(), Revision::new(1));
        assert!(!outcome.epochs_moved.is_empty());
        assert!(outcome.world_events > 0);
        assert!(!service.world().log().by_name("epoch_moved").is_empty());
    }

    #[test]
    fn a_commit_against_a_stale_base_is_refused_rather_than_rebased() {
        let mut service = VantaService::in_memory().expect("service");
        let changeset = ChangeSet {
            batch_id: 1,
            base_revision: Revision::new(9),
            files: vec![FileChange::new("src/a.rs", FileEvent::Modified)],
        };
        assert!(service.commit_batch(&changeset).is_err());
        assert_eq!(service.revision(), Revision::ZERO, "nothing advanced");
    }

    // -- Indexing and context -----------------------------------------------

    #[test]
    fn indexing_one_file_records_its_symbols() {
        let mut service = VantaService::in_memory().expect("service");
        let indexed = service
            .index_source("src/server.rs", SERVER_RS)
            .expect("index");
        assert_eq!(indexed.language, "rust");
        assert!(indexed.symbols >= 1, "the struct and the method at least");
        assert_eq!(
            indexed.file,
            service
                .index()
                .direct()
                .id_of_path("src/server.rs")
                .expect("indexed")
        );
        assert_eq!(service.index_stats().files, 1);
        let hits = service.index().direct().candidates("serve");
        assert_eq!(hits.len(), 1, "the method is reachable by its bare name");
        assert_eq!(hits[0].kind, SymbolKind::Method);
    }

    #[test]
    fn indexing_a_batch_resolves_within_it() {
        let mut service = VantaService::in_memory().expect("service");
        let items = vec![("src/server.rs".to_string(), SERVER_RS.to_string())];
        let indexed = service.index_sources(&items).expect("index");
        assert_eq!(indexed.len(), 1);
        assert!(
            indexed[0].unresolved > 0,
            "u16 and references to std have no declaration here"
        );
    }

    #[test]
    fn indexing_the_same_file_twice_keeps_the_symbol_ids() {
        // Which is what makes a re-parse a re-parse and not a delete plus a
        // create.
        let mut service = VantaService::in_memory().expect("service");
        service
            .index_source("src/server.rs", SERVER_RS)
            .expect("index");
        let first = service
            .index()
            .direct()
            .candidates("serve")
            .first()
            .expect("hit")
            .symbol;
        service
            .index_source("src/server.rs", SERVER_RS)
            .expect("reindex");
        let second = service
            .index()
            .direct()
            .candidates("serve")
            .first()
            .expect("hit")
            .symbol;
        assert_eq!(first, second);
    }

    #[test]
    fn removing_a_path_takes_its_symbols_with_it() {
        let mut service = VantaService::in_memory().expect("service");
        service
            .index_source("src/server.rs", SERVER_RS)
            .expect("index");
        assert!(service.remove_path("src/server.rs").expect("remove"));
        assert_eq!(service.index_stats().files, 0);
        assert!(service.index().direct().candidates("serve").is_empty());
        assert!(!service.remove_path("src/server.rs").expect("remove again"));
    }

    /// A caller file and a callee file, resolved against each other.
    ///
    /// The shape every removal test needs: `caller.rs` holds one declaration that
    /// calls one declaration in `callee.rs`, so the edge exists in the stored
    /// direction and the in-edge it implies is the one a "who calls this" walk
    /// reads.
    const CALLER_RS: &str = "\
pub fn caller() -> u32 {
    callee()
}
";

    const CALLEE_RS: &str = "\
pub fn callee() -> u32 {
    1
}
";

    fn service_with_a_call_across_two_files() -> VantaService {
        let mut service = VantaService::in_memory().expect("service");
        // Two passes is what the ingest does: the direct index only learns a path
        // once that file's batch has been written, so a cross-file reference
        // resolves on the second.
        service
            .index_source("src/caller.rs", CALLER_RS)
            .expect("index caller");
        service
            .index_source("src/callee.rs", CALLEE_RS)
            .expect("index callee");
        service
            .index_source("src/caller.rs", CALLER_RS)
            .expect("resolve across the two files");
        assert_eq!(
            service.index_stats().edges,
            1,
            "the cross-file call is indexed"
        );
        service
    }

    #[test]
    fn removing_a_path_takes_its_edges_in_both_directions() {
        // The dangling-edge case, and the reason the removal is not just a file
        // delete. `caller` calls `callee`; delete `callee.rs` and an in-only
        // removal leaves `caller -> callee` in `vanta_edges`, in the influence
        // matrix and in every frontier derived from it, so the index reports a
        // dependency on a declaration that no longer exists.
        let mut service = service_with_a_call_across_two_files();
        let callee = service
            .index()
            .direct()
            .candidates("callee")
            .first()
            .expect("the callee is indexed")
            .symbol;
        let caller = service
            .index()
            .direct()
            .candidates("caller")
            .first()
            .expect("the caller is indexed")
            .symbol;

        assert!(service.remove_path("src/callee.rs").expect("remove"));

        assert_eq!(
            service.index_stats().edges,
            0,
            "one edge survived the removal"
        );
        assert!(
            service
                .index()
                .store()
                .load_all()
                .expect("load")
                .edges
                .iter()
                .all(|e| e.source != callee && e.target != callee),
            "a stored edge still names a deleted symbol"
        );
        assert!(
            !service.index().influence().calls(caller),
            "the caller still has a callee"
        );
        assert!(
            service
                .index()
                .influence()
                .edges_from(callee, Channel::Callers)
                .is_empty(),
            "something still claims to call the deleted symbol"
        );
        assert!(!service.index().influence().is_connected(callee));
        // The caller survives; only the relationship went.
        assert_eq!(service.index().direct().candidates("caller").len(), 1);
    }

    #[test]
    fn a_query_for_a_deleted_files_symbols_returns_nothing() {
        // The user-visible half. Everything the removal has to achieve, read
        // through the one API a caller has.
        let mut service = service_with_a_call_across_two_files();
        let before = service
            .build_context(&ContextRequest::for_name("q", "callee"))
            .expect("package before");
        assert_eq!(before.matches.len(), 1);
        assert_eq!(before.files.len(), 1);

        service.remove_path("src/callee.rs").expect("remove");

        let after = service
            .build_context(&ContextRequest::for_name("q", "callee"))
            .expect("package after");
        assert!(
            after.matches.is_empty(),
            "the package still matches a deleted symbol"
        );
        assert!(
            after.files.is_empty(),
            "the package still names a deleted file"
        );
        assert!(service.index().direct().candidates("callee").is_empty());
        // And the sibling is still answerable, so this is a removal and not a
        // wipe.
        assert_eq!(
            service
                .build_context(&ContextRequest::for_name("q", "caller"))
                .expect("sibling package")
                .matches
                .len(),
            1
        );
    }

    #[test]
    fn re_indexing_a_deleted_file_leaves_no_stale_edge() {
        // Delete-then-recreate is the ordinary shape of an editor save on some
        // platforms and of `git checkout` between branches, so it happens. The
        // recreated file gets *new* entity ids — a removed id is never reissued —
        // which is exactly why the old edges must be gone: left in place they
        // would name ids nothing holds, and the index would report a call from
        // the old `caller` to nothing.
        let mut service = service_with_a_call_across_two_files();
        let old_callee = service
            .index()
            .direct()
            .candidates("callee")
            .first()
            .expect("the callee is indexed")
            .symbol;

        service.remove_path("src/callee.rs").expect("remove");
        service
            .index_source("src/callee.rs", CALLEE_RS)
            .expect("re-index the recreated file");

        let new_callee = service
            .index()
            .direct()
            .candidates("callee")
            .first()
            .expect("the recreated callee is indexed")
            .symbol;
        assert_ne!(new_callee, old_callee, "a removed id is never reissued");
        assert!(
            service
                .index()
                .store()
                .load_all()
                .expect("load")
                .edges
                .iter()
                .all(|e| e.source != old_callee && e.target != old_callee),
            "an edge from before the deletion survived it"
        );
        // The caller is still indexed and still has no callee until it is
        // re-parsed, which is the honest state: nothing has told the index the
        // call came back.
        assert_eq!(service.index_stats().files, 2);
        assert_eq!(service.index().direct().candidates("callee").len(), 1);
    }

    // -- Incremental re-index ------------------------------------------------

    #[test]
    fn a_path_suffix_is_yielded_longest_first() {
        // The order is the contract: the most specific interpretation is tried
        // first, so a fully-qualified name never resolves to a same-named
        // declaration elsewhere when a closer one exists.
        assert_eq!(
            path_suffixes("crate::auth::verify_token"),
            vec!["auth::verify_token", "verify_token"]
        );
        assert_eq!(path_suffixes("os.path.join"), vec!["path.join", "join"]);
        assert_eq!(path_suffixes("a/b/c"), vec!["b/c", "c"]);
    }

    #[test]
    fn a_name_with_no_path_yields_no_suffix_at_all() {
        // Nothing to retry, and the caller's full-name lookup already covered it.
        assert!(path_suffixes("verify_token").is_empty());
        assert!(path_suffixes("").is_empty());
        assert!(
            path_suffixes("::").is_empty(),
            "a separator alone is not a name"
        );
    }

    #[test]
    fn a_fully_qualified_call_resolves_across_files() {
        // The bug this is here for: a Rust call site reads `crate::auth::verify`,
        // but the declaration is indexed as `verify` because a module is a file
        // and not a container. Without the suffix retry this resolves to nothing,
        // and a repository full of fully-qualified Rust calls produced a graph of
        // a few dozen edges.
        let mut service = VantaService::in_memory().expect("an in-memory service");
        let items: Vec<(String, String)> = vec![
            (
                "src/auth.rs".to_string(),
                "pub fn verify(t: u8) -> bool { t > 0 }\n".to_string(),
            ),
            (
                "src/handler.rs".to_string(),
                "pub fn login() -> bool { crate::auth::verify(1) }\n".to_string(),
            ),
        ];
        let indexed = service.index_sources(&items).expect("the fixture parses");

        let edges: usize = indexed.iter().map(|f| f.edges).sum();
        assert!(
            edges >= 1,
            "the cross-file call produced an edge, got {edges} and unresolved {:?}",
            indexed.iter().map(|f| f.unresolved).collect::<Vec<_>>()
        );
    }

    #[test]
    fn an_unrelated_name_still_resolves_to_nothing() {
        // The suffix retry must not turn into a guess: a name that matches no
        // declaration stays unresolved rather than binding to something nearby.
        let mut service = VantaService::in_memory().expect("an in-memory service");
        let items: Vec<(String, String)> = vec![
            (
                "src/a.rs".to_string(),
                "pub fn alpha() -> u8 { 1 }\n".to_string(),
            ),
            (
                "src/b.rs".to_string(),
                "pub fn beta() -> u8 { crate::nowhere::gamma(2) }\n".to_string(),
            ),
        ];
        let indexed = service.index_sources(&items).expect("the fixture parses");
        let edges: usize = indexed.iter().map(|f| f.edges).sum();
        assert_eq!(edges, 0, "nothing was invented");
        assert!(
            indexed.iter().any(|f| f.unresolved > 0),
            "and it was counted"
        );
    }

    #[test]
    fn reindexing_a_file_that_dropped_a_symbol_retracts_it_and_its_edges() {
        // The gap the module docs used to record as open, at the layer that can
        // fix it. `index_sources` upserts and cannot answer this; `reindex_source`
        // is the entry point that can.
        let mut service = VantaService::in_memory().expect("an in-memory service");
        let items: Vec<(String, String)> = vec![
            (
                "src/lib.rs".to_string(),
                "pub fn keep() -> u32 { 1 }\npub fn doomed() -> u32 { 2 }\n".to_string(),
            ),
            (
                "src/caller.rs".to_string(),
                "pub fn caller() -> u32 { doomed() + keep() }\n".to_string(),
            ),
        ];
        service.index_sources(&items).expect("the fixture parses");
        assert_eq!(service.index_stats().edges, 2, "both calls are indexed");

        let file = service
            .reindex_source("src/lib.rs", "pub fn keep() -> u32 { 1 }\n")
            .expect("re-index");

        assert_eq!(file.symbols, 1);
        assert_eq!(
            file.retracted, 1,
            "the declaration the file no longer makes was retired"
        );
        assert_eq!(file.edges, 0, "and its own re-parse resolves no call");
        assert!(
            service.index().direct().resolve("doomed").is_empty(),
            "the retracted declaration still resolves"
        );
        assert!(
            service.index().direct().candidates("doomed").is_empty(),
            "and the bare-name index still offers it"
        );
        assert_eq!(service.index().direct().resolve("keep").len(), 1);

        // The other half, and the half that matters: `caller.rs` did not change and
        // still declares `caller -> doomed`. The edge is stale only because `doomed`
        // is leaving, so it belongs to this batch. `vanta_edges` has no foreign key
        // and nothing else would ever remove it.
        let remaining: Vec<(u64, u64)> = service
            .index()
            .store()
            .load_all()
            .expect("load")
            .edges
            .iter()
            .map(|e| (e.source.raw(), e.target.raw()))
            .collect();
        assert_eq!(
            remaining.len(),
            1,
            "a dangling edge survived the retraction: {remaining:?}"
        );
        let caller = service
            .index()
            .direct()
            .candidates("caller")
            .first()
            .expect("the caller is still indexed")
            .symbol;
        let keep = service
            .index()
            .direct()
            .candidates("keep")
            .first()
            .expect("`keep` is still indexed")
            .symbol;
        assert_eq!(remaining, vec![(caller.raw(), keep.raw())]);
        assert_eq!(service.index_stats().symbols, 2, "the row is gone");
        assert_eq!(service.index_stats().edges, 1);
    }

    #[test]
    fn a_removed_symbol_is_not_its_own_file_new_target() {
        // The subtle one, and the reason `resolve_reference` takes the retracted
        // set. Resolution runs against the index as it is *now*, which still holds
        // the helper this file is about to drop — so the call resolves, and the
        // batch would write a brand-new edge to a symbol it deletes in the same
        // transaction, after the deletion. That is the dangling edge
        // `vanta_edges` cannot prevent, reintroduced through the back door.
        let mut service = VantaService::in_memory().expect("an in-memory service");
        let before = "pub fn caller() -> u32 { helper() }\npub fn helper() -> u32 { 1 }\n";
        service
            .index_source("src/lib.rs", before)
            .expect("the fixture parses");
        assert_eq!(service.index_stats().edges, 1, "caller calls helper");

        let after = "pub fn caller() -> u32 { helper() }\n";
        let file = service
            .reindex_source("src/lib.rs", after)
            .expect("re-index the file without the helper");

        assert_eq!(file.retracted, 1, "the helper was retired");
        let rows = service.index().store().load_all().expect("load");
        assert!(
            rows.edges.is_empty(),
            "a new edge was written to the symbol the same batch deleted: {:?}",
            rows.edges
                .iter()
                .map(|e| (e.source.raw(), e.target.raw()))
                .collect::<Vec<_>>()
        );
        assert_eq!(
            file.unresolved, 1,
            "the call to the missing helper is unresolved"
        );
        assert!(service.index().direct().resolve("helper").is_empty());
    }

    #[test]
    fn reindexing_a_file_keeps_the_ids_of_the_declarations_it_still_has() {
        // Identity is what makes a re-parse a re-parse. A re-index that re-minted
        // ids would turn every save into a delete plus a create, and every edge
        // pointing at the renamed symbol into a dangling one.
        let mut service = VantaService::in_memory().expect("an in-memory service");
        let items: Vec<(String, String)> = vec![
            (
                "src/lib.rs".to_string(),
                "pub fn a() -> u32 { 1 }\npub fn b() -> u32 { 2 }\n".to_string(),
            ),
            (
                "src/caller.rs".to_string(),
                "pub fn caller() -> u32 { a() }\n".to_string(),
            ),
        ];
        service.index_sources(&items).expect("the fixture parses");
        let before = service
            .index()
            .direct()
            .candidates("a")
            .first()
            .expect("`a` is indexed")
            .symbol;

        service
            .reindex_source(
                "src/lib.rs",
                "pub fn a() -> u32 { 11 }\npub fn b() -> u32 { 2 }\npub fn c() -> u32 { 3 }\n",
            )
            .expect("re-index with one more declaration");

        assert_eq!(
            service
                .index()
                .direct()
                .candidates("a")
                .first()
                .expect("`a` is still indexed")
                .symbol,
            before,
            "a kept declaration was re-minted"
        );
        assert_eq!(
            service.index_stats().edges,
            1,
            "the untouched file's edge into the kept declaration survived: the other side of it did not change"
        );
    }

    #[test]
    fn a_memoised_package_naming_a_retracted_declaration_is_evicted() {
        // A cached package naming a declaration that no longer exists is the same
        // stale answer a fresh query would no longer produce.
        let mut service = VantaService::in_memory().expect("an in-memory service");
        let items: Vec<(String, String)> = vec![(
            "src/lib.rs".to_string(),
            "pub fn doomed() -> u32 { 1 }\n".to_string(),
        )];
        service.index_sources(&items).expect("the fixture parses");
        let _ = service
            .build_context(&ContextRequest::for_name("doomed", "doomed"))
            .expect("a package");

        service
            .reindex_source("src/lib.rs", "pub fn other() -> u32 { 1 }\n")
            .expect("re-index");
        let after = service
            .build_context(&ContextRequest::for_name("doomed", "doomed"))
            .expect("a package for a name that no longer resolves");
        assert!(
            after.matches.is_empty(),
            "a memoised package still names a retracted declaration: {:?}",
            after.matches
        );
    }

    #[test]
    fn removing_the_last_node_leaves_no_derived_row_behind() {
        // The shape-dependent derived state: the whole-graph snapshot is cached
        // per project on the index's *shape*, so a deletion has to invalidate it
        // rather than let a cached snapshot outlive the nodes it describes.
        // A root is set because the cache is keyed by project, and a shared key
        // would let another test's snapshot answer for this one.
        let mut service = service_with_a_call_across_two_files();
        service.set_root(
            std::env::temp_dir().join(format!("haru-vanta-retract-{}", std::process::id())),
        );

        let before = crate::vanta::graph::snapshot_for(&service).expect("snapshot before");
        assert_eq!(before.node_count(), 2);
        assert_eq!(before.edge_count(), 1);

        service.remove_path("src/callee.rs").expect("remove callee");
        service.remove_path("src/caller.rs").expect("remove caller");

        let stats = service.index_stats();
        assert_eq!(stats.files, 0, "{stats:?}");
        assert_eq!(stats.symbols, 0, "{stats:?}");
        assert_eq!(stats.edges, 0, "{stats:?}");

        // Through the cached path, which is the one a command actually uses, and
        // from a cache that already holds the pre-deletion answer: a snapshot is
        // a derived row too, and one that names a deleted file is the same defect
        // a deleted row is.
        let after = crate::vanta::graph::snapshot_for(&service).expect("snapshot after");
        assert_eq!(after.node_count(), 0);
        assert_eq!(after.edge_count(), 0);
        assert!(after.communities().is_empty());
        assert!(
            after.edge_triples().is_empty(),
            "the cached snapshot still describes edges: {:?}",
            after.edge_triples()
        );
    }

    #[test]
    fn a_named_request_compiles_a_package_from_the_index() {
        let mut service = VantaService::in_memory().expect("service");
        service
            .index_source("src/server.rs", SERVER_RS)
            .expect("index");
        let request = ContextRequest::for_name("where is the request handler", "serve");
        let package = service.build_context(&request).expect("package");
        assert_eq!(package.matches.len(), 1);
        assert_eq!(package.matches[0].qualified_name, "Server.serve");
        assert_eq!(package.files.len(), 1);
        assert_eq!(package.files[0].path, "src/server.rs");
        assert!(package.trace.approx_tokens > 0);
    }

    #[test]
    fn an_exact_qualified_name_is_an_exact_match_and_a_bare_one_is_not() {
        // The compiler ranks on this and the renderer labels it; a bare lookup
        // that claimed to be an exact resolution would be lying about both.
        let mut service = VantaService::in_memory().expect("service");
        service
            .index_source("src/server.rs", SERVER_RS)
            .expect("index");
        let exact = service
            .build_context(&ContextRequest::for_name("q", "Server.serve"))
            .expect("package");
        assert_eq!(exact.matches[0].match_kind, MatchKind::Exact);
        let bare = service
            .build_context(&ContextRequest::for_name("q", "serve"))
            .expect("package");
        assert_eq!(bare.matches[0].match_kind, MatchKind::Lexical);
    }

    #[test]
    fn an_unknown_name_yields_a_package_with_no_matches_rather_than_an_error() {
        // A caller with a name that is not in the index still gets the world
        // state, the rules and the claims.
        let mut service = VantaService::in_memory().expect("service");
        let package = service
            .build_context(&ContextRequest::for_name("q", "no_such_symbol"))
            .expect("package");
        assert!(package.matches.is_empty());
    }

    #[test]
    fn a_package_reports_the_world_as_of_the_moment_it_is_handed_over() {
        let mut service = VantaService::in_memory().expect("service");
        service.register_agent(&AgentProfile::new("a1", "implementer"));
        service.set_lifecycle("a1", HarnessLifecycle::Executing);
        service
            .claim_path("a2", "src/server.rs", None)
            .expect("claim");
        let package = service
            .build_context(&ContextRequest::ambient("state"))
            .expect("package");
        assert_eq!(package.active_agents.len(), 1);
        assert_eq!(package.active_agents[0].agent, "a1");
        assert_eq!(package.active_claims.len(), 1);
        assert_eq!(package.revision, service.revision());
    }

    #[test]
    fn a_package_carries_the_rules_in_scope() {
        let mut service = VantaService::in_memory().expect("service");
        service
            .index_source("src/auth/token.rs", SERVER_RS)
            .expect("index");
        service.set_rule(RuleKind::ReadOnly, "src", None);
        let package = service
            .build_context(&ContextRequest::for_name("q", "serve"))
            .expect("package");
        assert_eq!(package.rules.len(), 1);
        assert_eq!(package.rules[0].scope, "src");
    }

    #[test]
    fn a_second_identical_request_is_served_from_the_memo() {
        let mut service = VantaService::in_memory().expect("service");
        service
            .index_source("src/server.rs", SERVER_RS)
            .expect("service");
        let request = ContextRequest::for_name("q", "serve");
        let first = service.build_context(&request).expect("package");
        let second = service.build_context(&request).expect("package");
        assert_eq!(first.matches, second.matches);
        assert_eq!(
            service.world().log().by_name("context_reused").len(),
            1,
            "the second request must be recorded as a reuse"
        );
    }

    #[test]
    fn memoization_can_be_switched_off() {
        let mut service = VantaService::in_memory().expect("service");
        service
            .index_source("src/server.rs", SERVER_RS)
            .expect("index");
        let request = ContextRequest {
            memoize: false,
            ..ContextRequest::for_name("q", "serve")
        };
        service.build_context(&request).expect("first");
        service.build_context(&request).expect("second");
        assert!(service.world().log().by_name("context_reused").is_empty());
    }

    #[test]
    fn content_is_read_only_when_asked_for_and_a_root_is_known() {
        let dir = std::env::temp_dir().join(format!("haru-vanta-root-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("src")).expect("mkdir");
        std::fs::write(dir.join("src/server.rs"), SERVER_RS).expect("write");

        let mut service = VantaService::in_memory_for(&dir).expect("service");
        service
            .index_source("src/server.rs", SERVER_RS)
            .expect("index");

        let without = service
            .build_context(&ContextRequest::for_name("q", "serve"))
            .expect("package");
        assert!(without.files[0].content.is_none());

        let with = service
            .build_context(&ContextRequest {
                include_content: true,
                ..ContextRequest::for_name("q2", "serve")
            })
            .expect("package");
        assert!(with.files[0]
            .content
            .as_deref()
            .unwrap_or("")
            .contains("serve"));

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_rendered_context_names_its_sections() {
        let mut service = VantaService::in_memory().expect("service");
        service
            .index_source("src/server.rs", SERVER_RS)
            .expect("index");
        service.register_agent(&AgentProfile::new("a1", "implementer"));
        service.set_lifecycle("a1", HarnessLifecycle::Executing);
        let request = ContextRequest::for_name("where is serve", "serve");
        let rendered = service
            .render_context(&request, super::super::context::RenderBudget::default())
            .expect("render");
        assert!(rendered.text.contains("## Vanta Context"));
        assert!(rendered.text.contains("Server.serve"));
        assert!(rendered.text.contains("### Other agents in this project"));
        assert!(rendered.text_tokens > 0);
    }

    #[test]
    fn a_rebuild_reproduces_the_same_index() {
        let mut service = VantaService::in_memory().expect("service");
        service
            .index_source("src/server.rs", SERVER_RS)
            .expect("index");
        let before = service.index_stats();
        service.rebuild().expect("rebuild");
        assert_eq!(service.index_stats(), before);
        assert!(!service.index().direct().candidates("serve").is_empty());
    }

    #[test]
    fn a_full_width_fingerprint_survives_the_service_untouched() {
        // Was `a_fingerprint_that_does_not_fit_the_store_is_narrowed_and_logged`,
        // which asserted the old masking shim. That shim lost information: any map
        // from 2^64 values into 2^63 collides for one pair in two, so two different
        // revisions of a file could be recorded as identical and an edit went
        // undetected about half the time.
        for value in [
            u64::MAX,
            u64::MAX - 1,
            STORE_INTEGER_MAX,
            STORE_INTEGER_MAX + 1,
            0,
            7,
        ] {
            assert_eq!(narrow_roundtrip(value), value, "{value} did not round trip");
            let file = narrow_file_fingerprint(&vanta_core::FileFingerprint::new(value, value));
            assert_eq!(file.content, value);
            assert_eq!(file.ast, value);
            let symbol = narrow_symbol_fingerprint(&SymbolFingerprint::new(
                value, value, value, value, value,
            ));
            assert_eq!(symbol.identity, value);
            assert_eq!(symbol.behavior, value);
        }
    }

    #[test]
    fn indexing_writes_a_fingerprint_the_store_can_actually_read_back() {
        // The regression this whole thread started from. `Store::apply` used to
        // bind a `u64` into `params![]` and rusqlite refused anything above
        // `i64::MAX` — about half of all real hashes, so roughly every second file
        // failed to index. This test passed before only because every fixture
        // fingerprint happened to be small.
        let mut service = VantaService::in_memory().expect("service");
        service
            .index_source("src/server.rs", SERVER_RS)
            .expect("index");
        let rows = service.index().store().load_all().expect("load");
        assert_eq!(rows.files.len(), 1);
        assert!(!rows.symbols.is_empty());

        // Re-index with fingerprints that do not fit the signed range, and require
        // them back intact. A real hash has its top bit set about half the time,
        // so this is the ordinary case, not an edge.
        let mut file = rows.files[0].clone();
        file.fingerprint = vanta_core::FileFingerprint::new(u64::MAX, u64::MAX - 1);
        let mut symbol = rows.symbols[0].clone();
        symbol.fingerprint = SymbolFingerprint::new(u64::MAX, u64::MAX - 2, 3, 4, 5);
        let mut batch = vanta_index::StoreBatch {
            revision: service.revision(),
            ..Default::default()
        };
        batch.files.push(file);
        batch.symbols.push(symbol);
        service
            .index_mut()
            .apply(&batch)
            .expect("apply an out-of-signed-range fingerprint");

        let back = service.index().store().load_all().expect("load");
        assert_eq!(back.files[0].fingerprint.content, u64::MAX);
        assert_eq!(back.files[0].fingerprint.ast, u64::MAX - 1);
        assert_eq!(back.symbols[0].fingerprint.identity, u64::MAX);
        assert_eq!(back.symbols[0].fingerprint.structure, u64::MAX - 2);
    }

    // -- Tasks --------------------------------------------------------------

    #[test]
    fn a_task_round_trips_through_its_own_record() {
        let mut service = VantaService::in_memory().expect("service");
        service.register_agent(&AgentProfile::new("a1", "implementer"));
        let task = service.create_task("fix the parser");
        assert!(service.assign_task(task, "a1"));
        assert!(service.set_task_state(task, TaskState::Running));
        assert_eq!(
            service.world().agents().task(task).expect("task").state,
            TaskState::Running
        );
    }

    #[test]
    fn assigning_to_an_unknown_agent_fails_rather_than_stranding_the_task() {
        let mut service = VantaService::in_memory().expect("service");
        let task = service.create_task("work");
        assert!(!service.assign_task(task, "ghost"));
        assert_eq!(
            service.world().agents().task(task).expect("task").assignee,
            None
        );
    }

    // -- Persistence --------------------------------------------------------

    fn memory_db() -> Connection {
        Connection::open_in_memory().expect("in-memory database")
    }

    #[test]
    fn a_world_survives_a_save_and_a_load() {
        let conn = memory_db();
        let mut service = VantaService::in_memory().expect("service");
        service.register_agent(
            &AgentProfile::new("a1", "implementer")
                .allow(Capability::ReadFiles)
                .allow(Capability::ModifyFiles)
                .working_in("src"),
        );
        service.set_lifecycle("a1", HarnessLifecycle::Executing);
        service.set_rule(RuleKind::ReadOnly, "src/auth", None);
        service
            .claim_path("a1", "src/server.rs", Some(60_000))
            .expect("claim");
        service.create_task("fix the parser");
        assert!(service.save_world(&conn).expect("save") > 0);

        let mut restored = VantaService::in_memory().expect("service");
        assert!(restored.load_world(&conn).expect("load") > 0);
        assert_eq!(restored.list_agents().len(), 1);
        assert_eq!(restored.list_agents()[0].role, "implementer");
        assert_eq!(
            restored.lifecycle_of("a1"),
            Some(HarnessLifecycle::Executing),
            "the exact lifecycle must survive, not the four-state projection"
        );
        let profile = restored.profile("a1").expect("profile");
        assert!(profile.can(Capability::ModifyFiles));
        assert_eq!(profile.working_dir, "src");
        assert!(restored.is_read_only("src/auth"));
        assert_eq!(restored.world().agents().claim_count(), 1);
        // Tasks are restored under their stored ids, so none are left pending.
        assert!(restored.unrestored_tasks().is_empty());
    }

    #[test]
    fn a_restored_ttl_is_relative_so_a_reset_clock_cannot_expire_it() {
        // The monotonic clock restarts at zero on a restart, so a stored absolute
        // deadline would be in the past immediately and every claim would vanish.
        let conn = memory_db();
        let mut service = VantaService::in_memory().expect("service");
        service
            .claim_path("a1", "src/server.rs", Some(600_000))
            .expect("claim");
        service.save_world(&conn).expect("save");

        let mut restored = VantaService::in_memory().expect("service");
        restored.load_world(&conn).expect("load");
        assert_eq!(
            restored.world().agents().claim_count(),
            1,
            "a claim with ten minutes left must not be restored as expired"
        );
        assert_eq!(restored.expire_claims(), 0);
    }

    #[test]
    fn a_removed_claim_does_not_come_back() {
        // The save replaces the claim table rather than upserting into it, so a
        // release actually persists.
        let conn = memory_db();
        let mut service = VantaService::in_memory().expect("service");
        service
            .claim_path("a1", "src/server.rs", None)
            .expect("claim");
        service.save_world(&conn).expect("save");
        service
            .release_path("a1", "src/server.rs")
            .expect("release");
        service.save_world(&conn).expect("save again");

        let mut restored = VantaService::in_memory().expect("service");
        restored.load_world(&conn).expect("load");
        assert_eq!(restored.world().agents().claim_count(), 0);
    }

    #[test]
    fn a_removed_rule_does_not_come_back() {
        let conn = memory_db();
        let mut service = VantaService::in_memory().expect("service");
        service.set_rule(RuleKind::ReadOnly, "src/auth", None);
        service.save_world(&conn).expect("save");
        service.remove_rule(RuleKind::ReadOnly, "src/auth");
        service.save_world(&conn).expect("save again");

        let mut restored = VantaService::in_memory().expect("service");
        restored.load_world(&conn).expect("load");
        assert!(restored.list_rules().is_empty());
    }

    #[test]
    fn the_event_log_survives_a_save_and_a_load() {
        let conn = memory_db();
        let mut service = VantaService::in_memory().expect("service");
        service
            .claim_path("a1", "src/server.rs", None)
            .expect("claim");
        service
            .claim_path("a2", "src/server.rs", None)
            .expect("claim");
        let before = service.recent_events(50).len();
        assert!(before > 0);
        service.save_world(&conn).expect("save");

        let mut restored = VantaService::in_memory().expect("service");
        restored.load_world(&conn).expect("load");
        let after = restored.recent_events(50);
        assert_eq!(after.len(), before);
        assert_eq!(restored.event_histogram(), service.event_histogram());
    }

    #[test]
    fn a_saved_event_is_kept_with_its_fact_flag() {
        // A wrong fact corrupts derived state; a wrong judgement is merely
        // unhelpful, so the distinction has to survive persistence.
        let conn = memory_db();
        let mut service = VantaService::in_memory().expect("service");
        service.record_classified(Revision::new(1), "src/a.rs", ChangeClass::BodyChange);
        service.save_world(&conn).expect("save");
        let judged: i64 = conn
            .query_row(
                "SELECT is_fact FROM vanta_events WHERE name = 'classified' LIMIT 1",
                [],
                |row| row.get(0),
            )
            .expect("row");
        assert_eq!(judged, 0);
    }

    #[test]
    fn a_load_creates_the_world_tables_when_they_are_absent() {
        // A project database created before the Vanta section existed still has
        // to end up with them, so `load_world` migrates first.
        let conn = memory_db();
        let mut service = VantaService::in_memory().expect("service");
        service.load_world(&conn).expect("load");
        let tables = super::super::schema::existing_vanta_tables(&conn).expect("list");
        for expected in [
            "vanta_agents",
            "vanta_claims",
            "vanta_events",
            "vanta_rules",
            "vanta_tasks",
        ] {
            assert!(tables.contains(&expected.to_string()), "{expected}");
        }
    }

    #[test]
    fn a_restored_task_keeps_its_id_and_its_state() {
        // Was `adopting_restored_tasks_renumbers_them_rather_than_lying`, which
        // asserted the old behaviour: the world minted a fresh id and the service
        // reported the mapping. Task ids are stable now — `World::restore_task`
        // inserts under the id the row carries — so a harness holding a task id
        // across a restart is still holding the same work.
        let conn = memory_db();
        let mut service = VantaService::in_memory().expect("service");
        service.register_agent(&AgentProfile::new("a1", "implementer"));
        let task = service.create_task("fix the parser");
        service.assign_task(task, "a1");
        service.save_world(&conn).expect("save");

        let mut restored = VantaService::in_memory().expect("service");
        restored.load_world(&conn).expect("load");
        let record = restored
            .world()
            .agents()
            .task(task)
            .expect("restored under its own id");
        assert_eq!(record.summary, "fix the parser");
        assert_eq!(record.state, TaskState::Running);
        assert_eq!(record.assignee.as_deref(), Some("a1"));
        assert_eq!(restored.world().agents().task_count(), 1);
    }

    #[test]
    fn a_task_id_survives_a_gap_in_the_stored_ids() {
        // The regression that made the old two-phase adopt necessary. Task ids are
        // never reused, so any database with a deleted task has holes — and a
        // restore that minted fresh ids while applying saved state to the stored
        // ones put every state on the wrong row.
        let conn = memory_db();
        let mut service = VantaService::in_memory().expect("service");
        service.register_agent(&AgentProfile::new("a1", "implementer"));
        let first = service.create_task("first");
        let _middle = service.create_task("middle");
        let last = service.create_task("last");
        service.assign_task(last, "a1");
        service.save_world(&conn).expect("save");

        // Delete the middle task, so the stored ids are 1 and 3.
        conn.execute(
            "DELETE FROM vanta_tasks WHERE task_id = ?1",
            [(_middle as i64)],
        )
        .expect("delete middle");

        let mut restored = VantaService::in_memory().expect("service");
        restored.load_world(&conn).expect("load");
        let agents = restored.world().agents();
        assert_eq!(agents.task(first).expect("first").state, TaskState::Pending);
        assert_eq!(
            agents.task(last).expect("last").state,
            TaskState::Running,
            "the state belongs to the task whose id it was saved against"
        );
        assert_eq!(agents.task(_middle), None, "and the deleted one is gone");
    }

    #[test]
    fn a_task_whose_agent_did_not_return_is_restored_unassigned() {
        // An unassigned task is available work, which is a state and not an error.
        let conn = memory_db();
        let mut service = VantaService::in_memory().expect("service");
        service.register_agent(&AgentProfile::new("a1", "implementer"));
        let task = service.create_task("work");
        service.assign_task(task, "a1");
        service.save_world(&conn).expect("save");

        // Drop the agent row, leaving the task pointing at nobody.
        conn.execute("DELETE FROM vanta_agents WHERE agent_id = 'a1'", [])
            .expect("delete agent");

        let mut restored = VantaService::in_memory().expect("service");
        restored.load_world(&conn).expect("load");
        let record = restored.world().agents().task(task).expect("task");
        assert_eq!(record.assignee, None);
    }

    #[test]
    fn an_undecodable_event_row_does_not_stop_the_world_from_restoring() {
        let conn = memory_db();
        let mut service = VantaService::in_memory().expect("service");
        service
            .claim_path("a1", "src/server.rs", None)
            .expect("claim");
        service.save_world(&conn).expect("save");
        conn.execute(
            "INSERT INTO vanta_events (seq, name, revision, is_fact, payload_json, recorded_ms) \
             VALUES (9999, 'from_the_future', NULL, 1, '{\"Nope\":1}', 0)",
            [],
        )
        .expect("insert");

        let mut restored = VantaService::in_memory().expect("service");
        restored.load_world(&conn).expect("load");
        assert_eq!(restored.world().agents().claim_count(), 1);
    }

    #[test]
    fn an_unknown_rule_kind_is_skipped_rather_than_guessed_at() {
        let conn = memory_db();
        super::super::schema::ensure_vanta_tables(&conn).expect("tables");
        conn.execute(
            "INSERT INTO vanta_rules (kind, scope, detail, created_ms) \
             VALUES ('SomethingNew', 'src', NULL, 0)",
            [],
        )
        .expect("insert");
        let mut service = VantaService::in_memory().expect("service");
        service.load_world(&conn).expect("load");
        assert!(
            service.list_rules().is_empty(),
            "a rule that means something other than what it says is worse than a missing one"
        );
    }

    // -- Registry -----------------------------------------------------------

    #[test]
    fn a_registry_gives_each_project_its_own_service() {
        let registry = VantaRegistry::new();
        let a = registry
            .in_memory_for(Path::new("/tmp/project-a"))
            .expect("service a");
        let b = registry
            .in_memory_for(Path::new("/tmp/project-b"))
            .expect("service b");
        assert_eq!(registry.len(), 2);
        assert_eq!(registry.dirs().len(), 2);

        a.lock().claim_path("a1", "src/x.rs", None).expect("claim");
        assert_eq!(a.lock().world().agents().claim_count(), 1);
        assert_eq!(
            b.lock().world().agents().claim_count(),
            0,
            "two projects must never share a claim set"
        );
    }

    #[test]
    fn a_registry_returns_the_same_service_for_the_same_project() {
        let registry = VantaRegistry::new();
        let first = registry
            .in_memory_for(Path::new("/tmp/one"))
            .expect("service");
        let second = registry
            .in_memory_for(Path::new("/tmp/one"))
            .expect("service");
        assert!(Arc::ptr_eq(&first, &second));
        assert_eq!(registry.len(), 1);
    }

    #[test]
    fn a_trailing_separator_does_not_forge_a_second_project() {
        // Two spellings of one path must not be two worlds, two revision lines
        // and two claim sets.
        let registry = VantaRegistry::new();
        let a = registry
            .in_memory_for(Path::new("/tmp/one"))
            .expect("service");
        let b = registry
            .in_memory_for(Path::new("/tmp/one/"))
            .expect("service");
        assert!(Arc::ptr_eq(&a, &b));
        assert_eq!(registry.len(), 1);
    }

    #[test]
    fn removing_a_project_leaves_the_others_alone() {
        let registry = VantaRegistry::new();
        registry
            .in_memory_for(Path::new("/tmp/one"))
            .expect("service");
        registry
            .in_memory_for(Path::new("/tmp/two"))
            .expect("service");
        assert!(registry.remove(Path::new("/tmp/one")));
        assert!(!registry.remove(Path::new("/tmp/one")));
        assert_eq!(registry.len(), 1);
        assert!(registry.get(Path::new("/tmp/one")).is_none());
        registry.clear();
        assert!(registry.is_empty());
    }

    #[test]
    fn the_registry_orders_projects_by_activation_for_lru_eviction() {
        let registry = VantaRegistry::new();
        for dir in ["/tmp/lru-a", "/tmp/lru-b", "/tmp/lru-c"] {
            registry.in_memory_for(Path::new(dir)).expect("service");
        }
        let a = normalise_dir(Path::new("/tmp/lru-a"));
        let b = normalise_dir(Path::new("/tmp/lru-b"));
        assert_eq!(registry.lru_victims(2), vec![a.clone()]);
        // Asking for victims must not remove anything: the caller saves first.
        assert_eq!(registry.len(), 3);
        // Re-activating the oldest makes the middle one the victim.
        registry
            .in_memory_for(Path::new("/tmp/lru-a"))
            .expect("service");
        assert_eq!(registry.lru_victims(2), vec![b.clone()]);
        // Under the cap there is nothing to evict.
        assert!(registry.lru_victims(3).is_empty());
        registry.remove(Path::new("/tmp/lru-b"));
        assert!(registry.lru_victims(2).is_empty());
    }

    #[test]
    fn a_read_does_not_refresh_a_projects_place_in_the_lru() {
        // Recency means activation. A poll of an old project must not keep it
        // resident at the expense of the project the user is actually in.
        let registry = VantaRegistry::new();
        for dir in ["/tmp/read-a", "/tmp/read-b", "/tmp/read-c"] {
            registry.in_memory_for(Path::new(dir)).expect("service");
        }
        assert!(registry.get(Path::new("/tmp/read-a")).is_some());
        assert_eq!(
            registry.lru_victims(2),
            vec![normalise_dir(Path::new("/tmp/read-a"))]
        );
    }

    #[test]
    fn the_global_registry_is_shared() {
        let first = global_registry().len();
        global_registry()
            .in_memory_for(Path::new("/tmp/haru-vanta-global"))
            .expect("service");
        assert_eq!(global_registry().len(), first + 1);
        assert!(global_registry()
            .get(Path::new("/tmp/haru-vanta-global"))
            .is_some());
        global_registry().remove(Path::new("/tmp/haru-vanta-global"));
    }

    #[test]
    fn one_windows_directory_has_one_registry_key() {
        if !cfg!(windows) {
            return;
        }
        // All four spellings name the same directory on Windows, and
        // `db::hash_path` already treats them as one project. The registry
        // must agree, or a project opened through two call sites gets two
        // services and the graph cache two snapshots.
        let canonical = normalise_dir(Path::new(r"C:\Repo\src"));
        for spelling in [
            r"c:\repo\src",
            r"C:/Repo/src",
            r"C:\Repo\\src\",
            r"\\?\C:\Repo\src",
        ] {
            assert_eq!(
                normalise_dir(Path::new(spelling)),
                canonical,
                "{spelling} is the same directory as C:\\Repo\\src"
            );
        }
    }

    #[test]
    fn the_graph_shape_is_the_influence_shape() {
        let mut service = VantaService::in_memory().expect("an in-memory service");
        let items: Vec<(String, String)> = vec![
            (
                "src/a.rs".to_string(),
                "pub fn alpha() -> u8 { 1 }\n".to_string(),
            ),
            (
                "src/b.rs".to_string(),
                "pub fn beta() -> u8 { crate::a::alpha() }\n".to_string(),
            ),
        ];
        service.index_sources(&items).expect("the fixture parses");
        let stats = service.index_stats();
        let shape = service.graph_shape();
        assert_eq!(shape.0, stats.files);
        assert_eq!(shape.1, stats.symbols);
        assert_eq!(
            shape.2 * 2,
            service.index().influence().edge_count(),
            "the graph shape is the derived edge count (one direction), not the matrix's two"
        );
    }
}
