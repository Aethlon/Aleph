//! Canonical event-name registry for the HARU backend.
//!
//! Every event name that crosses the process boundary is declared here exactly
//! once. The registry exists because a mistyped event name is not a compile
//! error: `publish("session.step.endd", ..)` happily broadcasts to nobody and
//! the UI just silently stops updating. Declaring the name as a `const` turns
//! that class of bug into a rename the compiler and the reader both see.
//!
//! # Two name spaces, one registry
//!
//! * The **bus name** is the protocol: it is what the daemon's SSE stream
//!   reports, what the ring buffer stores and what `BusEvent.event` holds. It
//!   may contain dots (`session.step.started`).
//! * The **Tauri name** is what the WebView's `listen()` matches. Tauri v2 only
//!   allows alphanumerics, `-`, `/`, `:` and `_`, so `event_bus::publish`
//!   rewrites the bus name via [`to_tauri_name`] before emitting.
//!
//! The rewrite is `replace('.', "-")` and nothing else — colons are preserved,
//! which is why `haru:search.hits` reaches the frontend as `haru:search-hits`
//! and not `haru-search-hits`. [`to_bus_name`] is the inverse, with two
//! deliberate refinements documented on it.
//!
//! # Rules
//!
//! 1. Never rename a registered name. The frontend mirrors these strings
//!    verbatim (`apps/desktop/src/lib/agent/stream/event-names.ts`) and so do the
//!    `harness-bridge` listen tables.
//! 2. Prefer a const over a literal at every `publish` / `app.emit` call site.
//! 3. Names that vary per entity get a `pub fn` formatter, not a new literal.

/// Declares one `const` per event name plus the flattened `ALL` registry, from
/// a single list of literals — so a name cannot exist without being registered,
/// nor be registered without a constant to reference it by.
macro_rules! event_names {
    ( $( $(#[$meta:meta])* $konst:ident = $name:literal, )+ ) => {
        $(
            $(#[$meta])*
            pub const $konst: &str = $name;
        )+

        /// Every registered event name, in domain order.
        pub const ALL: &[&str] = &[ $($name),+ ];
    };
}

// -- Legacy agent stream -----------------------------------------------------
//
// The original streaming protocol. Identical on the bus and in Tauri (no
// dots), and still what most of the UI subscribes to. Kept for backward
// compatibility; new consumers should prefer the `session.*` names below.
//
// There is no `agent-stream:tool_call_progress` and no `agent-stream:subagent_*`
// lifecycle family: tool progress and sub-agent lifecycle are carried by the
// canonical `session.*` names.
event_names! {
    AGENT_STREAM_ERROR = "agent-stream:error",
    AGENT_STREAM_FILE_CHANGED = "agent-stream:file_changed",
    AGENT_STREAM_FINISH = "agent-stream:finish",
    AGENT_STREAM_IMPACT_CHECK = "agent-stream:impact_check",
    AGENT_STREAM_INTENT = "agent-stream:intent",
    AGENT_STREAM_MEMORY_UPDATED = "agent-stream:memory_updated",
    AGENT_STREAM_PHASE_ENTERED = "agent-stream:phase_entered",
    AGENT_STREAM_PLAN_APPROVED = "agent-stream:plan_approved",
    AGENT_STREAM_PLAN_EXPIRED = "agent-stream:plan_expired",
    AGENT_STREAM_PLAN_PENDING = "agent-stream:plan_pending",
    AGENT_STREAM_PLANFLOW = "agent-stream:planflow",
    AGENT_STREAM_PLANFLOW_STEP = "agent-stream:planflow_step",
    AGENT_STREAM_QUEUE_FULL = "agent-stream:queue_full",
    AGENT_STREAM_QUEUED = "agent-stream:queued",
    AGENT_STREAM_QUEUED_STARTED = "agent-stream:queued_started",
    AGENT_STREAM_REASONING_DELTA = "agent-stream:reasoning_delta",
    AGENT_STREAM_STEP_FINISH = "agent-stream:step_finish",
    /// Sub-agent progress, snake spelling. Emitted by `swarm/tools.rs`.
    ///
    /// Distinct from [`AGENT_STREAM_SUB_AGENT_PROGRESS`] and not a duplicate
    /// of it: two different frontend surfaces listen for one each.
    AGENT_STREAM_SUBAGENT_PROGRESS = "agent-stream:subagent_progress",
    /// Sub-agent progress, word spelling. Emitted by the sub-agent runner.
    AGENT_STREAM_SUB_AGENT_PROGRESS = "agent-stream:sub_agent_progress",
    AGENT_STREAM_TASK_DONE = "agent-stream:task_done",
    AGENT_STREAM_TEXT_DELTA = "agent-stream:text_delta",
    AGENT_STREAM_TOOL_APPROVAL_PENDING = "agent-stream:tool_approval_pending",
    AGENT_STREAM_TOOL_APPROVAL_RESOLVED = "agent-stream:tool_approval_resolved",
    AGENT_STREAM_TOOL_CALL_END = "agent-stream:tool_call_end",
    AGENT_STREAM_TOOL_CALL_START = "agent-stream:tool_call_start",
    AGENT_STREAM_VERIFICATION_FAILED = "agent-stream:verification_failed",

    // -- Canonical session protocol ------------------------------------------
    //
    // The protocol the daemon documents and the frontend bridge forwards. Bus
    // names are dotted; the Tauri form is the same name with `.` -> `-`
    // (`session.step.started` -> `session-step-started`).
    //
    // There is no `session.step.failed` and no `session.usage`: a failed turn
    // is reported as `session.error` plus a terminal `agent-stream:error`.
    SESSION_ERROR = "session.error",
    SESSION_FINISH = "session.finish",
    SESSION_IMPACT_GATE = "session.impact.gate",
    SESSION_INSTRUCTIONS_UPDATED = "session.instructions.updated",
    SESSION_INTENT = "session.intent",
    SESSION_LOOP_ALTERNATING = "session.loop.alternating",
    SESSION_LOOP_SEMANTIC = "session.loop.semantic",
    SESSION_MEMORY_REFRESHED = "session.memory.refreshed",
    SESSION_MEMORY_UPDATED = "session.memory.updated",
    SESSION_COMPACTION_STARTED = "session.compaction.started",
    SESSION_COMPACTION_ENDED = "session.compaction.ended",
    SESSION_CONTEXT_SNAPSHOT = "session.context.snapshot",
    SESSION_CONTEXT_TRUNCATED = "session.context.truncated",
    SESSION_PHASE_ENTERED = "session.phase.entered",
    SESSION_PLANFLOW_READY = "session.planflow.ready",
    SESSION_PLAN_AWAITING = "session.plan.awaiting",
    SESSION_PLAN_APPROVED = "session.plan.approved",
    SESSION_PLAN_REJECTED = "session.plan.rejected",
    SESSION_PLAN_EXPIRED = "session.plan.expired",
    SESSION_PROVIDER_BACKOFF = "session.provider.backoff",
    SESSION_PROVIDER_CANCELLED = "session.provider.cancelled",
    SESSION_PROVIDER_RESPONDED = "session.provider.responded",
    SESSION_PROVIDER_STALL = "session.provider.stall",
    SESSION_PROVIDER_STREAMING = "session.provider.streaming",
    SESSION_PROVIDER_WAITING = "session.provider.waiting",
    SESSION_REASONING_DELTA = "session.reasoning.delta",
    SESSION_REASONING_ENDED = "session.reasoning.ended",
    SESSION_STEER_DELIVERED = "session.steer.delivered",
    SESSION_STEER_QUEUED = "session.steer.queued",
    SESSION_STEER_UNDELIVERED = "session.steer.undelivered",
    SESSION_STEP_ENDED = "session.step.ended",
    SESSION_STEP_STARTED = "session.step.started",
    SESSION_SUBAGENT_STARTED = "session.subagent.started",
    SESSION_SUBAGENT_PROGRESS = "session.subagent.progress",
    SESSION_SUBAGENT_ENDED = "session.subagent.ended",
    SESSION_SUBAGENT_FAILED = "session.subagent.failed",
    SESSION_TEXT_DELTA = "session.text.delta",
    SESSION_TEXT_ENDED = "session.text.ended",
    SESSION_TODOS_UPDATED = "session.todos.updated",
    SESSION_TOOL_APPROVAL_PENDING = "session.tool.approval_pending",
    SESSION_TOOL_BLOCKED = "session.tool.blocked",
    SESSION_TOOL_FAILED = "session.tool.failed",
    SESSION_TOOL_STARTED = "session.tool.started",
    SESSION_TOOL_SUCCESS = "session.tool.success",
    SESSION_VERIFICATION_FAILED = "session.verification.failed",
    SESSION_VERIFICATION_PASSED = "session.verification.passed",

    // -- Sub-agent swarms and pipeline DAGs ----------------------------------
    //
    // `swarm.*` describes DAG execution. The per-sub-agent lifecycle lives in
    // `session.subagent.*` so it filters alongside its parent session.
    SWARM_DAG_STARTED = "swarm.dag.started",
    SWARM_DAG_PROGRESS = "swarm.dag.progress",
    SWARM_DAG_COMPLETED = "swarm.dag.completed",
    SWARM_DAG_FAILED = "swarm.dag.failed",

    // -- Harness world state -------------------------------------------------
    //
    // Deltas of the harness's aggregated situation-awareness snapshot, emitted
    // by `world.rs`. Agents read this state; they never own it.
    WORLD_SESSION_UPSERT = "world.session.upsert",
    WORLD_SESSION_UPDATE = "world.session.update",
    WORLD_DAG_UPSERT = "world.dag.upsert",
    WORLD_DAG_UPDATE = "world.dag.update",

    // -- Language servers ----------------------------------------------------
    //
    // Hyphenated and dotless, so bus name == Tauri name. Emitted straight to
    // the `AppHandle`; these never reach the SSE stream.
    LSP_LOG = "lsp-log",
    LSP_SEMANTIC_REFRESH = "lsp-semantic-refresh",
    LSP_DIAGNOSTICS = "lsp-diagnostics",
    LSP_NOTIFICATION = "lsp-notification",
    LSP_EXITED = "lsp-exited",
    LSP_DID_SAVE = "lsp-did-save",
    /// Managed-server download / install phase machine.
    LSP_DL_STATUS = "lsp-dl-status",
    /// Manual install progress.
    LSP_INSTALL_PROGRESS = "lsp-install-progress",
    /// Shared sink for the LSP and Zed diagnostic providers.
    DIAGNOSTICS_UPDATED = "diagnostics-updated",

    // -- Workspace indexer ---------------------------------------------------
    INDEXING_PROGRESS = "indexing-progress",
    INDEXING_ERROR = "indexing-error",
    INDEXING_DONE = "indexing-done",
    /// The staged pipeline's per-stage transitions: `running`, `complete`,
    /// `failed`, `skipped`, `abandoned`. Additive to the three above rather than
    /// a replacement — a panel already reading `indexing-progress` keeps working,
    /// and this is the vocabulary that says *which* of indexing, symbols and
    /// graph a number belongs to. See `vanta::pipeline`.
    INDEXING_STAGE = "indexing-stage",

    // -- Planflow (plan -> execute) ------------------------------------------
    PLANFLOW_RUN_FINISHED = "planflow.run.finished",
    PLANFLOW_STEP_STARTED = "planflow.step.started",
    PLANFLOW_STEP_FINISHED = "planflow.step.finished",
    PLANFLOW_STEP_FAILED = "planflow.step.failed",

    // -- Scheduled & chat-triggered tasks ------------------------------------
    SCHEDULED_TASK_UPDATED = "scheduled.task.updated",
    SCHEDULED_TASK_TRIGGERED = "scheduled.task.triggered",

    // -- Background jobs -----------------------------------------------------
    //
    // The terminal statuses are also reachable through [`background_job`],
    // which is what `background/jobs.rs` uses for its status-suffixed
    // publishes (`background.job.completed|failed|cancelled`).
    BACKGROUND_JOB_STARTED = "background.job.started",
    BACKGROUND_JOB_COMPLETED = "background.job.completed",
    BACKGROUND_JOB_FAILED = "background.job.failed",
    BACKGROUND_JOB_CANCELLED = "background.job.cancelled",

    // -- Canvas components ---------------------------------------------------
    //
    // `component.saved` is published by the harness after `component_save` (or
    // a direct write under `.haru/components/`); `component.deleted` by the
    // component store. The WebView names are `component-saved` and
    // `component-deleted`.
    COMPONENT_SAVED = "component.saved",
    COMPONENT_DELETED = "component.deleted",

    // -- Quality gate --------------------------------------------------------
    //
    // Emitted by `quality::events` from the ARK Quality Gate. `started` and
    // `completed` bracket one run; `violation` carries one actionable finding
    // (baselined debt is summarised in `completed`, not replayed one by one).
    // The WebView names are `quality-check-started`, `quality-check-completed`
    // and `quality-violation`.
    QUALITY_CHECK_STARTED = "quality.check.started",
    QUALITY_CHECK_COMPLETED = "quality.check.completed",
    QUALITY_VIOLATION = "quality.violation",

    // -- HARU application chrome ---------------------------------------------
    //
    // Namespaced with a colon rather than a dot, which is why the dot -> hyphen
    // rewrite leaves them alone: colons are legal in Tauri event names and are
    // load-bearing here.
    HARU_SEARCH_HITS = "haru:search.hits",
    HARU_SEARCH_PROGRESS = "haru:search.progress",
    /// First-run onboarding needs to open. WebView-only.
    HARU_FIRST_RUN = "haru:first-run",

    // -- Process / tooling telemetry -----------------------------------------
    //
    // Emitted directly on the `AppHandle` by the subsystems that own them; not
    // session-scoped, and never on the SSE stream.
    /// Main-process CPU / memory sample, polled by the status bar.
    SYS_METRICS = "sys-metrics",
    /// Raised just before a panic unwind, for the crash reporter.
    CRASH_IMMINENT = "crash-imminent",
    /// Memory-pressure warning from `resource_limiter`.
    RESOURCE_ALERT = "resource-alert",
    /// Multiplexed Debug Adapter Protocol channel: `{sessionId, event, body}`.
    DAP_EVENT = "dap-event",
    /// MCP server set changed on disk.
    MCP_RELOADED = "mcp-reloaded",
}

// -- Dynamic families --------------------------------------------------------
//
// Names carrying a per-entity suffix. They are not enumerable, so each gets a
// formatter plus an entry in `DYNAMIC_FAMILIES` for `to_bus_name`. The suffix
// is opaque (a pty session id, a chat message id, a monotonic task counter) and
// is copied through untouched.

/// `pty-data-{session_id}` — batched terminal output for the classic pty.
pub fn pty_data(session_id: &str) -> String {
    format!("pty-data-{}", session_id)
}

/// `pty-cwd-{session_id}` — OSC 7 working-directory change.
pub fn pty_cwd(session_id: &str) -> String {
    format!("pty-cwd-{}", session_id)
}

/// `pty-command-done-{session_id}` — OSC 133 `D` command marker.
pub fn pty_command_done(session_id: &str) -> String {
    format!("pty-command-done-{}", session_id)
}

/// `pilot-command-output-{message_id}` — incremental pilot output chunk.
pub fn pilot_command_output(message_id: &str) -> String {
    format!("pilot-command-output-{}", message_id)
}

/// `pilot-command-done-{message_id}` — terminal pilot result.
pub fn pilot_command_done(message_id: &str) -> String {
    format!("pilot-command-done-{}", message_id)
}

/// `terminal:output:{session_id}` — raw chunk for the Zed terminal.
pub fn terminal_output(session_id: &str) -> String {
    format!("terminal:output:{}", session_id)
}

/// `terminal-exited:{session_id}` — the reaper sweep found an exited terminal.
pub fn terminal_exited(session_id: &str) -> String {
    format!("terminal-exited:{}", session_id)
}

/// `orchestrator:{task_id}` — one multiplexed channel per orchestration run.
pub fn orchestrator(task_id: &str) -> String {
    format!("orchestrator:{}", task_id)
}

/// `session.subagent.{stage}` for `stage` in `started|progress|ended|failed`.
///
/// The dotted bus name; [`to_tauri_name`] turns it into the
/// `session-subagent-{stage}` name the frontend listens for.
pub fn session_subagent(stage: &str) -> String {
    format!("session.subagent.{}", stage)
}

/// `background.job.{status}` for a job status word.
pub fn background_job(status: &str) -> String {
    format!("background.job.{}", status)
}

/// `(tauri prefix, bus prefix)` for every dynamic family.
///
/// Only consulted by [`to_bus_name`], which must know which hyphenated segment
/// of a name is literal rather than a rewritten dot. The `session-subagent-` and
/// `background-job-` entries are the inverse of the dot -> hyphen rewrite.
const DYNAMIC_FAMILIES: &[(&str, &str)] = &[
    ("pty-data-", "pty-data-"),
    ("pty-cwd-", "pty-cwd-"),
    ("pty-command-done-", "pty-command-done-"),
    ("pilot-command-output-", "pilot-command-output-"),
    ("pilot-command-done-", "pilot-command-done-"),
    ("terminal:output:", "terminal:output:"),
    ("terminal-exited:", "terminal-exited:"),
    ("orchestrator:", "orchestrator:"),
    ("session-subagent-", "session.subagent."),
    ("background-job-", "background.job."),
];

// -- Name translation --------------------------------------------------------

/// Map a bus name onto the Tauri WebView event name.
///
/// This is the single definition of the rewrite that `event_bus::publish`
/// applies, and it is deliberately minimal: **only `.` becomes `-`**. Colons,
/// underscores and existing hyphens are all preserved, because
///
/// * `haru:search.hits` -> `haru:search-hits` (not `haru-search-hits`), and
/// * `agent-stream:error` -> `agent-stream:error` (its hyphen is literal).
///
/// Sanitising anything else would silently rename events the frontend already
/// subscribes to.
pub fn to_tauri_name(bus_name: &str) -> String {
    bus_name.replace('.', "-")
}

/// Map a Tauri WebView event name back onto its bus name.
///
/// [`to_tauri_name`] is not injective, so this is a registry lookup rather than
/// a blind `replace('-', ".")`:
///
/// 1. A registered name whose Tauri form equals the input wins. That is what
///    keeps `indexing-progress` from coming back as `indexing.progress` and
///    `agent-stream:error` from coming back as `agent.stream:error`.
/// 2. Otherwise the input is matched against the dynamic family prefixes, so
///    an unregistered `session-subagent-cancelled` still resolves.
/// 3. Otherwise every `-` is assumed to have been a rewritten dot.
pub fn to_bus_name(tauri_name: &str) -> String {
    for name in ALL {
        if to_tauri_name(name) == tauri_name {
            return (*name).to_string();
        }
    }
    for (tauri_prefix, bus_prefix) in DYNAMIC_FAMILIES {
        if let Some(rest) = tauri_name.strip_prefix(tauri_prefix) {
            return format!("{}{}", bus_prefix, rest);
        }
    }
    tauri_name.replace('-', ".")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{HashMap, HashSet};

    /// The rewrite is contract, not convenience: the frontend's `listen()`
    /// tables are written against the transformed strings.
    #[test]
    fn to_tauri_name_preserves_colons() {
        assert_eq!(to_tauri_name(HARU_SEARCH_HITS), "haru:search-hits");
        assert_eq!(to_tauri_name(HARU_SEARCH_PROGRESS), "haru:search-progress");
        assert_eq!(to_tauri_name(AGENT_STREAM_ERROR), "agent-stream:error");
    }

    #[test]
    fn to_tauri_name_replaces_dots_only() {
        assert_eq!(to_tauri_name(SESSION_TOOL_BLOCKED), "session-tool-blocked");
        assert_eq!(
            to_tauri_name(SESSION_SUBAGENT_STARTED),
            "session-subagent-started"
        );
        assert_eq!(to_tauri_name(SWARM_DAG_STARTED), "swarm-dag-started");
        assert_eq!(to_tauri_name(WORLD_SESSION_UPSERT), "world-session-upsert");
        assert_eq!(
            to_tauri_name(BACKGROUND_JOB_STARTED),
            "background-job-started"
        );
        // No dots: the name is passed through untouched.
        assert_eq!(to_tauri_name(INDEXING_PROGRESS), "indexing-progress");
        assert_eq!(to_tauri_name(DIAGNOSTICS_UPDATED), "diagnostics-updated");
        // The quality family follows the dotted protocol convention.
        assert_eq!(
            to_tauri_name(QUALITY_CHECK_STARTED),
            "quality-check-started"
        );
        assert_eq!(
            to_tauri_name(QUALITY_CHECK_COMPLETED),
            "quality-check-completed"
        );
        assert_eq!(to_tauri_name(QUALITY_VIOLATION), "quality-violation");
    }

    /// `ALL` is the protocol, so `to_bus_name` must be its exact inverse.
    #[test]
    fn every_registered_name_round_trips() {
        for name in ALL {
            let tauri = to_tauri_name(name);
            assert_eq!(
                to_bus_name(&tauri),
                *name,
                "{} -> {} did not round-trip",
                name,
                tauri
            );
        }
    }

    #[test]
    fn to_bus_name_resolves_dynamic_families() {
        assert_eq!(
            to_bus_name("session-subagent-started"),
            "session.subagent.started"
        );
        assert_eq!(
            to_bus_name("background-job-failed"),
            "background.job.failed"
        );
        assert_eq!(to_bus_name("pty-data-abc"), "pty-data-abc");
        assert_eq!(to_bus_name("pty-cwd-abc"), "pty-cwd-abc");
        assert_eq!(
            to_bus_name("pilot-command-output-42"),
            "pilot-command-output-42"
        );
        assert_eq!(to_bus_name("terminal:output:abc"), "terminal:output:abc");
        assert_eq!(to_bus_name("terminal-exited:abc"), "terminal-exited:abc");
        assert_eq!(to_bus_name("orchestrator:9"), "orchestrator:9");
        // A stage nobody registers still resolves through the family table.
        assert_eq!(
            to_bus_name("session-subagent-cancelled"),
            "session.subagent.cancelled"
        );
    }

    /// A duplicate would mean two consts claiming one name; `to_bus_name`
    /// would then silently pick the first and the registry would lie.
    #[test]
    fn all_has_no_duplicates() {
        let mut seen = HashSet::new();
        for name in ALL {
            assert!(seen.insert(*name), "duplicate event name in ALL: {}", name);
        }
    }

    /// Two distinct bus names must not collapse onto one Tauri name, or the
    /// WebView could not tell them apart.
    #[test]
    fn tauri_names_are_unique() {
        let mut seen: HashMap<String, &'static str> = HashMap::new();
        for name in ALL {
            let tauri = to_tauri_name(name);
            if let Some(prev) = seen.insert(tauri.clone(), name) {
                panic!("{} and {} both map onto Tauri name {}", prev, name, tauri);
            }
        }
    }

    #[test]
    fn dynamic_formatters_produce_the_documented_names() {
        assert_eq!(pty_data("s1"), "pty-data-s1");
        assert_eq!(pty_cwd("s1"), "pty-cwd-s1");
        assert_eq!(pty_command_done("s1"), "pty-command-done-s1");
        assert_eq!(pilot_command_output("42"), "pilot-command-output-42");
        assert_eq!(pilot_command_done("42"), "pilot-command-done-42");
        assert_eq!(terminal_output("s1"), "terminal:output:s1");
        assert_eq!(terminal_exited("s1"), "terminal-exited:s1");
        assert_eq!(orchestrator("9"), "orchestrator:9");
        assert_eq!(session_subagent("progress"), SESSION_SUBAGENT_PROGRESS);
        assert_eq!(background_job("failed"), BACKGROUND_JOB_FAILED);
    }
}
