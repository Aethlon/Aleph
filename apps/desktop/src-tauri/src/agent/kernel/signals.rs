//! Incoming signals: everything the run loop can tell the kernel.
//!
//! Signals are observations, not commands. The kernel turns them into a
//! [`super::dispatch::Decision`]; the run loop is the only thing that performs
//! side effects.

use super::state::TerminalOutcome;
use super::tools::ToolBatchObservation;
use super::BudgetState;

/// Facts at the top of a turn, before any provider or tool work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnStart {
    /// An explicit Stop is pending. The kernel latches it: a later turn start
    /// can never clear an observed cancellation.
    pub aborted: bool,
    pub plan_rejected: bool,
    pub elapsed_ms: u64,
    pub timeout_ms: u64,
    pub plan_pending: bool,
    /// Budget classification, filled in by the engine (it consumes the grace
    /// turn). `None` means the budget was not consulted because abort/timeout
    /// already outranked it.
    pub budget: Option<BudgetState>,
    pub turns_used: u32,
    pub total_tokens: u64,
}

impl TurnStart {
    pub fn deadline_reached(&self) -> bool {
        self.elapsed_ms >= self.timeout_ms
    }

    #[allow(clippy::too_many_arguments)]
    pub fn observe(
        aborted: bool,
        plan_rejected: bool,
        elapsed_ms: u64,
        timeout_ms: u64,
        plan_pending: bool,
        turns_used: u32,
        total_tokens: u64,
    ) -> Self {
        Self {
            aborted,
            plan_rejected,
            elapsed_ms,
            timeout_ms,
            plan_pending,
            budget: None,
            turns_used,
            total_tokens,
        }
    }
}

/// Where a failure was observed. Kept explicit so tests can state the boundary
/// they mean (provider wait, tool execution, approval) even though settlement is
/// the same for all of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureSite {
    Provider,
    Tool,
    Approval,
    Timeout,
    MaxTurns,
    NoProgress,
    EmptyTurn,
    Verification,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailureObservation {
    pub aborted: bool,
    pub site: FailureSite,
    pub error: String,
}

/// The semantic kind of one provider stream event.
///
/// The variants mirror what the wire actually delivered, because the first
/// event is telemetry ("the model started answering") and the run loop uses it
/// to end the safely-interruptible waiting window. `ToolDelta` and `ToolReady`
/// stay distinct: one is a fragment, the other a complete call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderEventKind {
    /// The request was issued.
    Started,
    Text,
    Reasoning,
    ToolDelta,
    ToolReady,
    Usage,
    Stop,
    Error,
}

impl ProviderEventKind {
    /// The stable wire name (also the legacy `first_event` telemetry value).
    pub fn as_str(self) -> &'static str {
        match self {
            ProviderEventKind::Started => "started",
            ProviderEventKind::Text => "text",
            ProviderEventKind::Reasoning => "reasoning",
            ProviderEventKind::ToolDelta => "tool_delta",
            ProviderEventKind::ToolReady => "tool_ready",
            ProviderEventKind::Usage => "usage",
            ProviderEventKind::Stop => "done",
            ProviderEventKind::Error => "error",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProviderEventObservation {
    pub kind: ProviderEventKind,
}

/// A provider request ended without a turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderErrorObservation {
    /// An explicit Stop raced the failure.
    pub aborted: bool,
    /// Re-sending the same request can succeed (transport, 429, 5xx, timeout).
    pub retryable: bool,
    /// The rejection is about context size, so a compacted request may fit.
    pub context_overflow: bool,
    pub message: String,
    /// Provider-supplied delay from a rate limit, if any.
    pub retry_after: Option<u64>,
}

/// A provider turn came back. Used to decide the provider/tools stage split.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderTurnObservation {
    pub aborted: bool,
    pub done: bool,
    pub tool_calls: usize,
    /// The model produced neither text nor a tool call.
    pub empty: bool,
    /// The provider stopped at its output-token limit.
    pub truncated: bool,
    /// The turn produced no runnable call and is not done (truncated envelope).
    pub blocked: bool,
}

/// A recoverable condition that needs a handoff rather than a settlement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecoveryKind {
    /// The provider/stage failure is transient.
    Retryable,
    /// The request was rejected for context size.
    ContextOverflow,
    /// The model returned an empty turn.
    EmptyTurn,
    /// The model returned no runnable call and is not done.
    BlockedTurn,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecoveryObservation {
    pub aborted: bool,
    pub kind: RecoveryKind,
    /// Whether the one overflow retry has already been spent.
    pub overflow_recovered: bool,
}

/// An accepted assistant turn reached finalization.
///
/// The run loop already made the one settlement attempt; the kernel decides
/// what that attempt means: whether this path owns the finish edge, whether it
/// must yield to the Stop path, which telemetry outcome closes the run and
/// which memory milestone it reached.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletionObservation {
    /// What the settlement attempt recorded. `None` means it recorded nothing:
    /// the run was already terminal, or an abort outranked the attempt.
    pub settled: Option<TerminalOutcome>,
    /// An explicit Stop is pending.
    pub aborted: bool,
    /// The status standing after the attempt, for reporting what won.
    pub recorded_status: Option<String>,
}

/// A terminal settlement attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettleObservation {
    pub desired: TerminalOutcome,
    pub aborted: bool,
    /// The session already has a terminal status.
    pub already_terminal: bool,
    /// The status currently recorded, for reporting what actually won.
    pub recorded_status: Option<String>,
}

/// A plan was drafted and is ready to be offered to the user.
///
/// This is the plan-first gate's input. It is deliberately all booleans: the
/// kernel decides *whether* the gate opens, auto-approves or is skipped, and
/// the run loop owns the UI, the persistence and the wait.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanProposalObservation {
    /// Plan-first is engaged for this run (Plan mode, explicit request or a
    /// large task). A normal task never opens the gate.
    pub plan_first: bool,
    /// The user's "Always approve plans" preference for this run.
    pub auto_approve: bool,
    /// An auto-approval already happened in this run. Auto-approval is
    /// one-shot: a later proposal (for example after a revision) is manual.
    pub auto_approved_once: bool,
    /// An explicit Stop raced the proposal. Abort always wins.
    pub aborted: bool,
    /// Drafting failed or produced no executable steps. A failed plan is never
    /// auto-approved.
    pub failed: bool,
    /// The plan contains a destructive or security-sensitive operation that
    /// requires explicit user consent.
    pub requires_explicit_consent: bool,
}

impl PlanProposalObservation {
    #[allow(clippy::too_many_arguments)]
    pub fn observe(
        plan_first: bool,
        auto_approve: bool,
        auto_approved_once: bool,
        aborted: bool,
        failed: bool,
        requires_explicit_consent: bool,
    ) -> Self {
        Self {
            plan_first,
            auto_approve,
            auto_approved_once,
            aborted,
            failed,
            requires_explicit_consent,
        }
    }
}

/// A completed answer reached the goal gate.
///
/// The thread goal and the deterministic `## Goal check` validator stay in the
/// run loop; the kernel only sees whether a goal exists and whether the
/// validator found the answer complete.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GoalCheckObservation {
    /// An explicit Stop raced the check. Abort always wins.
    pub aborted: bool,
    /// The thread has a goal with a Definition of Done.
    pub goal_present: bool,
    /// Every DoD item has checked evidence in the answer.
    pub satisfied: bool,
}

/// How a verification pass ended. Diagnostics stay in the run loop.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VerificationVerdict {
    /// No check ran (the run changed no files).
    #[default]
    NotRun,
    Passed,
    Skipped,
    Unavailable,
    Failed,
}

/// A verification pass finished (or was not required).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VerificationObservation {
    /// An explicit Stop raced the check. Abort always wins.
    pub aborted: bool,
    /// The completion needs a check (the run changed files).
    pub required: bool,
    pub verdict: VerificationVerdict,
}

/// Everything the kernel can observe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Observation {
    TurnStart(TurnStart),
    Failure(FailureObservation),
    ProviderEvent(ProviderEventObservation),
    ProviderError(ProviderErrorObservation),
    ProviderTurn(ProviderTurnObservation),
    Recovery(RecoveryObservation),
    Settle(SettleObservation),
    /// One completed tool batch, as a single result observation.
    ToolBatch(ToolBatchObservation),
}
