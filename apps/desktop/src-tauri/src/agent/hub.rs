//! Hub coordinator logic for Aleph Crew rooms.
//!
//! A hub is a coordinator conversation plus worker threads that share its
//! instructions, memory index and library. This module owns the pure decisions
//! the coordinator needs - plan identity, capacity, worker health, settlement
//! and recap text - so they can be tested without a database or a live room.
//! The room wiring in `crew_rooms` feeds observations in and applies the
//! returned actions.

/// One task a coordinator asks a hub to start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HubTaskSpec {
    pub key: String,
    pub title: String,
    pub task: String,
    pub context: String,
    pub kind: String,
}

/// Stable identity of one planned task inside one request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HubTaskIdentity {
    pub request_id: String,
    pub task_key: String,
    pub fingerprint: String,
}

/// What is already stored for this (request, key), if anything.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredHubTask {
    pub request_id: String,
    pub task_key: String,
    pub fingerprint: String,
    pub thread_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanAdmission {
    /// Nothing stored for this key: create it.
    New,
    /// Same request and same plan: return the stored cards, create nothing.
    Replay { thread_id: Option<String> },
    /// Same key, different plan: refuse instead of forking the work.
    Conflict(String),
}

/// Normalize a coordinator-proposed key: lowercase, spaces to `-`, only
/// `[a-z0-9-_]`, collapsed and capped.
pub fn normalize_task_key(raw: &str) -> String {
    let mut out = String::new();
    let mut last_dash = false;
    for ch in raw.trim().to_ascii_lowercase().chars() {
        let mapped = if ch.is_ascii_alphanumeric() || ch == '_' {
            last_dash = false;
            Some(ch)
        } else if matches!(ch, ' ' | '-' | '.' | '/' | '\\' | ':') {
            if last_dash {
                None
            } else {
                last_dash = true;
                Some('-')
            }
        } else {
            None
        };
        if let Some(ch) = mapped {
            out.push(ch);
            if out.len() >= 48 {
                break;
            }
        }
    }
    out.trim_matches('-').to_string()
}

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x1000_0000_01b3);
    }
    hash
}

fn push_field(hash_input: &mut Vec<u8>, value: &str) {
    hash_input.extend_from_slice(&(value.len() as u64).to_le_bytes());
    hash_input.extend_from_slice(value.as_bytes());
}

/// Deterministic fingerprint of a task's plan. Length-prefixed so field
/// boundaries are unambiguous.
pub fn task_fingerprint(spec: &HubTaskSpec) -> String {
    let mut input = Vec::new();
    for field in [
        spec.key.as_str(),
        spec.title.as_str(),
        spec.task.as_str(),
        spec.context.as_str(),
        spec.kind.as_str(),
    ] {
        push_field(&mut input, field);
    }
    format!("{:016x}", fnv1a64(&input))
}

impl HubTaskIdentity {
    pub fn for_task(request_id: &str, spec: &HubTaskSpec) -> Self {
        Self {
            request_id: request_id.trim().to_string(),
            task_key: normalize_task_key(&spec.key),
            fingerprint: task_fingerprint(spec),
        }
    }
}

/// Decide whether a planned task is new, a replay, or a conflicting reuse.
pub fn admit_task(existing: Option<&StoredHubTask>, incoming: &HubTaskIdentity) -> PlanAdmission {
    match existing {
        None => PlanAdmission::New,
        Some(stored)
            if stored.request_id == incoming.request_id
                && stored.fingerprint == incoming.fingerprint =>
        {
            PlanAdmission::Replay {
                thread_id: stored.thread_id.clone(),
            }
        }
        Some(stored)
            if stored.request_id == incoming.request_id && stored.task_key == incoming.task_key =>
        {
            PlanAdmission::Conflict(format!(
                "Task key '{}' already names a different task in this hub request.",
                incoming.task_key
            ))
        }
        Some(_) => PlanAdmission::New,
    }
}

/// Hub-local and shared mate capacity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HubCapacity {
    pub hub_limit: u32,
    pub global_limit: u32,
    pub hub_held: u32,
    pub global_held: u32,
}

impl HubCapacity {
    /// Free slots: the tighter of the hub's own cap and the shared mate cap.
    pub fn available(&self) -> u32 {
        self.hub_limit
            .saturating_sub(self.hub_held)
            .min(self.global_limit.saturating_sub(self.global_held))
    }
}

/// Health rules for one worker, in milliseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HealthRules {
    /// No session or first turn after this long: resend once.
    pub first_turn_ms: i64,
    /// No real activity for this long: nudge.
    pub idle_ms: i64,
    /// Still quiet this long after a nudge: interrupt and resend once.
    pub post_nudge_ms: i64,
    /// A single tool call this long: report, never interrupt.
    pub tool_ms: i64,
    /// Resends allowed before handing the thread to the person.
    pub max_resends: u32,
}

impl Default for HealthRules {
    fn default() -> Self {
        Self {
            first_turn_ms: 3 * 60_000,
            idle_ms: 10 * 60_000,
            post_nudge_ms: 5 * 60_000,
            tool_ms: 45 * 60_000,
            max_resends: 1,
        }
    }
}

/// What Synara/the server last observed about one worker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkerObservation {
    pub started_at_ms: i64,
    pub last_activity_ms: i64,
    pub turn_seen: bool,
    pub nudged_at_ms: Option<i64>,
    pub resends: u32,
    /// When the currently running tool call started, if one is running.
    pub in_tool_since_ms: Option<i64>,
    pub waiting_on_user: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HealthAction {
    None,
    /// The worker never started a turn: send its task again.
    ResendTask,
    /// Ask for a one-line status; never interrupts.
    Nudge,
    /// Interrupt the stuck turn and resend the task once.
    InterruptAndResend,
    /// Automatic recovery is used up: surface it and stop acting.
    MarkWaitingOnYou,
}

/// One health decision. A running tool call is never interrupted; a worker
/// that is already waiting on the person is left alone.
pub fn health_action(
    observation: &WorkerObservation,
    now_ms: i64,
    rules: &HealthRules,
) -> HealthAction {
    if observation.waiting_on_user {
        return HealthAction::None;
    }
    if !observation.turn_seen {
        if now_ms.saturating_sub(observation.started_at_ms) < rules.first_turn_ms {
            return HealthAction::None;
        }
        return if observation.resends < rules.max_resends {
            HealthAction::ResendTask
        } else {
            HealthAction::MarkWaitingOnYou
        };
    }
    if let Some(tool_started) = observation.in_tool_since_ms {
        return if now_ms.saturating_sub(tool_started) >= rules.tool_ms {
            HealthAction::Nudge
        } else {
            HealthAction::None
        };
    }
    if now_ms.saturating_sub(observation.last_activity_ms) < rules.idle_ms {
        return HealthAction::None;
    }
    match observation.nudged_at_ms {
        None => HealthAction::Nudge,
        Some(nudged) if now_ms.saturating_sub(nudged) < rules.post_nudge_ms => HealthAction::None,
        Some(_) if observation.resends < rules.max_resends => HealthAction::InterruptAndResend,
        Some(_) => HealthAction::MarkWaitingOnYou,
    }
}

/// Durable state of one hub worker item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HubItemState {
    Queued,
    Starting,
    Working,
    Waiting,
    Completed,
    Failed,
    Cancelled,
}

impl HubItemState {
    pub fn is_active(self) -> bool {
        matches!(self, Self::Queued | Self::Starting | Self::Working)
    }

    pub fn is_failed(self) -> bool {
        matches!(self, Self::Failed | Self::Cancelled)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HubOutcome {
    Completed,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HubSettlement {
    /// At least one worker, turn or onward report is still live.
    Working,
    /// A worker needs the person.
    Waiting,
    Settled {
        outcome: HubOutcome,
    },
}

/// Settle a hub request. `turn_running` is the coordinator's own wake turn;
/// `onward_open` is a child delegation that has not reported yet. The grace
/// window keeps a hub `Working` briefly after the last task ends so the
/// coordinator's roll-up wake can start before a recap is decided.
pub fn settle_hub(
    items: &[HubItemState],
    turn_running: bool,
    onward_open: bool,
    now_ms: i64,
    last_activity_ms: i64,
    grace_ms: i64,
) -> HubSettlement {
    if turn_running || onward_open || items.iter().any(|item| item.is_active()) {
        return HubSettlement::Working;
    }
    if items.contains(&HubItemState::Waiting) {
        return HubSettlement::Waiting;
    }
    if now_ms.saturating_sub(last_activity_ms) < grace_ms {
        return HubSettlement::Working;
    }
    let outcome = if !items.is_empty() && items.iter().all(|item| item.is_failed()) {
        HubOutcome::Failed
    } else {
        HubOutcome::Completed
    };
    HubSettlement::Settled { outcome }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecapMode {
    /// One recap for the whole request.
    PerRequest,
    /// One line per task.
    PerTask,
}

/// Stable id for a recap message, so a retry edits nothing and posts nothing
/// twice.
pub fn recap_message_id(hub_id: &str, request_id: &str, mode: RecapMode) -> String {
    let mode = match mode {
        RecapMode::PerRequest => "request",
        RecapMode::PerTask => "task",
    };
    let mut input = Vec::new();
    for field in [hub_id, request_id, mode] {
        push_field(&mut input, field);
    }
    format!("hub-recap:{:016x}", fnv1a64(&input))
}

/// Human recap text for a settled request. `items` is (title, state).
pub fn recap_text(items: &[(String, HubItemState)], mode: RecapMode) -> Option<String> {
    if items.is_empty() || items.iter().any(|(_, state)| state.is_active()) {
        return None;
    }
    match mode {
        RecapMode::PerTask => Some(
            items
                .iter()
                .map(|(title, state)| format!("{title}: {}", state_label(*state)))
                .collect::<Vec<_>>()
                .join("\n"),
        ),
        RecapMode::PerRequest => {
            let finished = items
                .iter()
                .filter(|(_, state)| *state == HubItemState::Completed)
                .count();
            let failed = items.iter().filter(|(_, state)| state.is_failed()).count();
            let waiting = items
                .iter()
                .filter(|(_, state)| *state == HubItemState::Waiting)
                .count();
            Some(format!(
                "{} thread{} done: {} finished, {} failed, {} waiting on you - {}",
                items.len(),
                if items.len() == 1 { "" } else { "s" },
                finished,
                failed,
                waiting,
                items
                    .iter()
                    .map(|(title, state)| format!("{title} ({})", state_label(*state)))
                    .collect::<Vec<_>>()
                    .join("; "),
            ))
        }
    }
}

fn state_label(state: HubItemState) -> &'static str {
    match state {
        HubItemState::Queued => "queued",
        HubItemState::Starting => "starting",
        HubItemState::Working => "working",
        HubItemState::Waiting => "waiting",
        HubItemState::Completed => "done",
        HubItemState::Failed => "failed",
        HubItemState::Cancelled => "cancelled",
    }
}

/// Shared hub context every turn in the hub carries.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HubContext {
    pub instructions: String,
    pub memory_index: String,
    pub library_dir: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HubRole {
    Coordinator,
    Worker,
}

pub const MAX_INSTRUCTIONS_CHARS: usize = 8_000;
pub const MAX_MEMORY_INDEX_CHARS: usize = 4_000;

fn bounded(text: &str, limit: usize) -> String {
    let trimmed = text.trim();
    if trimmed.len() <= limit {
        return trimmed.to_string();
    }
    let mut end = limit;
    while !trimmed.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &trimmed[..end])
}

/// Compose the shared context block for a hub turn.
///
/// Both roles get the hub's instructions and memory index; the library is a
/// path reference, never inlined. The coordinator additionally gets the
/// reminder that it directs rather than edits.
pub fn compose_turn_context(context: &HubContext, role: HubRole, brief: &str) -> String {
    let mut out = String::new();
    let instructions = bounded(&context.instructions, MAX_INSTRUCTIONS_CHARS);
    if !instructions.is_empty() {
        out.push_str("Hub instructions:\n");
        out.push_str(&instructions);
        out.push('\n');
    }
    let memory = bounded(&context.memory_index, MAX_MEMORY_INDEX_CHARS);
    if !memory.is_empty() {
        out.push_str("\nHub memory:\n");
        out.push_str(&memory);
        out.push('\n');
    }
    if let Some(dir) = context
        .library_dir
        .as_deref()
        .map(str::trim)
        .filter(|dir| !dir.is_empty())
    {
        out.push_str(&format!("\nHub library: {dir}\n"));
    }
    if role == HubRole::Coordinator {
        out.push_str(
            "\nYou are the hub coordinator: direct the work, do not write application code yourself.\n",
        );
    }
    if !brief.trim().is_empty() {
        out.push_str("\nRequest:\n");
        out.push_str(brief.trim());
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(key: &str, task: &str) -> HubTaskSpec {
        HubTaskSpec {
            key: key.to_string(),
            title: format!("Title {key}"),
            task: task.to_string(),
            context: "ctx".to_string(),
            kind: "edit".to_string(),
        }
    }

    #[test]
    fn task_keys_normalize_and_cap() {
        assert_eq!(normalize_task_key("  Login Fix "), "login-fix");
        assert_eq!(normalize_task_key("a//b::c"), "a-b-c");
        assert_eq!(normalize_task_key("???"), "");
        assert!(normalize_task_key(&"x".repeat(200)).len() <= 48);
    }

    #[test]
    fn fingerprints_are_stable_and_plan_sensitive() {
        let a = spec("api", "fix the endpoint");
        assert_eq!(task_fingerprint(&a), task_fingerprint(&a.clone()));
        let mut b = a.clone();
        b.task = "fix something else".to_string();
        assert_ne!(task_fingerprint(&a), task_fingerprint(&b));
    }

    #[test]
    fn admission_distinguishes_new_replay_and_conflict() {
        let incoming = HubTaskIdentity::for_task("req-1", &spec("api", "do it"));
        assert_eq!(admit_task(None, &incoming), PlanAdmission::New);

        let stored = StoredHubTask {
            request_id: incoming.request_id.clone(),
            task_key: incoming.task_key.clone(),
            fingerprint: incoming.fingerprint.clone(),
            thread_id: Some("thread-1".to_string()),
        };
        assert_eq!(
            admit_task(Some(&stored), &incoming),
            PlanAdmission::Replay {
                thread_id: Some("thread-1".to_string())
            }
        );

        let changed = HubTaskIdentity::for_task("req-1", &spec("api", "a different plan"));
        assert!(matches!(
            admit_task(Some(&stored), &changed),
            PlanAdmission::Conflict(_)
        ));

        // A different request with the same key is not the same task.
        let next_request = HubTaskIdentity::for_task("req-2", &spec("api", "do it"));
        assert_eq!(admit_task(Some(&stored), &next_request), PlanAdmission::New);
    }

    #[test]
    fn capacity_is_the_tighter_of_hub_and_global() {
        let capacity = HubCapacity {
            hub_limit: 8,
            global_limit: 12,
            hub_held: 3,
            global_held: 10,
        };
        // hub: 5 free, global: 2 free.
        assert_eq!(capacity.available(), 2);
        let full = HubCapacity {
            hub_limit: 3,
            global_limit: 12,
            hub_held: 3,
            global_held: 0,
        };
        assert_eq!(full.available(), 0);
    }

    fn observation() -> WorkerObservation {
        WorkerObservation {
            started_at_ms: 0,
            last_activity_ms: 0,
            turn_seen: true,
            nudged_at_ms: None,
            resends: 0,
            in_tool_since_ms: None,
            waiting_on_user: false,
        }
    }

    #[test]
    fn a_worker_that_never_starts_is_resent_once_then_escalated() {
        let rules = HealthRules::default();
        let mut obs = observation();
        obs.turn_seen = false;
        assert_eq!(
            health_action(&obs, rules.first_turn_ms - 1, &rules),
            HealthAction::None
        );
        assert_eq!(
            health_action(&obs, rules.first_turn_ms, &rules),
            HealthAction::ResendTask
        );
        obs.resends = 1;
        assert_eq!(
            health_action(&obs, rules.first_turn_ms + 1, &rules),
            HealthAction::MarkWaitingOnYou
        );
    }

    #[test]
    fn idle_worker_is_nudged_then_interrupted_once() {
        let rules = HealthRules::default();
        let obs = observation();
        assert_eq!(
            health_action(&obs, rules.idle_ms - 1, &rules),
            HealthAction::None
        );
        assert_eq!(
            health_action(&obs, rules.idle_ms, &rules),
            HealthAction::Nudge
        );

        let mut nudged = obs;
        nudged.nudged_at_ms = Some(rules.idle_ms);
        let after_nudge = rules.idle_ms + rules.post_nudge_ms;
        assert_eq!(
            health_action(&nudged, after_nudge, &rules),
            HealthAction::InterruptAndResend
        );

        nudged.resends = 1;
        assert_eq!(
            health_action(&nudged, after_nudge, &rules),
            HealthAction::MarkWaitingOnYou
        );
    }

    #[test]
    fn a_long_tool_is_reported_never_interrupted() {
        let rules = HealthRules::default();
        let mut obs = observation();
        obs.in_tool_since_ms = Some(0);
        obs.last_activity_ms = 0;
        assert_eq!(
            health_action(&obs, rules.tool_ms - 1, &rules),
            HealthAction::None
        );
        assert_eq!(
            health_action(&obs, rules.tool_ms, &rules),
            HealthAction::Nudge
        );
    }

    #[test]
    fn waiting_worker_is_left_alone() {
        let rules = HealthRules::default();
        let mut obs = observation();
        obs.waiting_on_user = true;
        obs.turn_seen = false;
        assert_eq!(
            health_action(&obs, i64::MAX / 2, &rules),
            HealthAction::None
        );
    }

    #[test]
    fn settlement_waits_for_turns_onward_reports_and_grace() {
        let done = [HubItemState::Completed, HubItemState::Failed];
        assert_eq!(
            settle_hub(&done, true, false, 100_000, 0, 60_000),
            HubSettlement::Working
        );
        assert_eq!(
            settle_hub(&done, false, true, 100_000, 0, 60_000),
            HubSettlement::Working
        );
        // Inside the grace window: still working.
        assert_eq!(
            settle_hub(&done, false, false, 30_000, 0, 60_000),
            HubSettlement::Working
        );
        assert_eq!(
            settle_hub(&done, false, false, 100_000, 0, 60_000),
            HubSettlement::Settled {
                outcome: HubOutcome::Completed
            }
        );
        let all_failed = [HubItemState::Failed, HubItemState::Cancelled];
        assert_eq!(
            settle_hub(&all_failed, false, false, 100_000, 0, 60_000),
            HubSettlement::Settled {
                outcome: HubOutcome::Failed
            }
        );
        let waiting = [HubItemState::Completed, HubItemState::Waiting];
        assert_eq!(
            settle_hub(&waiting, false, false, 100_000, 0, 60_000),
            HubSettlement::Waiting
        );
        let active = [HubItemState::Working];
        assert_eq!(
            settle_hub(&active, false, false, 100_000, 0, 60_000),
            HubSettlement::Working
        );
    }

    #[test]
    fn recap_ids_are_stable_per_hub_request_and_mode() {
        let a = recap_message_id("hub-1", "req-1", RecapMode::PerRequest);
        assert_eq!(a, recap_message_id("hub-1", "req-1", RecapMode::PerRequest));
        assert_ne!(a, recap_message_id("hub-1", "req-1", RecapMode::PerTask));
        assert_ne!(a, recap_message_id("hub-1", "req-2", RecapMode::PerRequest));
        assert!(a.starts_with("hub-recap:"));
    }

    #[test]
    fn recap_text_reports_each_outcome() {
        let items = vec![
            ("api".to_string(), HubItemState::Completed),
            ("ui".to_string(), HubItemState::Failed),
            ("docs".to_string(), HubItemState::Cancelled),
        ];
        let per_request = recap_text(&items, RecapMode::PerRequest).unwrap();
        assert!(per_request.contains("1 finished"), "{per_request}");
        assert!(per_request.contains("2 failed"), "{per_request}");
        let per_task = recap_text(&items, RecapMode::PerTask).unwrap();
        assert!(per_task.contains("api: done"), "{per_task}");
        assert!(per_task.contains("ui: failed"), "{per_task}");
        // Nothing to recap while work is active.
        assert!(recap_text(
            &[("x".to_string(), HubItemState::Working)],
            RecapMode::PerTask
        )
        .is_none());
        assert!(recap_text(&[], RecapMode::PerRequest).is_none());
    }

    #[test]
    fn shared_context_reaches_both_roles_and_is_bounded() {
        let context = HubContext {
            instructions: "Always run the focused tests.".to_string(),
            memory_index: "Prefers small diffs.".to_string(),
            library_dir: Some("C:/hub/library".to_string()),
        };
        let worker = compose_turn_context(&context, HubRole::Worker, "fix the API");
        assert!(worker.contains("Always run the focused tests."));
        assert!(worker.contains("Prefers small diffs."));
        assert!(worker.contains("C:/hub/library"));
        assert!(worker.contains("fix the API"));
        assert!(!worker.contains("hub coordinator"));

        let coordinator = compose_turn_context(&context, HubRole::Coordinator, "ship it");
        assert!(coordinator.contains("hub coordinator"));

        let huge = HubContext {
            instructions: "x".repeat(MAX_INSTRUCTIONS_CHARS + 100),
            memory_index: "y".repeat(MAX_MEMORY_INDEX_CHARS + 100),
            library_dir: None,
        };
        let bounded_context = compose_turn_context(&huge, HubRole::Worker, "");
        assert!(bounded_context.len() < MAX_INSTRUCTIONS_CHARS + MAX_MEMORY_INDEX_CHARS + 200);
        assert!(bounded_context.contains('…'));
    }
}
