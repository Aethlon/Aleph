//! Outgoing actions: the typed boundary between a kernel decision and the run
//! loop that performs it.

use super::signals::ProviderEventKind;
use super::state::TerminalOutcome;
use super::transition::Transition;

/// What the run loop should do next.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TurnAction {
    /// Settle as Stop. `plan_rejected` selects the user-facing abort reason.
    Stop { plan_rejected: bool },
    /// The wall-clock timeout expired.
    Timeout { limit_ms: u64 },
    /// One tools-disabled answer turn is due. `await_plan` preserves the
    /// existing order: the grace turn is consumed even when the plan gate then
    /// blocks the loop.
    BudgetGrace { await_plan: bool },
    /// The grace turn was already used.
    BudgetExhausted { max_turns: u64 },
    /// Hold the loop until the plan gate answers.
    AwaitPlan,
    /// Issue the next provider request.
    RunProvider,
    /// A provider stream event arrived. `first` ends the interruptible wait.
    ProviderStream {
        kind: ProviderEventKind,
        first: bool,
    },
    /// Back off `wait_secs` before retry `retry` (1-based).
    BackoffProvider {
        retry: usize,
        max_retries: usize,
        wait_secs: u64,
    },
    /// Execute the tool calls from the accepted response.
    RunTools,
    /// The tool batch settled; the next provider turn may begin.
    ToolBatchDone,
    /// Retry the provider request (transient failure or empty/blocked turn).
    RetryProvider,
    /// Compact and retry once after a context-overflow rejection.
    RecoverOverflow,
    /// Record this terminal outcome.
    Settle(TerminalOutcome),
    /// The run was already terminal; this is what is actually recorded.
    AlreadySettled(TerminalOutcome),
    /// Nothing to do.
    Idle,
}

/// What the run loop should do with a freshly drafted plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanProposalAction {
    /// No gate for this run: plan-first is not engaged, the plan failed, or an
    /// abort already won.
    Skip,
    /// Show the approval UI and hold the loop until the user answers.
    Await,
    /// Approve once without asking and continue the run.
    AutoApprove,
}

/// What the run loop should do after the goal gate checked a completed answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GoalGateAction {
    /// No goal, or the goal's DoD is satisfied: continue to completion.
    Proceed,
    /// The answer is incomplete: run another turn with this 1-based attempt.
    Continue { attempt: u32, max_attempts: u32 },
    /// The retries are spent: report incomplete rather than accepting success.
    SettleIncomplete,
    /// An explicit Stop raced the check: settle through the abort path.
    Aborted,
}

/// What the run loop should do after a verification pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerificationAction {
    /// No check was required.
    NotRequired,
    /// The check is green after this many repair cycles.
    Passed { cycles: u32 },
    /// There was nothing to check.
    Skipped { cycles: u32 },
    /// The check could not run; the completion may proceed.
    Unavailable,
    /// Repair is authorized for this 1-based cycle.
    Repair { cycle: u32, max_cycles: u32 },
    /// The repair budget is spent: settle the failure. `attempt` is the
    /// 1-based failed attempt for telemetry; the reported cycle is the cap.
    Exhausted { attempt: u32, max_cycles: u32 },
    /// An explicit Stop raced the check: settle through the abort path.
    Aborted,
}

/// The outcome kind a finalized run reports to telemetry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunOutcome {
    Completed,
    Cancelled,
    Error,
}

/// The memory milestone a finalized run reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemoryMilestone {
    None,
    TaskCompleted,
    /// The run ended without completing; the Stop/failure paths extract at
    /// their own site, so this is only reported when they do not.
    RunFinished,
}

/// The kernel's decision for an accepted assistant turn.
///
/// The run loop performs every side effect (events, persistence, telemetry,
/// memory); this only says which ones this path owns. Exactly one completion can
/// carry [`Self::finish_edge`], so a run can never emit two finish events.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletionDecision {
    pub transition: Transition,
    /// The outcome that won, when there is one to report.
    pub outcome: Option<TerminalOutcome>,
    /// Emit the finish/task-done edge (the completion won on this path).
    pub finish_edge: bool,
    /// Emit the single terminal edge for an outcome that won elsewhere.
    pub terminal_edge: bool,
    /// Keep the loop turning so the Stop path does its bookkeeping.
    pub continue_loop: bool,
    /// Telemetry outcome when this path closes the run.
    pub telemetry: Option<RunOutcome>,
    /// Write the episode record from this path.
    pub episode: bool,
    /// Memory extraction milestone.
    pub milestone: MemoryMilestone,
}

/// A transition plus the action it authorizes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decision {
    pub transition: Transition,
    pub action: TurnAction,
}

impl Decision {
    pub fn new(transition: Transition, action: TurnAction) -> Self {
        Self { transition, action }
    }
}
