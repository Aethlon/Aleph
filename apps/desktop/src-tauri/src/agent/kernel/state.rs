//! Kernel state: the small, inspectable summary of one agent run.
//!
//! This is intentionally data, not behaviour. The run loop owns the real
//! resources (history, tools, provider stream); the kernel owns only the
//! decision-relevant facts: where the run is, what it is waiting for, how much
//! budget it has spent, which signals are pending and whether it has settled.

use super::profile::KernelProfile;
use super::tools::{ToolBatch, ToolBatchObservation};
use super::{BudgetState, TurnBudget};

/// Which execution stage the run is in.
///
/// [`Phase`] names the stage; [`PendingAction`] names what the run waits for
/// inside it. They are two halves of one fact and always move together, so
/// neither can claim a stage the other left.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Phase {
    /// Waiting on / processing a model response.
    #[default]
    Provider,
    /// Executing the tool calls from the last response.
    Tools,
    /// Checking the changes the run made.
    Verifying,
    /// A terminal outcome has been recorded.
    Settled,
}

/// What the run is currently waiting to do inside [`Phase`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PendingAction {
    #[default]
    None,
    CallProvider,
    RunTools,
    WaitForPlan,
    Settle,
}

/// The plan-first gate as the kernel sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PlanGateState {
    /// No plan gate is involved in this run.
    #[default]
    Idle,
    /// The gate is waiting for the user.
    Pending,
    Approved,
    /// Approved automatically by the "Always approve plans" preference.
    AutoApproved,
    Rejected,
    Expired,
    /// The user aborted the run while the gate was open.
    Aborted,
}

/// The user's answer to the plan gate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanGateDecision {
    Approved,
    Rejected,
    Expired,
    /// An explicit Stop won; the run settles through the normal abort path.
    Aborted,
}

impl From<PlanGateDecision> for PlanGateState {
    fn from(decision: PlanGateDecision) -> Self {
        match decision {
            PlanGateDecision::Approved => PlanGateState::Approved,
            PlanGateDecision::Rejected => PlanGateState::Rejected,
            PlanGateDecision::Expired => PlanGateState::Expired,
            PlanGateDecision::Aborted => PlanGateState::Aborted,
        }
    }
}

/// Repair cycles allowed after a failed verification before the run settles.
pub const MAX_VERIFICATION_REPAIRS: u32 = 3;

/// Goal-check retries allowed before an incomplete answer is accepted.
pub const MAX_GOAL_CHECK_RETRIES: u32 = 1;

/// The goal gate's state: whether this thread has a goal and how often its
/// completion check was already retried.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GoalGateState {
    /// The thread this run belongs to has a goal with a Definition of Done.
    pub goal_present: bool,
    /// The last answer carried checked evidence for every DoD item.
    pub satisfied: bool,
    /// Goal-check retries already requested.
    pub retries: u32,
    /// The retry cap (the first answer plus `max_retries` more attempts).
    pub max_retries: u32,
    /// The cap was reached: the answer is accepted but reported incomplete.
    pub exhausted: bool,
}

impl Default for GoalGateState {
    fn default() -> Self {
        Self {
            goal_present: false,
            satisfied: false,
            retries: 0,
            max_retries: MAX_GOAL_CHECK_RETRIES,
            exhausted: false,
        }
    }
}

/// How the last verification pass ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VerificationOutcome {
    #[default]
    Pending,
    Passed,
    Skipped,
    Unavailable,
    Failed,
}

/// The verification gate's state: whether a check is due and how much of the
/// repair budget was already spent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VerificationState {
    /// The completion needs a check (the run changed files).
    pub checks_required: bool,
    /// Repair cycles already authorized.
    pub repair_cycles: u32,
    /// The repair cap.
    pub max_repair_cycles: u32,
    pub outcome: VerificationOutcome,
    /// The repair cap was reached: the next failed check settles the run.
    pub exhausted: bool,
}

impl Default for VerificationState {
    fn default() -> Self {
        Self {
            checks_required: false,
            repair_cycles: 0,
            max_repair_cycles: MAX_VERIFICATION_REPAIRS,
            outcome: VerificationOutcome::Pending,
            exhausted: false,
        }
    }
}

/// One terminal outcome for a run.
///
/// The session status, the live terminal event and the durable turn claim all
/// derive from this. An explicit Stop is [`TerminalOutcome::Stopped`], never a
/// failure, even when cancellation surfaces as an error from the provider, a
/// tool or an approval wait.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TerminalOutcome {
    Completed,
    Stopped {
        reason: Option<String>,
    },
    Failed(String),
    /// The turn budget ran out. It is a failure for the caller, but a distinct
    /// one so the transition record can say *why* the run ended.
    Exhausted(String),
}

impl TerminalOutcome {
    pub fn status(&self) -> &'static str {
        match self {
            TerminalOutcome::Completed => "completed",
            TerminalOutcome::Stopped { .. } => "aborted",
            TerminalOutcome::Failed(_) | TerminalOutcome::Exhausted(_) => "failed",
        }
    }

    pub fn finish(&self) -> &'static str {
        match self {
            TerminalOutcome::Completed => "stop",
            TerminalOutcome::Stopped { .. } => "aborted",
            TerminalOutcome::Failed(_) | TerminalOutcome::Exhausted(_) => "error",
        }
    }

    pub fn message(&self) -> Option<&str> {
        match self {
            TerminalOutcome::Failed(message) | TerminalOutcome::Exhausted(message) => Some(message),
            TerminalOutcome::Stopped { reason } => reason.as_deref(),
            TerminalOutcome::Completed => None,
        }
    }
}

/// Statuses that already represent a terminal run. A later emitter must not
/// rewrite one of these, which is what used to turn an abort into a failure.
pub fn is_terminal_status(status: &str) -> bool {
    matches!(
        status,
        "completed" | "failed" | "aborted" | "stopped" | "cancelled" | "canceled" | "interrupted"
    )
}

/// Statuses that mean "the user stopped it" rather than "it failed".
pub fn is_stopped_status(status: &str) -> bool {
    matches!(status, "aborted" | "stopped" | "cancelled" | "canceled")
}

/// Signals waiting to be consumed at a turn boundary.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PendingSignals {
    /// Newest user steer, if one arrived since the last turn.
    pub steer: Option<String>,
    /// An explicit Stop was observed.
    pub cancel: bool,
    /// A plan-gate answer is waiting.
    pub approval: Option<PlanGateDecision>,
    /// A child agent / delegated run reported a result.
    pub child_result: Option<String>,
    /// The run was asked to resume from durable state.
    pub resume: bool,
}

impl PendingSignals {
    pub fn is_empty(&self) -> bool {
        self.steer.is_none()
            && !self.cancel
            && self.approval.is_none()
            && self.child_result.is_none()
            && !self.resume
    }

    /// Drop the per-turn signals; cancel and resume are sticky.
    pub fn clear_turn(&mut self) {
        self.steer = None;
        self.approval = None;
        self.child_result = None;
    }
}

/// Ceiling on a provider-supplied `retry-after`, in seconds (15 minutes).
///
/// The shared schedule caps this at 600s; the Aleph taxonomy raises the kernel
/// projection to 15 minutes so a provider that honestly asks for a long
/// rate-limit wait is honoured, while an absurd value still cannot wedge a
/// session for a day.
pub const RETRY_AFTER_CAP_SECS: u64 = 900;

/// Total retry window for an unreachable host, in seconds (1 hour).
///
/// This is a *budget ceiling*, not a promise: the run deadline remains the
/// outer hard bound in the run loop, so the window only bites when the run's
/// own deadline is longer.
pub const UNREACHABLE_RETRY_WINDOW_SECS: u64 = 3_600;

/// Per-wait cap inside the unreachable-host window, in seconds.
pub const UNREACHABLE_RETRY_MAX_WAIT_SECS: u64 = 30;

/// Backoff policy for same-provider retries.
///
/// The kernel owns the *decision* (retry or not, and how long to wait); the run
/// loop only sleeps the returned delay. The values are supplied by the caller
/// from the shared `haru_runtime::retry::RetrySchedule`, so there is still one
/// policy in the tree, not two. The unreachable-host budgets are the constants
/// above (not fields) so existing two-field `RetryPolicy` literals keep
/// compiling; see [`RetryPolicy::unreachable_wait_secs`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetryPolicy {
    /// Delay in seconds for each same-provider retry.
    pub backoff_secs: &'static [u64],
    /// Ceiling on a provider-supplied `retry-after`.
    pub max_retry_after_secs: u64,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            backoff_secs: &[],
            max_retry_after_secs: 0,
        }
    }
}

impl RetryPolicy {
    /// Project the shared `haru_runtime` schedule into the kernel's policy.
    ///
    /// The schedule stays in `haru-runtime` (one policy for every loop); the
    /// kernel only needs the data to make the retry decision.
    pub fn from_schedule(schedule: haru_runtime::retry::RetrySchedule) -> Self {
        Self {
            backoff_secs: schedule.backoff_secs,
            // The taxonomy's 15-minute cap supersedes the shared schedule's
            // 600s (see `RETRY_AFTER_CAP_SECS`).
            max_retry_after_secs: RETRY_AFTER_CAP_SECS,
        }
    }

    /// Number of retries this policy allows after the first attempt.
    pub fn max_retries(&self) -> usize {
        self.backoff_secs.len()
    }

    /// Wait before retry `attempt` (0-based), or `None` when the schedule is
    /// exhausted. A provider `retry_after` raises the delay but is capped.
    pub fn wait_secs(&self, attempt: usize, retry_after: Option<u64>) -> Option<u64> {
        let base = *self.backoff_secs.get(attempt)?;
        Some(match retry_after {
            Some(seconds) => base.max(seconds.min(self.max_retry_after_secs)),
            None => base,
        })
    }

    /// Total unreachable-host retry window, in seconds.
    pub fn unreachable_window_secs(&self) -> u64 {
        UNREACHABLE_RETRY_WINDOW_SECS
    }

    /// Wait before an unreachable-host retry, or `None` once the total window
    /// is spent.
    ///
    /// `attempt` continues the ordinary backoff progression (2s/4s/8s, then
    /// doubling) and is hard-capped per wait at
    /// [`UNREACHABLE_RETRY_MAX_WAIT_SECS`]; a provider `retry_after` raises the
    /// wait but is capped at [`RETRY_AFTER_CAP_SECS`] first and then by the
    /// per-wait cap, so it can never stretch one wait past 30s here. The wait
    /// is also clipped to what is left of the window, and is at least 1s so a
    /// degenerate schedule cannot busy-loop. `elapsed_secs` is how long the
    /// unreachable retry sequence has already been running (waits and attempt
    /// durations included), which is what makes the window *total*.
    pub fn unreachable_wait_secs(
        &self,
        attempt: usize,
        elapsed_secs: u64,
        retry_after: Option<u64>,
    ) -> Option<u64> {
        if elapsed_secs >= UNREACHABLE_RETRY_WINDOW_SECS {
            return None;
        }
        let remaining = UNREACHABLE_RETRY_WINDOW_SECS - elapsed_secs;
        let base = if self.backoff_secs.is_empty() {
            (2u64 << attempt.min(4)).min(UNREACHABLE_RETRY_MAX_WAIT_SECS)
        } else if attempt < self.backoff_secs.len() {
            self.backoff_secs[attempt]
        } else {
            let mut doubled = *self.backoff_secs.last().unwrap_or(&2);
            for _ in (self.backoff_secs.len() - 1)..attempt {
                doubled = (doubled * 2).min(UNREACHABLE_RETRY_MAX_WAIT_SECS);
            }
            doubled
        };
        let asked = retry_after
            .map(|seconds| seconds.min(RETRY_AFTER_CAP_SECS))
            .unwrap_or(0);
        let wait = base.max(asked).min(UNREACHABLE_RETRY_MAX_WAIT_SECS).max(1);
        Some(wait.min(remaining))
    }
}

/// Provider-stage counters and the retry policy for the current request.
///
/// The run loop owns the request, the stream and the sleep; this holds only the
/// facts the provider decisions read: how many retries were spent, whether a
/// semantic event ended the interruptible wait, whether the one overflow
/// recovery was used, and how many blank turns were already nudged.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ProviderCounters {
    /// Retries already started for this request (0 = first attempt).
    pub attempt: usize,
    /// Same-provider retries allowed by the policy.
    pub max_retries: usize,
    /// Backoff for each retry and the cap on a provider `retry-after`.
    pub policy: RetryPolicy,
    /// A semantic stream event arrived, ending the safely-interruptible wait.
    pub stream_started: bool,
    /// The one compact-and-retry after a context overflow was already spent.
    pub overflow_recovered: bool,
    /// Consecutive blank turns already nudged.
    pub empty_turns: u32,
    /// Consecutive output-limit turns already continued.
    pub truncated_turns: u32,
}

impl ProviderCounters {
    /// Total attempts (first try + retries) the current policy allows.
    pub fn max_attempts(&self) -> usize {
        self.max_retries + 1
    }

    /// A new request inside the same turn: retries and the stream lifecycle
    /// reset, but the overflow recovery flag persists across the re-send.
    pub fn begin_request(&mut self, policy: RetryPolicy) {
        self.attempt = 0;
        self.max_retries = policy.max_retries();
        self.policy = policy;
        self.stream_started = false;
    }

    /// A new outer turn: the overflow recovery is available again.
    pub fn begin_turn(&mut self) {
        self.attempt = 0;
        self.stream_started = false;
        self.overflow_recovered = false;
    }
}

/// Counters the turn-budget decision reads.
///
/// `turn_budget` is the existing [`TurnBudget`] so there is exactly one grace
/// implementation; this struct only adds the counters the kernel records.
pub struct BudgetCounters {
    pub turns_used: u32,
    pub total_tokens: u64,
    pub elapsed_ms: u64,
    pub turn_budget: TurnBudget,
}

impl BudgetCounters {
    pub fn new(max_turns: Option<u64>) -> Self {
        Self {
            turns_used: 0,
            total_tokens: 0,
            elapsed_ms: 0,
            turn_budget: TurnBudget::new(max_turns),
        }
    }

    /// Classify the next turn, consuming the single grace turn when it is due.
    pub fn check(&mut self) -> BudgetState {
        self.turn_budget.check(self.turns_used as u64)
    }

    pub fn max_turns(&self) -> Option<u64> {
        self.turn_budget.max()
    }

    pub fn tools_disabled(&self) -> bool {
        self.turn_budget.tools_disabled()
    }

    pub fn grace_prompt(&self) -> String {
        self.turn_budget.grace_prompt()
    }
}

/// The kernel's whole view of a run.
pub struct KernelState {
    pub phase: Phase,
    /// Completed loop steps (provider turns + tool batches).
    pub step: u32,
    pub pending: PendingAction,
    pub terminal: Option<TerminalOutcome>,
    pub budget: BudgetCounters,
    pub signals: PendingSignals,
    pub plan: PlanGateState,
    /// Goal-gate counters for the thread contract.
    pub goal: GoalGateState,
    /// Verification-repair counters for the completion gate.
    pub verification: VerificationState,
    /// Provider-stage counters for the current turn.
    pub provider: ProviderCounters,
    /// The configuration this instance runs under (root or child).
    pub profile: KernelProfile,
    /// The live tool batch, if the tools stage is active.
    pub tool_batch: Option<ToolBatch>,
    /// The last finished batch's single result observation.
    pub last_tool_batch: Option<ToolBatchObservation>,
}

impl KernelState {
    pub fn new(max_turns: Option<u64>) -> Self {
        Self {
            phase: Phase::Provider,
            step: 0,
            pending: PendingAction::None,
            terminal: None,
            budget: BudgetCounters::new(max_turns),
            signals: PendingSignals::default(),
            plan: PlanGateState::Idle,
            goal: GoalGateState::default(),
            verification: VerificationState::default(),
            provider: ProviderCounters::default(),
            profile: KernelProfile::root(max_turns),
            tool_batch: None,
            last_tool_batch: None,
        }
    }

    /// A child instance: same state machine, narrowed configuration.
    pub fn with_profile(profile: KernelProfile) -> Self {
        let mut state = Self::new(profile.max_turns());
        state.profile = profile;
        state
    }

    pub fn max_turns(&self) -> Option<u64> {
        self.budget.max_turns()
    }

    pub fn tools_disabled(&self) -> bool {
        self.budget.tools_disabled()
    }

    pub fn grace_prompt(&self) -> String {
        self.budget.grace_prompt()
    }

    pub fn is_terminal(&self) -> bool {
        self.terminal.is_some()
    }

    /// Whether the run already ended: a terminal outcome is recorded or the
    /// Stop edge closed the stage. A settled run admits no further signal.
    pub fn is_settled(&self) -> bool {
        self.terminal.is_some() || matches!(self.phase, Phase::Settled)
    }
}

impl Default for KernelState {
    fn default() -> Self {
        Self::new(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_outcomes_map_to_the_existing_status_vocabulary() {
        assert_eq!(TerminalOutcome::Completed.status(), "completed");
        assert_eq!(TerminalOutcome::Completed.finish(), "stop");
        assert_eq!(
            TerminalOutcome::Stopped { reason: None }.status(),
            "aborted"
        );
        assert_eq!(
            TerminalOutcome::Stopped { reason: None }.finish(),
            "aborted"
        );
        assert_eq!(TerminalOutcome::Failed("x".into()).status(), "failed");
        assert_eq!(TerminalOutcome::Exhausted("x".into()).status(), "failed");
        assert_eq!(TerminalOutcome::Exhausted("x".into()).finish(), "error");
    }

    #[test]
    fn terminal_and_stopped_status_sets_are_distinct() {
        assert!(is_terminal_status("aborted"));
        assert!(is_terminal_status("failed"));
        assert!(is_terminal_status("completed"));
        assert!(!is_terminal_status("running"));
        assert!(is_stopped_status("aborted"));
        assert!(!is_stopped_status("failed"));
        assert!(!is_stopped_status("completed"));
    }

    #[test]
    fn budget_grants_one_grace_turn_then_exhausts() {
        let mut budget = BudgetCounters::new(Some(2));
        assert_eq!(budget.check(), BudgetState::Continue);
        budget.turns_used = 2;
        assert_eq!(budget.check(), BudgetState::Grace);
        assert!(budget.tools_disabled());
        assert_eq!(budget.check(), BudgetState::Exhausted);
    }

    #[test]
    fn an_unlimited_budget_never_exhausts() {
        let mut budget = BudgetCounters::new(None);
        budget.turns_used = 10_000;
        assert_eq!(budget.check(), BudgetState::Continue);
        assert!(!budget.tools_disabled());
    }

    #[test]
    fn plan_decisions_project_into_plan_state() {
        assert_eq!(
            PlanGateState::from(PlanGateDecision::Approved),
            PlanGateState::Approved
        );
        assert_eq!(
            PlanGateState::from(PlanGateDecision::Rejected),
            PlanGateState::Rejected
        );
        assert_eq!(
            PlanGateState::from(PlanGateDecision::Expired),
            PlanGateState::Expired
        );
        assert_eq!(
            PlanGateState::from(PlanGateDecision::Aborted),
            PlanGateState::Aborted
        );
    }

    #[test]
    fn a_fresh_state_is_not_terminal_and_has_no_pending_signals() {
        let state = KernelState::new(None);
        assert_eq!(state.phase, Phase::Provider);
        assert_eq!(state.pending, PendingAction::None);
        assert!(!state.is_terminal());
        assert!(!state.is_settled());
        assert!(state.signals.is_empty());
    }

    #[test]
    fn a_settled_state_is_terminal_or_on_the_stop_edge() {
        let mut state = KernelState::new(None);
        state.phase = Phase::Settled;
        assert!(state.is_settled());
        // The Stop edge settles the stage before the run loop records why.
        assert!(!state.is_terminal());

        let mut state = KernelState::new(None);
        state.terminal = Some(TerminalOutcome::Completed);
        assert!(state.is_settled());
        assert!(state.is_terminal());
    }

    #[test]
    fn clearing_turn_signals_keeps_cancel_and_resume() {
        let mut signals = PendingSignals {
            steer: Some("do this".into()),
            cancel: true,
            approval: Some(PlanGateDecision::Approved),
            child_result: Some("done".into()),
            resume: true,
        };
        signals.clear_turn();
        assert_eq!(signals.steer, None);
        assert_eq!(signals.approval, None);
        assert_eq!(signals.child_result, None);
        assert!(signals.cancel);
        assert!(signals.resume);
    }

    #[test]
    fn a_profiled_state_takes_its_budget_from_the_profile() {
        let profile = KernelProfile::child(
            "audit",
            "sub-agent-1",
            super::super::profile::KernelBudget::turns(2),
        );
        let mut state = KernelState::with_profile(profile.clone());
        assert_eq!(state.profile, profile);
        assert_eq!(state.max_turns(), Some(2));
        assert_eq!(state.budget.check(), BudgetState::Continue);
        state.budget.turns_used = 2;
        assert_eq!(state.budget.check(), BudgetState::Grace);
        assert_eq!(state.budget.check(), BudgetState::Exhausted);
    }

    #[test]
    fn the_retry_policy_projection_matches_the_shared_schedule() {
        let schedule = haru_runtime::retry::RetrySchedule::default();
        let policy = RetryPolicy::from_schedule(schedule);
        assert_eq!(policy.max_retries(), schedule.max_retries());
        for attempt in 0..=schedule.max_retries() {
            for retry_after in [None, Some(1), Some(30)] {
                assert_eq!(
                    policy.wait_secs(attempt, retry_after),
                    schedule.wait_secs(attempt, retry_after)
                );
            }
        }
        // The one intentional divergence: the taxonomy caps `retry-after` at
        // 15 minutes where the shared schedule caps it at 600s.
        assert_eq!(policy.max_retry_after_secs, RETRY_AFTER_CAP_SECS);
        assert_eq!(policy.wait_secs(2, Some(86_400)), Some(900));
    }

    #[test]
    fn unreachable_waits_double_to_the_per_wait_cap_inside_the_window() {
        let policy = RetryPolicy::from_schedule(haru_runtime::retry::RetrySchedule::default());
        let waits: Vec<u64> = (0..6)
            .map(|attempt| policy.unreachable_wait_secs(attempt, 0, None).unwrap())
            .collect();
        assert_eq!(waits, vec![2, 4, 8, 16, 30, 30]);
        // A provider delay raises the wait, but the 30s per-wait cap wins here.
        assert_eq!(policy.unreachable_wait_secs(0, 0, Some(20)), Some(20));
        assert_eq!(policy.unreachable_wait_secs(0, 0, Some(3_600)), Some(30));
        // The window is total: the last wait is clipped to what remains, and
        // a spent window ends the sequence.
        assert_eq!(policy.unreachable_wait_secs(9, 3_599, None), Some(1));
        assert_eq!(policy.unreachable_wait_secs(9, 3_600, None), None);
        assert_eq!(policy.unreachable_window_secs(), 3_600);
    }

    #[test]
    fn the_completion_gates_start_unspent() {
        let state = KernelState::default();
        assert!(!state.goal.goal_present);
        assert!(!state.goal.satisfied);
        assert_eq!(state.goal.retries, 0);
        assert_eq!(state.goal.max_retries, MAX_GOAL_CHECK_RETRIES);
        assert!(!state.goal.exhausted);
        assert!(!state.verification.checks_required);
        assert_eq!(state.verification.repair_cycles, 0);
        assert_eq!(
            state.verification.max_repair_cycles,
            MAX_VERIFICATION_REPAIRS
        );
        assert_eq!(state.verification.outcome, VerificationOutcome::Pending);
        assert!(!state.verification.exhausted);
    }
}
