//! Pure transitions: observation in, decision out.
//!
//! Nothing here reads a session, a database, a clock or a file. That is what
//! makes the kernel testable without the app, and it is why the run loop keeps
//! every side effect.

use super::dispatch::{
    CompletionDecision, Decision, GoalGateAction, MemoryMilestone, PlanProposalAction, RunOutcome,
    TurnAction, VerificationAction,
};
use super::signals::{
    CompletionObservation, FailureObservation, FailureSite, GoalCheckObservation, Observation,
    PlanProposalObservation, ProviderErrorObservation, ProviderEventKind, ProviderEventObservation,
    ProviderTurnObservation, RecoveryKind, RecoveryObservation, SettleObservation, TurnStart,
    VerificationObservation, VerificationVerdict,
};
use super::state::{is_stopped_status, KernelState, TerminalOutcome};
use super::tools::ToolBatchObservation;
use super::BudgetState;

/// Blank turns are nudged this many times before the run fails.
pub const MAX_EMPTY_TURN_RETRIES: u32 = 3;

/// Output-limit turns are continued this many times before the run fails.
pub const MAX_TRUNCATED_TURN_RETRIES: u32 = 2;

/// The failure recorded when a model keeps returning thinking-only turns.
pub const EMPTY_TURN_MESSAGE: &str =
    "Stopped: the model stopped returning tool calls or text after thinking.";

/// The failure recorded when a model keeps hitting the output-token limit.
pub const TRUNCATED_TURN_MESSAGE: &str =
    "Stopped: the model kept hitting its output token limit before producing a tool call or final answer.";

/// The named edge a decision took. Diagnostics and tests read this; the run
/// loop acts on [`TurnAction`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transition {
    /// An explicit Stop outranked a failure, completion, timeout or budget.
    AbortWins,
    Timeout,
    BudgetGrace,
    BudgetExhausted,
    AwaitPlan,
    PlanGate,
    /// A drafted plan is waiting for the user.
    PlanAwaiting,
    /// A drafted plan was auto-approved by the saved preference.
    PlanAutoApproved,
    /// No plan gate applies to this proposal.
    PlanSkipped,
    /// The thread has no goal, so the goal gate is a fast path.
    GoalAbsent,
    /// The goal's Definition of Done is satisfied by the answer.
    GoalSatisfied,
    /// The answer is incomplete; another turn was requested.
    GoalRetry,
    /// The goal-check retries are spent; the answer is accepted as incomplete.
    GoalExhausted,
    /// No verification check was required.
    VerificationNotRequired,
    VerificationPassed,
    VerificationSkipped,
    VerificationUnavailable,
    /// A failed check was given another repair turn.
    VerificationRepair,
    /// A failed check used the last repair cycle.
    VerificationExhausted,
    ProviderStage,
    /// A provider request was issued.
    ProviderStarted,
    /// The first semantic stream event ended the interruptible wait.
    ProviderStreaming,
    /// Text or reasoning arrived.
    ProviderText,
    /// A tool call fragment or a complete call arrived.
    ProviderToolUse,
    /// The provider stream reported completion.
    ProviderStop,
    /// The provider stream reported an error event.
    ProviderError,
    /// A non-terminal event (usage, later reasoning) arrived.
    ProviderEvent,
    /// The turn ended without tools and without a terminal settlement.
    ProviderDone,
    ToolsStage,
    /// A tool batch finished and its single observation was recorded.
    ToolBatchSettled,
    RetryProvider,
    RecoverOverflow,
    RecoverEmptyTurn,
    RecoverTruncatedTurn,
    RecoverBlockedTurn,
    SettleCompleted,
    SettleStopped,
    SettleFailed,
    SettleExhausted,
    AlreadySettled,
    Idle,
}

/// The single decision entry point.
pub fn decide(state: &KernelState, observation: &Observation) -> Decision {
    match observation {
        Observation::TurnStart(start) => decide_turn_start(state, start),
        Observation::Failure(failure) => decide_failure(failure),
        Observation::ProviderEvent(event) => decide_provider_event(state, event),
        Observation::ProviderError(error) => decide_provider_error(state, error),
        Observation::ProviderTurn(turn) => decide_provider_turn(state, turn),
        Observation::Recovery(recovery) => decide_recovery(recovery),
        Observation::Settle(settle) => decide_settlement(settle),
        Observation::ToolBatch(batch) => decide_tool_batch(batch),
    }
}

/// Top-of-turn precedence: abort, then timeout, then budget, then the plan
/// gate. This is exactly the order the run loop used before the extraction.
pub fn decide_turn_start(state: &KernelState, start: &TurnStart) -> Decision {
    if start.aborted {
        return Decision::new(
            Transition::AbortWins,
            TurnAction::Stop {
                plan_rejected: start.plan_rejected,
            },
        );
    }
    if start.deadline_reached() {
        return Decision::new(
            Transition::Timeout,
            TurnAction::Timeout {
                limit_ms: start.timeout_ms,
            },
        );
    }
    match start.budget.unwrap_or(BudgetState::Continue) {
        // Budget exhaustion outranks the plan gate in the current loop: the
        // grace turn is consumed before the gate is allowed to block.
        BudgetState::Exhausted => Decision::new(
            Transition::BudgetExhausted,
            TurnAction::BudgetExhausted {
                max_turns: state.max_turns().unwrap_or(0),
            },
        ),
        BudgetState::Grace => Decision::new(
            Transition::BudgetGrace,
            TurnAction::BudgetGrace {
                await_plan: start.plan_pending,
            },
        ),
        BudgetState::Continue if start.plan_pending => {
            Decision::new(Transition::AwaitPlan, TurnAction::AwaitPlan)
        }
        BudgetState::Continue => Decision::new(Transition::ProviderStage, TurnAction::RunProvider),
    }
}

/// The plan-first gate's decision for a freshly drafted plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlanProposalDecision {
    pub transition: Transition,
    pub action: PlanProposalAction,
}

/// Decide what a freshly drafted plan should do.
///
/// Precedence mirrors the turn gate: an abort always wins, a failed plan is
/// never offered, plan-first must be engaged, and auto-approval is one-shot and
/// never covers a destructive/security-sensitive plan. A plan that needs
/// explicit consent still opens the manual gate when auto-approval is on.
pub fn decide_plan_proposal(proposal: &PlanProposalObservation) -> PlanProposalDecision {
    if proposal.aborted {
        return PlanProposalDecision {
            transition: Transition::PlanSkipped,
            action: PlanProposalAction::Skip,
        };
    }
    if !proposal.plan_first || proposal.failed {
        return PlanProposalDecision {
            transition: Transition::PlanSkipped,
            action: PlanProposalAction::Skip,
        };
    }
    if proposal.auto_approve && !proposal.auto_approved_once && !proposal.requires_explicit_consent
    {
        return PlanProposalDecision {
            transition: Transition::PlanAutoApproved,
            action: PlanProposalAction::AutoApprove,
        };
    }
    PlanProposalDecision {
        transition: Transition::PlanAwaiting,
        action: PlanProposalAction::Await,
    }
}

/// The goal gate's decision for a completed answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GoalGateDecision {
    pub transition: Transition,
    pub action: GoalGateAction,
}

/// Decide whether a completed answer may settle or needs another turn.
///
/// Abort always wins. No goal (or a satisfied one) proceeds; an incomplete
/// answer is retried up to [`super::state::MAX_GOAL_CHECK_RETRIES`] times and
/// then rejected with an incomplete report. The deterministic goal check
/// itself stays in the run loop: the kernel only sees its verdict.
pub fn decide_goal_check(state: &KernelState, check: &GoalCheckObservation) -> GoalGateDecision {
    if check.aborted {
        return GoalGateDecision {
            transition: Transition::AbortWins,
            action: GoalGateAction::Aborted,
        };
    }
    if !check.goal_present {
        return GoalGateDecision {
            transition: Transition::GoalAbsent,
            action: GoalGateAction::Proceed,
        };
    }
    if check.satisfied {
        return GoalGateDecision {
            transition: Transition::GoalSatisfied,
            action: GoalGateAction::Proceed,
        };
    }
    if state.goal.retries < state.goal.max_retries {
        return GoalGateDecision {
            transition: Transition::GoalRetry,
            action: GoalGateAction::Continue {
                attempt: state.goal.retries + 1,
                max_attempts: state.goal.max_retries + 1,
            },
        };
    }
    GoalGateDecision {
        transition: Transition::GoalExhausted,
        action: GoalGateAction::SettleIncomplete,
    }
}

/// The verification gate's decision for a finished check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VerificationDecision {
    pub transition: Transition,
    pub action: VerificationAction,
}

/// Decide whether a completion may proceed, needs a repair turn, or settles.
///
/// Abort always wins, including against an exhausted repair budget. A missing
/// check is a fast path that touches no counters. The validators and their
/// diagnostics stay in the run loop; the kernel owns the bounded repair budget.
pub fn decide_verification(
    state: &KernelState,
    check: &VerificationObservation,
) -> VerificationDecision {
    if check.aborted {
        return VerificationDecision {
            transition: Transition::AbortWins,
            action: VerificationAction::Aborted,
        };
    }
    let cycles = state.verification.repair_cycles;
    let verdict = if check.required {
        check.verdict
    } else {
        VerificationVerdict::NotRun
    };
    match verdict {
        VerificationVerdict::NotRun => VerificationDecision {
            transition: Transition::VerificationNotRequired,
            action: VerificationAction::NotRequired,
        },
        VerificationVerdict::Passed => VerificationDecision {
            transition: Transition::VerificationPassed,
            action: VerificationAction::Passed { cycles },
        },
        VerificationVerdict::Skipped => VerificationDecision {
            transition: Transition::VerificationSkipped,
            action: VerificationAction::Skipped { cycles },
        },
        VerificationVerdict::Unavailable => VerificationDecision {
            transition: Transition::VerificationUnavailable,
            action: VerificationAction::Unavailable,
        },
        VerificationVerdict::Failed if cycles < state.verification.max_repair_cycles => {
            VerificationDecision {
                transition: Transition::VerificationRepair,
                action: VerificationAction::Repair {
                    cycle: cycles + 1,
                    max_cycles: state.verification.max_repair_cycles,
                },
            }
        }
        VerificationVerdict::Failed => VerificationDecision {
            transition: Transition::VerificationExhausted,
            action: VerificationAction::Exhausted {
                attempt: cycles + 1,
                max_cycles: state.verification.max_repair_cycles,
            },
        },
    }
}

/// A failure exit. An abort that raced it always wins; a turn-budget failure is
/// distinguished from a provider/tool failure only after that.
pub fn classify_failure(failure: &FailureObservation) -> TerminalOutcome {
    if failure.aborted {
        TerminalOutcome::Stopped { reason: None }
    } else if failure.site == FailureSite::MaxTurns {
        TerminalOutcome::Exhausted(failure.error.clone())
    } else {
        TerminalOutcome::Failed(failure.error.clone())
    }
}

fn decide_failure(failure: &FailureObservation) -> Decision {
    match classify_failure(failure) {
        TerminalOutcome::Stopped { .. } => Decision::new(
            Transition::AbortWins,
            TurnAction::Stop {
                plan_rejected: false,
            },
        ),
        TerminalOutcome::Exhausted(message) => Decision::new(
            Transition::SettleExhausted,
            TurnAction::Settle(TerminalOutcome::Exhausted(message)),
        ),
        TerminalOutcome::Failed(message) => Decision::new(
            Transition::SettleFailed,
            TurnAction::Settle(TerminalOutcome::Failed(message)),
        ),
        TerminalOutcome::Completed => Decision::new(
            Transition::SettleCompleted,
            TurnAction::Settle(TerminalOutcome::Completed),
        ),
    }
}

/// One provider stream event. The first semantic event ends the
/// safely-interruptible waiting window; the run loop uses `first` for exactly
/// the telemetry and steer-preemption decision it used to make inline.
pub fn decide_provider_event(state: &KernelState, event: &ProviderEventObservation) -> Decision {
    if event.kind == ProviderEventKind::Started {
        return Decision::new(Transition::ProviderStarted, TurnAction::RunProvider);
    }
    let first = !state.provider.stream_started;
    let transition = match event.kind {
        ProviderEventKind::Started => Transition::ProviderStarted,
        ProviderEventKind::Text => Transition::ProviderText,
        ProviderEventKind::Reasoning | ProviderEventKind::Usage => Transition::ProviderEvent,
        ProviderEventKind::ToolDelta | ProviderEventKind::ToolReady => Transition::ProviderToolUse,
        ProviderEventKind::Stop => Transition::ProviderStop,
        ProviderEventKind::Error => Transition::ProviderError,
    };
    Decision::new(
        transition,
        TurnAction::ProviderStream {
            kind: event.kind,
            first,
        },
    )
}

/// A failed provider request. The order is the production order: an abort that
/// raced the failure wins, then a retryable failure backs off within the
/// bounded schedule, then a context overflow gets its one compact-and-retry,
/// and only then does the error settle.
pub fn decide_provider_error(state: &KernelState, error: &ProviderErrorObservation) -> Decision {
    if error.aborted {
        return Decision::new(
            Transition::AbortWins,
            TurnAction::Stop {
                plan_rejected: false,
            },
        );
    }
    if error.retryable {
        if let Some(wait_secs) = state
            .provider
            .policy
            .wait_secs(state.provider.attempt, error.retry_after)
        {
            return Decision::new(
                Transition::RetryProvider,
                TurnAction::BackoffProvider {
                    retry: state.provider.attempt + 1,
                    max_retries: state.provider.max_retries,
                    wait_secs,
                },
            );
        }
    }
    if error.context_overflow && !state.provider.overflow_recovered {
        return Decision::new(Transition::RecoverOverflow, TurnAction::RecoverOverflow);
    }
    Decision::new(
        Transition::SettleFailed,
        TurnAction::Settle(TerminalOutcome::Failed(error.message.clone())),
    )
}

/// Provider stage versus tools stage. A completion ends the provider stage
/// (goal gating and verification still follow); a response with calls moves to
/// tools; an empty or blocked response is a bounded recovery handoff.
pub fn decide_provider_turn(state: &KernelState, turn: &ProviderTurnObservation) -> Decision {
    if turn.aborted {
        return Decision::new(
            Transition::AbortWins,
            TurnAction::Stop {
                plan_rejected: false,
            },
        );
    }
    if turn.empty && turn.truncated {
        if state.provider.truncated_turns < MAX_TRUNCATED_TURN_RETRIES {
            return Decision::new(Transition::RecoverTruncatedTurn, TurnAction::RetryProvider);
        }
        return Decision::new(
            Transition::SettleFailed,
            TurnAction::Settle(TerminalOutcome::Failed(TRUNCATED_TURN_MESSAGE.into())),
        );
    }
    if turn.empty {
        if state.provider.empty_turns < MAX_EMPTY_TURN_RETRIES {
            return Decision::new(Transition::RecoverEmptyTurn, TurnAction::RetryProvider);
        }
        return Decision::new(
            Transition::SettleFailed,
            TurnAction::Settle(TerminalOutcome::Failed(EMPTY_TURN_MESSAGE.into())),
        );
    }
    if turn.blocked {
        return Decision::new(Transition::RecoverBlockedTurn, TurnAction::RetryProvider);
    }
    if turn.tool_calls > 0 {
        return Decision::new(Transition::ToolsStage, TurnAction::RunTools);
    }
    if turn.truncated {
        if state.provider.truncated_turns < MAX_TRUNCATED_TURN_RETRIES {
            return Decision::new(Transition::RecoverTruncatedTurn, TurnAction::RetryProvider);
        }
        return Decision::new(
            Transition::SettleFailed,
            TurnAction::Settle(TerminalOutcome::Failed(TRUNCATED_TURN_MESSAGE.into())),
        );
    }
    Decision::new(Transition::ProviderDone, TurnAction::Idle)
}

/// Retry/recovery handoff. Abort still wins; an already-recovered overflow does
/// not loop forever.
pub fn decide_recovery(recovery: &RecoveryObservation) -> Decision {
    if recovery.aborted {
        return Decision::new(
            Transition::AbortWins,
            TurnAction::Stop {
                plan_rejected: false,
            },
        );
    }
    match recovery.kind {
        RecoveryKind::ContextOverflow if !recovery.overflow_recovered => {
            Decision::new(Transition::RecoverOverflow, TurnAction::RecoverOverflow)
        }
        RecoveryKind::ContextOverflow => {
            Decision::new(Transition::RetryProvider, TurnAction::RetryProvider)
        }
        RecoveryKind::Retryable | RecoveryKind::EmptyTurn | RecoveryKind::BlockedTurn => {
            Decision::new(Transition::RetryProvider, TurnAction::RetryProvider)
        }
    }
}

/// A finished tool batch. The batch has already decided what ran, what was
/// cancelled and what was refused; the kernel only closes the tools stage.
pub fn decide_tool_batch(_batch: &ToolBatchObservation) -> Decision {
    Decision::new(Transition::ToolBatchSettled, TurnAction::ToolBatchDone)
}

/// Terminal settlement: the first outcome wins, and an abort outranks any
/// completion or failure that races it.
pub fn resolve_terminal(aborted: bool, desired: TerminalOutcome) -> TerminalOutcome {
    if aborted {
        match desired {
            TerminalOutcome::Stopped { .. } => desired,
            TerminalOutcome::Completed
            | TerminalOutcome::Failed(_)
            | TerminalOutcome::Exhausted(_) => TerminalOutcome::Stopped { reason: None },
        }
    } else {
        desired
    }
}

/// What to report when a settlement attempt finds the run already terminal.
///
/// The recorded status is the truth, so a late attempt can never report a
/// completion over a recorded stop (or the reverse). `aborted` only decides
/// when no terminal status is recorded.
pub fn reported_settlement(
    aborted: bool,
    recorded_status: Option<&str>,
    desired: TerminalOutcome,
) -> TerminalOutcome {
    match recorded_status {
        Some(status) if is_stopped_status(status) => TerminalOutcome::Stopped { reason: None },
        Some("completed") => TerminalOutcome::Completed,
        _ if aborted => TerminalOutcome::Stopped { reason: None },
        _ => desired,
    }
}

/// Finalize an accepted assistant turn.
///
/// The settlement attempt already happened exactly once (or was skipped
/// because an abort outranked it). This decides what follows: the finish edge
/// for a completion that won, the terminal edge for an outcome that won
/// elsewhere, or a handoff to the Stop path. Abort precedence is preserved for
/// an unsettled attempt: a pending Stop never lets the finish edge run. Once
/// an outcome is recorded, it is reported even if a Stop arrived after it.
pub fn decide_completion(observation: &CompletionObservation) -> CompletionDecision {
    match &observation.settled {
        Some(TerminalOutcome::Completed) => CompletionDecision {
            transition: Transition::SettleCompleted,
            outcome: Some(TerminalOutcome::Completed),
            finish_edge: true,
            terminal_edge: false,
            continue_loop: false,
            telemetry: Some(RunOutcome::Completed),
            episode: true,
            milestone: MemoryMilestone::TaskCompleted,
        },
        Some(outcome) => CompletionDecision {
            transition: match outcome {
                TerminalOutcome::Stopped { .. } => Transition::SettleStopped,
                TerminalOutcome::Failed(_) => Transition::SettleFailed,
                TerminalOutcome::Exhausted(_) => Transition::SettleExhausted,
                TerminalOutcome::Completed => Transition::SettleCompleted,
            },
            outcome: Some(outcome.clone()),
            finish_edge: false,
            terminal_edge: true,
            // A Stop that raced the completion still owns the final
            // bookkeeping at the top of the loop.
            continue_loop: observation.aborted,
            telemetry: None,
            episode: false,
            milestone: MemoryMilestone::None,
        },
        // An abort outranked the attempt: the Stop path settles and records.
        None if observation.aborted => CompletionDecision {
            transition: Transition::AbortWins,
            outcome: None,
            finish_edge: false,
            terminal_edge: false,
            continue_loop: true,
            telemetry: None,
            episode: false,
            milestone: MemoryMilestone::None,
        },
        // Already terminal: never emit a second finish edge.
        None => CompletionDecision {
            transition: Transition::AlreadySettled,
            outcome: None,
            finish_edge: false,
            terminal_edge: false,
            continue_loop: false,
            telemetry: None,
            episode: false,
            milestone: MemoryMilestone::None,
        },
    }
}

pub fn decide_settlement(settle: &SettleObservation) -> Decision {
    if settle.already_terminal {
        let reported = reported_settlement(
            settle.aborted,
            settle.recorded_status.as_deref(),
            settle.desired.clone(),
        );
        return Decision::new(
            Transition::AlreadySettled,
            TurnAction::AlreadySettled(reported),
        );
    }
    let resolved = resolve_terminal(settle.aborted, settle.desired.clone());
    let transition = match &resolved {
        TerminalOutcome::Completed => Transition::SettleCompleted,
        TerminalOutcome::Stopped { .. } => Transition::SettleStopped,
        TerminalOutcome::Failed(_) => Transition::SettleFailed,
        TerminalOutcome::Exhausted(_) => Transition::SettleExhausted,
    };
    Decision::new(transition, TurnAction::Settle(resolved))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::kernel::dispatch::PlanProposalAction;
    use crate::agent::kernel::signals::PlanProposalObservation;
    use crate::agent::kernel::state::{BudgetCounters, KernelState};

    fn turn_start() -> TurnStart {
        TurnStart::observe(false, false, 0, 1_000, false, 0, 0)
    }

    fn action(decision: &Decision) -> &TurnAction {
        &decision.action
    }

    #[test]
    fn abort_outranks_timeout_budget_and_plan() {
        let state = KernelState::new(Some(1));
        let start = TurnStart {
            aborted: true,
            plan_rejected: true,
            elapsed_ms: 99_999,
            timeout_ms: 1,
            plan_pending: true,
            budget: Some(BudgetState::Exhausted),
            turns_used: 5,
            total_tokens: 10,
        };
        let decision = decide(&state, &Observation::TurnStart(start));
        assert_eq!(decision.transition, Transition::AbortWins);
        assert_eq!(
            action(&decision),
            &TurnAction::Stop {
                plan_rejected: true
            }
        );
    }

    #[test]
    fn no_inference_admission_at_the_deadline() {
        let state = KernelState::new(None);
        let mut start = turn_start();
        start.elapsed_ms = start.timeout_ms - 1;
        assert_eq!(
            decide_turn_start(&state, &start).transition,
            Transition::ProviderStage
        );
        start.elapsed_ms += 1;
        assert_eq!(
            decide_turn_start(&state, &start).transition,
            Transition::Timeout
        );
    }

    #[test]
    fn timeout_outranks_budget_and_plan() {
        let state = KernelState::new(Some(1));
        let start = TurnStart {
            aborted: false,
            plan_rejected: false,
            elapsed_ms: 1_001,
            timeout_ms: 1_000,
            plan_pending: true,
            budget: Some(BudgetState::Exhausted),
            turns_used: 5,
            total_tokens: 0,
        };
        let decision = decide(&state, &Observation::TurnStart(start));
        assert_eq!(decision.transition, Transition::Timeout);
        assert_eq!(action(&decision), &TurnAction::Timeout { limit_ms: 1_000 });
    }

    #[test]
    fn budget_exhaustion_outranks_a_pending_plan() {
        let state = KernelState::new(Some(3));
        let mut start = turn_start();
        start.plan_pending = true;
        start.budget = Some(BudgetState::Exhausted);
        let decision = decide(&state, &Observation::TurnStart(start));
        assert_eq!(decision.transition, Transition::BudgetExhausted);
        assert_eq!(
            action(&decision),
            &TurnAction::BudgetExhausted { max_turns: 3 }
        );
    }

    #[test]
    fn a_grace_turn_still_waits_for_a_pending_plan() {
        let state = KernelState::new(Some(3));
        let mut start = turn_start();
        start.plan_pending = true;
        start.budget = Some(BudgetState::Grace);
        let decision = decide(&state, &Observation::TurnStart(start));
        assert_eq!(decision.transition, Transition::BudgetGrace);
        assert_eq!(
            action(&decision),
            &TurnAction::BudgetGrace { await_plan: true }
        );
    }

    #[test]
    fn plan_gate_holds_the_loop_when_under_budget() {
        let state = KernelState::new(None);
        let mut start = turn_start();
        start.plan_pending = true;
        start.budget = Some(BudgetState::Continue);
        let decision = decide(&state, &Observation::TurnStart(start));
        assert_eq!(decision.transition, Transition::AwaitPlan);
        assert_eq!(action(&decision), &TurnAction::AwaitPlan);
    }

    fn proposal() -> PlanProposalObservation {
        PlanProposalObservation::observe(true, false, false, false, false, false)
    }

    #[test]
    fn a_normal_task_never_opens_the_plan_gate() {
        let mut p = proposal();
        p.plan_first = false;
        assert_eq!(decide_plan_proposal(&p).action, PlanProposalAction::Skip);
    }

    #[test]
    fn a_plan_first_task_opens_the_gate_by_default() {
        let decision = decide_plan_proposal(&proposal());
        assert_eq!(decision.transition, Transition::PlanAwaiting);
        assert_eq!(decision.action, PlanProposalAction::Await);
    }

    #[test]
    fn always_approve_auto_approves_a_new_plan_once() {
        let mut p = proposal();
        p.auto_approve = true;
        let first = decide_plan_proposal(&p);
        assert_eq!(first.transition, Transition::PlanAutoApproved);
        assert_eq!(first.action, PlanProposalAction::AutoApprove);

        // One-shot: after the first auto-approval a later proposal is manual.
        p.auto_approved_once = true;
        assert_eq!(decide_plan_proposal(&p).action, PlanProposalAction::Await);
    }

    #[test]
    fn an_abort_or_failed_plan_is_never_auto_approved() {
        let mut p = proposal();
        p.auto_approve = true;
        p.aborted = true;
        assert_eq!(decide_plan_proposal(&p).action, PlanProposalAction::Skip);

        p.aborted = false;
        p.failed = true;
        assert_eq!(decide_plan_proposal(&p).action, PlanProposalAction::Skip);
    }

    #[test]
    fn a_destructive_plan_still_requires_explicit_consent() {
        let mut p = proposal();
        p.auto_approve = true;
        p.requires_explicit_consent = true;
        let decision = decide_plan_proposal(&p);
        assert_eq!(decision.transition, Transition::PlanAwaiting);
        assert_eq!(decision.action, PlanProposalAction::Await);
    }

    #[test]
    fn no_guard_fires_enters_the_provider_stage() {
        let state = KernelState::new(None);
        let mut start = turn_start();
        start.budget = Some(BudgetState::Continue);
        let decision = decide(&state, &Observation::TurnStart(start));
        assert_eq!(decision.transition, Transition::ProviderStage);
        assert_eq!(action(&decision), &TurnAction::RunProvider);
    }

    #[test]
    fn an_abort_racing_a_completion_settles_stopped() {
        let settle = SettleObservation {
            desired: TerminalOutcome::Completed,
            aborted: true,
            already_terminal: false,
            recorded_status: Some("running".into()),
        };
        let decision = decide(&KernelState::default(), &Observation::Settle(settle));
        assert_eq!(decision.transition, Transition::SettleStopped);
        assert_eq!(
            action(&decision),
            &TurnAction::Settle(TerminalOutcome::Stopped { reason: None })
        );
    }

    #[test]
    fn completion_is_finalized_once_and_an_abort_never_finishes() {
        let completed = decide_completion(&CompletionObservation {
            settled: Some(TerminalOutcome::Completed),
            aborted: false,
            recorded_status: Some("running".into()),
        });
        assert_eq!(completed.transition, Transition::SettleCompleted);
        assert!(completed.finish_edge);
        assert!(!completed.terminal_edge);
        assert_eq!(completed.telemetry, Some(RunOutcome::Completed));
        assert!(completed.episode);
        assert_eq!(completed.milestone, MemoryMilestone::TaskCompleted);

        let stopped = decide_completion(&CompletionObservation {
            settled: Some(TerminalOutcome::Stopped { reason: None }),
            aborted: true,
            recorded_status: Some("aborted".into()),
        });
        assert_eq!(stopped.transition, Transition::SettleStopped);
        assert!(stopped.terminal_edge);
        assert!(stopped.continue_loop);
        assert!(!stopped.finish_edge);
        assert!(stopped.telemetry.is_none());

        let aborted = decide_completion(&CompletionObservation {
            settled: None,
            aborted: true,
            recorded_status: None,
        });
        assert_eq!(aborted.transition, Transition::AbortWins);
        assert!(aborted.continue_loop);

        let late = decide_completion(&CompletionObservation {
            settled: None,
            aborted: false,
            recorded_status: Some("completed".into()),
        });
        assert_eq!(late.transition, Transition::AlreadySettled);
        assert!(!late.finish_edge);
        assert!(!late.terminal_edge);
        assert!(late.telemetry.is_none());
    }

    #[test]
    fn an_abort_racing_a_failure_settles_stopped() {
        for site in [FailureSite::Provider, FailureSite::Tool] {
            let failure = FailureObservation {
                aborted: true,
                site,
                error: "boom".into(),
            };
            let decision = decide(&KernelState::default(), &Observation::Failure(failure));
            assert_eq!(decision.transition, Transition::AbortWins, "{site:?}");
            assert_eq!(
                action(&decision),
                &TurnAction::Stop {
                    plan_rejected: false
                },
                "{site:?}"
            );
        }
    }

    #[test]
    fn provider_and_tools_failures_keep_their_boundary_but_settle_alike() {
        for site in [FailureSite::Provider, FailureSite::Tool] {
            let failure = FailureObservation {
                aborted: false,
                site,
                error: "boom".into(),
            };
            assert_eq!(
                classify_failure(&failure),
                TerminalOutcome::Failed("boom".into()),
                "{site:?}"
            );
        }
    }

    #[test]
    fn a_turn_cap_failure_is_exhausted_not_a_plain_failure() {
        let failure = FailureObservation {
            aborted: false,
            site: FailureSite::MaxTurns,
            error: "Exceeded max turns (3)".into(),
        };
        assert_eq!(
            classify_failure(&failure),
            TerminalOutcome::Exhausted("Exceeded max turns (3)".into())
        );
    }

    #[test]
    fn a_late_settlement_reports_what_already_won() {
        let settle = SettleObservation {
            desired: TerminalOutcome::Failed("late".into()),
            aborted: false,
            already_terminal: true,
            recorded_status: Some("aborted".into()),
        };
        let decision = decide(&KernelState::default(), &Observation::Settle(settle));
        assert_eq!(decision.transition, Transition::AlreadySettled);
        assert_eq!(
            action(&decision),
            &TurnAction::AlreadySettled(TerminalOutcome::Stopped { reason: None })
        );
    }

    #[test]
    fn a_late_settlement_never_reports_over_the_recorded_terminal() {
        // A recorded stop outranks a late completion or failure.
        for desired in [
            TerminalOutcome::Completed,
            TerminalOutcome::Failed("late".into()),
        ] {
            assert_eq!(
                reported_settlement(false, Some("aborted"), desired),
                TerminalOutcome::Stopped { reason: None }
            );
        }
        // A recorded completion outranks a Stop that arrived after it.
        assert_eq!(
            reported_settlement(true, Some("completed"), TerminalOutcome::Completed),
            TerminalOutcome::Completed
        );
        // With nothing recorded, abort still wins.
        assert_eq!(
            reported_settlement(true, None, TerminalOutcome::Completed),
            TerminalOutcome::Stopped { reason: None }
        );
    }

    #[test]
    fn a_recorded_completion_is_reported_even_when_a_stop_arrives_after_it() {
        let completed = decide_completion(&CompletionObservation {
            settled: Some(TerminalOutcome::Completed),
            aborted: true,
            recorded_status: Some("completed".into()),
        });
        assert_eq!(completed.transition, Transition::SettleCompleted);
        assert!(completed.finish_edge);
        assert!(!completed.terminal_edge);
        assert!(!completed.continue_loop);
        assert_eq!(completed.telemetry, Some(RunOutcome::Completed));
    }

    #[test]
    fn an_empty_turn_is_a_recovery_handoff() {
        let turn = ProviderTurnObservation {
            aborted: false,
            done: false,
            tool_calls: 0,
            empty: true,
            truncated: false,
            blocked: false,
        };
        let decision = decide(&KernelState::default(), &Observation::ProviderTurn(turn));
        assert_eq!(decision.transition, Transition::RecoverEmptyTurn);
        assert_eq!(action(&decision), &TurnAction::RetryProvider);
    }

    #[test]
    fn an_output_limited_thinking_turn_is_continued_not_called_empty() {
        let turn = ProviderTurnObservation {
            aborted: false,
            done: false,
            tool_calls: 0,
            empty: true,
            truncated: true,
            blocked: false,
        };
        let decision = decide(
            &KernelState::default(),
            &Observation::ProviderTurn(turn.clone()),
        );
        assert_eq!(decision.transition, Transition::RecoverTruncatedTurn);
        assert_eq!(action(&decision), &TurnAction::RetryProvider);

        let mut state = KernelState::default();
        state.provider.truncated_turns = MAX_TRUNCATED_TURN_RETRIES;
        let exhausted = decide(&state, &Observation::ProviderTurn(turn));
        assert_eq!(exhausted.transition, Transition::SettleFailed);
        assert_eq!(
            action(&exhausted),
            &TurnAction::Settle(TerminalOutcome::Failed(TRUNCATED_TURN_MESSAGE.into()))
        );
    }

    #[test]
    fn a_blocked_turn_is_a_recovery_handoff() {
        let turn = ProviderTurnObservation {
            aborted: false,
            done: false,
            tool_calls: 0,
            empty: false,
            truncated: false,
            blocked: true,
        };
        let decision = decide(&KernelState::default(), &Observation::ProviderTurn(turn));
        assert_eq!(decision.transition, Transition::RecoverBlockedTurn);
        assert_eq!(action(&decision), &TurnAction::RetryProvider);
    }

    #[test]
    fn tool_calls_move_from_the_provider_stage_to_the_tools_stage() {
        let turn = ProviderTurnObservation {
            aborted: false,
            done: false,
            tool_calls: 2,
            empty: false,
            truncated: false,
            blocked: false,
        };
        let decision = decide(&KernelState::default(), &Observation::ProviderTurn(turn));
        assert_eq!(decision.transition, Transition::ToolsStage);
        assert_eq!(action(&decision), &TurnAction::RunTools);
    }

    #[test]
    fn an_aborted_provider_turn_outranks_its_completion() {
        let turn = ProviderTurnObservation {
            aborted: true,
            done: true,
            tool_calls: 0,
            empty: false,
            truncated: false,
            blocked: false,
        };
        let decision = decide(&KernelState::default(), &Observation::ProviderTurn(turn));
        assert_eq!(decision.transition, Transition::AbortWins);
        assert!(matches!(action(&decision), TurnAction::Stop { .. }));
    }

    #[test]
    fn a_context_overflow_recovers_once_then_retries() {
        let first = RecoveryObservation {
            aborted: false,
            kind: RecoveryKind::ContextOverflow,
            overflow_recovered: false,
        };
        assert_eq!(
            decide(&KernelState::default(), &Observation::Recovery(first)).transition,
            Transition::RecoverOverflow
        );
        let second = RecoveryObservation {
            overflow_recovered: true,
            ..first
        };
        assert_eq!(
            decide(&KernelState::default(), &Observation::Recovery(second)).transition,
            Transition::RetryProvider
        );
    }

    #[test]
    fn a_finished_tool_batch_closes_the_tools_stage() {
        let observation = ToolBatchObservation {
            calls: 3,
            ran: 2,
            not_run: 1,
            cancelled: 1,
            denied: 0,
            conflicts: vec![(0, 2)],
        };
        let decision = decide(
            &KernelState::default(),
            &Observation::ToolBatch(observation),
        );
        assert_eq!(decision.transition, Transition::ToolBatchSettled);
        assert_eq!(action(&decision), &TurnAction::ToolBatchDone);
    }

    #[test]
    fn an_abort_during_recovery_still_wins() {
        let recovery = RecoveryObservation {
            aborted: true,
            kind: RecoveryKind::Retryable,
            overflow_recovered: false,
        };
        let decision = decide(&KernelState::default(), &Observation::Recovery(recovery));
        assert_eq!(decision.transition, Transition::AbortWins);
    }

    #[test]
    fn a_grace_budget_state_is_reached_through_the_counters() {
        let mut budget = BudgetCounters::new(Some(1));
        assert_eq!(budget.check(), super::BudgetState::Continue);
        budget.turns_used = 1;
        assert_eq!(budget.check(), super::BudgetState::Grace);
        assert_eq!(budget.check(), super::BudgetState::Exhausted);
    }

    fn provider_state() -> KernelState {
        let mut state = KernelState::new(None);
        state.provider.policy = super::super::state::RetryPolicy {
            backoff_secs: &[2, 4, 8],
            max_retry_after_secs: 600,
        };
        state.provider.max_retries = 3;
        state
    }

    fn provider_error(
        aborted: bool,
        retryable: bool,
        context_overflow: bool,
        retry_after: Option<u64>,
    ) -> ProviderErrorObservation {
        ProviderErrorObservation {
            aborted,
            retryable,
            context_overflow,
            message: "boom".into(),
            retry_after,
        }
    }

    #[test]
    fn the_started_edge_enters_the_provider_stage() {
        let decision = decide(
            &KernelState::default(),
            &Observation::ProviderEvent(ProviderEventObservation {
                kind: ProviderEventKind::Started,
            }),
        );
        assert_eq!(decision.transition, Transition::ProviderStarted);
        assert_eq!(action(&decision), &TurnAction::RunProvider);
    }

    #[test]
    fn the_first_semantic_event_ends_the_waiting_window_once() {
        let state = KernelState::default();
        let first = decide(
            &state,
            &Observation::ProviderEvent(ProviderEventObservation {
                kind: ProviderEventKind::Text,
            }),
        );
        assert_eq!(first.transition, Transition::ProviderText);
        assert_eq!(
            action(&first),
            &TurnAction::ProviderStream {
                kind: ProviderEventKind::Text,
                first: true,
            }
        );
        let mut started = state;
        started.provider.stream_started = true;
        let tool = decide(
            &started,
            &Observation::ProviderEvent(ProviderEventObservation {
                kind: ProviderEventKind::ToolReady,
            }),
        );
        assert_eq!(tool.transition, Transition::ProviderToolUse);
        assert_eq!(
            action(&tool),
            &TurnAction::ProviderStream {
                kind: ProviderEventKind::ToolReady,
                first: false,
            }
        );
    }

    #[test]
    fn a_stop_event_is_its_own_edge() {
        let decision = decide(
            &KernelState::default(),
            &Observation::ProviderEvent(ProviderEventObservation {
                kind: ProviderEventKind::Stop,
            }),
        );
        assert_eq!(decision.transition, Transition::ProviderStop);
    }

    #[test]
    fn an_error_event_is_its_own_edge() {
        let decision = decide(
            &KernelState::default(),
            &Observation::ProviderEvent(ProviderEventObservation {
                kind: ProviderEventKind::Error,
            }),
        );
        assert_eq!(decision.transition, Transition::ProviderError);
    }

    #[test]
    fn a_finished_turn_ends_the_provider_stage_without_settling() {
        let turn = ProviderTurnObservation {
            aborted: false,
            done: true,
            tool_calls: 0,
            empty: false,
            truncated: false,
            blocked: false,
        };
        let decision = decide(&KernelState::default(), &Observation::ProviderTurn(turn));
        assert_eq!(decision.transition, Transition::ProviderDone);
        assert_eq!(action(&decision), &TurnAction::Idle);
    }

    #[test]
    fn a_retryable_provider_error_backs_off_with_the_policy() {
        let decision = decide(
            &provider_state(),
            &Observation::ProviderError(provider_error(false, true, false, None)),
        );
        assert_eq!(decision.transition, Transition::RetryProvider);
        assert_eq!(
            action(&decision),
            &TurnAction::BackoffProvider {
                retry: 1,
                max_retries: 3,
                wait_secs: 2,
            }
        );
    }

    #[test]
    fn a_provider_retry_after_raises_but_is_capped() {
        let state = provider_state();
        let longer = decide(
            &state,
            &Observation::ProviderError(provider_error(false, true, false, Some(30))),
        );
        assert_eq!(
            action(&longer),
            &TurnAction::BackoffProvider {
                retry: 1,
                max_retries: 3,
                wait_secs: 30,
            }
        );
        let absurd = decide(
            &state,
            &Observation::ProviderError(provider_error(false, true, false, Some(86_400))),
        );
        assert_eq!(
            action(&absurd),
            &TurnAction::BackoffProvider {
                retry: 1,
                max_retries: 3,
                wait_secs: 600,
            }
        );
    }

    #[test]
    fn a_non_retryable_provider_error_settles() {
        let decision = decide(
            &provider_state(),
            &Observation::ProviderError(provider_error(false, false, false, None)),
        );
        assert_eq!(decision.transition, Transition::SettleFailed);
        assert_eq!(
            action(&decision),
            &TurnAction::Settle(TerminalOutcome::Failed("boom".into()))
        );
    }

    #[test]
    fn an_overflow_recovers_once_then_settles() {
        let state = provider_state();
        let first = decide(
            &state,
            &Observation::ProviderError(provider_error(false, false, true, None)),
        );
        assert_eq!(first.transition, Transition::RecoverOverflow);
        assert_eq!(action(&first), &TurnAction::RecoverOverflow);

        let mut recovered = state;
        recovered.provider.overflow_recovered = true;
        let second = decide(
            &recovered,
            &Observation::ProviderError(provider_error(false, false, true, None)),
        );
        assert_eq!(second.transition, Transition::SettleFailed);
    }

    #[test]
    fn an_abort_racing_a_provider_error_wins() {
        for (retryable, overflow) in [(true, false), (false, true), (false, false)] {
            let decision = decide(
                &provider_state(),
                &Observation::ProviderError(provider_error(true, retryable, overflow, Some(30))),
            );
            assert_eq!(decision.transition, Transition::AbortWins);
            assert_eq!(
                action(&decision),
                &TurnAction::Stop {
                    plan_rejected: false
                }
            );
        }
    }

    fn goal_check(aborted: bool, goal_present: bool, satisfied: bool) -> GoalCheckObservation {
        GoalCheckObservation {
            aborted,
            goal_present,
            satisfied,
        }
    }

    #[test]
    fn no_goal_is_a_fast_path_that_touches_no_retry() {
        let state = KernelState::default();
        let decision = decide_goal_check(&state, &goal_check(false, false, true));
        assert_eq!(decision.transition, Transition::GoalAbsent);
        assert_eq!(decision.action, GoalGateAction::Proceed);
    }

    #[test]
    fn a_satisfied_goal_proceeds() {
        let state = KernelState::default();
        let decision = decide_goal_check(&state, &goal_check(false, true, true));
        assert_eq!(decision.transition, Transition::GoalSatisfied);
        assert_eq!(decision.action, GoalGateAction::Proceed);
    }

    #[test]
    fn an_incomplete_goal_retries_once_then_settles_incomplete() {
        let mut state = KernelState::default();
        let first = decide_goal_check(&state, &goal_check(false, true, false));
        assert_eq!(first.transition, Transition::GoalRetry);
        assert_eq!(
            first.action,
            GoalGateAction::Continue {
                attempt: 1,
                max_attempts: 2,
            }
        );

        state.goal.retries = 1;
        let second = decide_goal_check(&state, &goal_check(false, true, false));
        assert_eq!(second.transition, Transition::GoalExhausted);
        assert_eq!(second.action, GoalGateAction::SettleIncomplete);
    }

    #[test]
    fn an_abort_racing_a_goal_check_wins() {
        for (retries, satisfied) in [(0, false), (1, false), (1, true)] {
            let mut state = KernelState::default();
            state.goal.retries = retries;
            let decision = decide_goal_check(&state, &goal_check(true, true, satisfied));
            assert_eq!(decision.transition, Transition::AbortWins);
            assert_eq!(decision.action, GoalGateAction::Aborted);
        }
    }

    fn verification(
        aborted: bool,
        required: bool,
        verdict: VerificationVerdict,
    ) -> VerificationObservation {
        VerificationObservation {
            aborted,
            required,
            verdict,
        }
    }

    #[test]
    fn abort_preempts_both_completion_fast_paths() {
        let state = KernelState::default();
        assert_eq!(
            decide_goal_check(&state, &goal_check(true, false, true)).action,
            GoalGateAction::Aborted
        );
        let skipped = verification(true, false, VerificationVerdict::NotRun);
        assert_eq!(
            decide_verification(&state, &skipped).action,
            VerificationAction::Aborted
        );
    }

    #[test]
    fn no_required_check_is_a_fast_path() {
        let state = KernelState::default();
        let decision = decide_verification(
            &state,
            &verification(false, false, VerificationVerdict::NotRun),
        );
        assert_eq!(decision.transition, Transition::VerificationNotRequired);
        assert_eq!(decision.action, VerificationAction::NotRequired);
    }

    #[test]
    fn a_green_check_reports_the_repairs_it_took() {
        let mut state = KernelState::default();
        state.verification.repair_cycles = 2;
        let decision = decide_verification(
            &state,
            &verification(false, true, VerificationVerdict::Passed),
        );
        assert_eq!(decision.transition, Transition::VerificationPassed);
        assert_eq!(decision.action, VerificationAction::Passed { cycles: 2 });
    }

    #[test]
    fn skipped_and_unavailable_checks_proceed() {
        let state = KernelState::default();
        assert_eq!(
            decide_verification(
                &state,
                &verification(false, true, VerificationVerdict::Skipped)
            )
            .action,
            VerificationAction::Skipped { cycles: 0 }
        );
        assert_eq!(
            decide_verification(
                &state,
                &verification(false, true, VerificationVerdict::Unavailable)
            )
            .action,
            VerificationAction::Unavailable
        );
    }

    #[test]
    fn a_failed_check_repairs_until_the_budget_is_spent() {
        let mut state = KernelState::default();
        for cycle in 1..=state.verification.max_repair_cycles {
            let decision = decide_verification(
                &state,
                &verification(false, true, VerificationVerdict::Failed),
            );
            assert_eq!(decision.transition, Transition::VerificationRepair);
            assert_eq!(
                decision.action,
                VerificationAction::Repair {
                    cycle,
                    max_cycles: super::super::state::MAX_VERIFICATION_REPAIRS,
                }
            );
            state.verification.repair_cycles = cycle;
        }
        let exhausted = decide_verification(
            &state,
            &verification(false, true, VerificationVerdict::Failed),
        );
        assert_eq!(exhausted.transition, Transition::VerificationExhausted);
        assert_eq!(
            exhausted.action,
            VerificationAction::Exhausted {
                attempt: super::super::state::MAX_VERIFICATION_REPAIRS + 1,
                max_cycles: super::super::state::MAX_VERIFICATION_REPAIRS,
            }
        );
    }

    #[test]
    fn an_abort_racing_verification_wins_over_repair_and_exhaustion() {
        for repair_cycles in [0, 1, 3] {
            let mut state = KernelState::default();
            state.verification.repair_cycles = repair_cycles;
            for verdict in [
                VerificationVerdict::Passed,
                VerificationVerdict::Failed,
                VerificationVerdict::Unavailable,
            ] {
                let decision = decide_verification(&state, &verification(true, true, verdict));
                assert_eq!(decision.transition, Transition::AbortWins, "{verdict:?}");
                assert_eq!(decision.action, VerificationAction::Aborted);
            }
        }
    }
}
