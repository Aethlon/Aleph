//! Kernel engine: a thin coordinator, never a second monolith.
//!
//! The engine owns [`KernelState`] and applies the pure decisions from
//! [`super::transition`]. It does not stream providers, run tools, read
//! sessions or write events; the run loop does all of that.

use super::dispatch::{
    CompletionDecision, Decision, GoalGateAction, MemoryMilestone, PlanProposalAction, TurnAction,
    VerificationAction,
};
use super::profile::KernelProfile;
use super::signals::{
    CompletionObservation, GoalCheckObservation, Observation, PlanProposalObservation,
    ProviderEventKind, ProviderEventObservation, SettleObservation, TurnStart,
    VerificationObservation,
};
use super::state::{
    KernelState, PendingAction, Phase, PlanGateDecision, PlanGateState, RetryPolicy,
    TerminalOutcome, VerificationOutcome,
};
use super::tools::{ToolBatchAction, ToolCallSpec};
use super::transition::{
    self, GoalGateDecision, PlanProposalDecision, Transition, VerificationDecision,
};

/// One run's kernel instance.
pub struct Kernel {
    state: KernelState,
}

impl Kernel {
    pub fn new(max_turns: Option<u64>) -> Self {
        Self {
            state: KernelState::new(max_turns),
        }
    }

    /// A child instance: the same engine and transitions, configured by the
    /// parent (objective, permission subset, write scope, budget, mailbox).
    pub fn child(profile: KernelProfile) -> Self {
        Self {
            state: KernelState::with_profile(profile),
        }
    }

    pub fn state(&self) -> &KernelState {
        &self.state
    }

    pub fn profile(&self) -> &KernelProfile {
        &self.state.profile
    }

    /// Whether the profile allows this tool name and its effect.
    pub fn permits_tool(&self, name: &str) -> bool {
        self.state
            .profile
            .permissions
            .permits(name, super::tools::is_mutating_tool(name))
    }

    /// Whether the profile allows a write to this path.
    pub fn permits_write(&self, path: &str) -> bool {
        self.state.profile.write_scope.permits(path)
    }

    /// Top-of-turn decision.
    ///
    /// The budget is consulted here (not in `decide`) because checking it
    /// consumes the single grace turn. It is only consulted when abort and
    /// timeout do not already outrank it, which preserves the old loop order.
    pub fn begin_turn(&mut self, mut start: TurnStart) -> Decision {
        if self.settled().is_some() {
            // Admission: a settled run opens no new turn. Stop is the one
            // run-loop arm that performs no further work, and its bookkeeping
            // is idempotent once the run is terminal.
            return Decision::new(
                Transition::AlreadySettled,
                TurnAction::Stop {
                    plan_rejected: start.plan_rejected,
                },
            );
        }
        self.state.budget.turns_used = start.turns_used;
        self.state.budget.total_tokens = start.total_tokens;
        self.state.budget.elapsed_ms = start.elapsed_ms;
        // Cancellation is sticky: once a Stop was observed, no later turn
        // start may clear it.
        self.state.signals.cancel |= start.aborted;
        if !start.aborted && !start.deadline_reached() {
            start.budget = Some(self.state.budget.check());
        }
        self.observe(Observation::TurnStart(start))
    }

    /// Feed any observation through the pure transition and apply the result.
    pub fn observe(&mut self, observation: Observation) -> Decision {
        if let Some(outcome) = self.settled() {
            // Admission: a settled run absorbs every later signal instead of
            // letting a late stream event, turn or settlement attempt move it
            // back into provider or tools work.
            return Decision::new(
                Transition::AlreadySettled,
                TurnAction::AlreadySettled(outcome),
            );
        }
        let decision = transition::decide(&self.state, &observation);
        self.apply(&decision);
        decision
    }

    /// Terminal settlement decision. The engine exposes it as a static entry
    /// point because the run loop's settlement helpers do not hold the kernel
    /// instance.
    pub fn settlement(observation: &SettleObservation) -> Decision {
        transition::decide_settlement(observation)
    }

    /// Finalize an accepted assistant turn.
    ///
    /// The run loop made the one settlement attempt; this records what it means
    /// in kernel state and returns the plan the run loop executes (finish edge,
    /// terminal edge, telemetry, episode and memory milestone). No side effect
    /// happens here.
    pub fn completion(&mut self, observation: &CompletionObservation) -> CompletionDecision {
        let mut decision = transition::decide_completion(observation);
        if self.state.is_settled() && (decision.finish_edge || decision.terminal_edge) {
            // Terminal priority: once an outcome is recorded, a later
            // completion can never own a finish or terminal edge again.
            decision = CompletionDecision {
                transition: Transition::AlreadySettled,
                outcome: None,
                finish_edge: false,
                terminal_edge: false,
                continue_loop: observation.aborted,
                telemetry: None,
                episode: false,
                milestone: MemoryMilestone::None,
            };
        }
        if decision.finish_edge || decision.terminal_edge {
            if let Some(outcome) = &decision.outcome {
                self.record_terminal(outcome.clone());
            }
            // An outcome that won elsewhere still ends this run: the stage may
            // not stay in provider or tools work after it.
            self.enter(Phase::Settled, PendingAction::Settle);
        }
        decision
    }

    /// A new outer turn: the one overflow recovery and the retry counters are
    /// available again. Blank-turn nudges persist until a non-empty turn.
    pub fn begin_provider_turn(&mut self) {
        self.state.provider.begin_turn();
    }

    /// A provider request is being issued. Resets the per-request retry and
    /// stream counters (the overflow flag survives), installs the retry policy
    /// and records the started edge.
    pub fn begin_provider_request(&mut self, policy: RetryPolicy) -> Decision {
        self.state.provider.begin_request(policy);
        self.observe(Observation::ProviderEvent(ProviderEventObservation {
            kind: ProviderEventKind::Started,
        }))
    }

    /// `(attempt number, max attempts)` for the request in flight, both 1-based.
    pub fn provider_attempts(&self) -> (usize, usize) {
        (
            self.state.provider.attempt + 1,
            self.state.provider.max_attempts(),
        )
    }

    pub fn tools_disabled(&self) -> bool {
        self.state.tools_disabled()
    }

    pub fn max_turns(&self) -> Option<u64> {
        self.state.max_turns()
    }

    pub fn grace_prompt(&self) -> String {
        self.state.grace_prompt()
    }

    /// The run loop is about to execute tools from an accepted response.
    ///
    /// The batch is derived from the model's calls; the kernel owns its state
    /// from here until [`Self::finish_tool_batch`].
    ///
    /// The returned action is the batch's **first** action, already handed
    /// out. A consumer must dispatch it before calling [`Self::next_tool_action`]:
    /// asking again first would skip call 0 and leave the last call unsettled.
    pub fn begin_tool_batch(&mut self, specs: Vec<ToolCallSpec>) -> ToolBatchAction {
        if self.state.is_settled() {
            // Admission: no batch opens after the run settled.
            return ToolBatchAction::Done;
        }
        self.enter(Phase::Tools, PendingAction::RunTools);
        self.state.step = self.state.step.saturating_add(1);
        self.state.tool_batch = Some(super::tools::ToolBatch::new(
            specs,
            self.state.profile.permissions.clone(),
            self.state.profile.write_scope.clone(),
        ));
        self.next_tool_action()
    }

    /// Ask the live batch for its next scheduling decision.
    pub fn next_tool_action(&mut self) -> ToolBatchAction {
        self.state
            .tool_batch
            .as_mut()
            .map(super::tools::ToolBatch::next_action)
            .unwrap_or(ToolBatchAction::Done)
    }

    /// The run loop reached the approval gate for a scheduled call.
    pub fn tool_approval_requested(&mut self, index: usize) {
        if let Some(batch) = self.state.tool_batch.as_mut() {
            batch.request_approval(index);
        }
    }

    /// The approval answer arrived; a denial settles the call.
    pub fn tool_approval_resolved(&mut self, index: usize, approved: bool) {
        if let Some(batch) = self.state.tool_batch.as_mut() {
            batch.resolve_approval(index, approved);
        }
    }

    /// A call produced its result (ran or its own not-run result).
    pub fn settle_tool(&mut self, index: usize) {
        if let Some(batch) = self.state.tool_batch.as_mut() {
            batch.finish_call(index);
        }
    }

    /// Stop scheduling. Returns the calls that still need a paired not-run
    /// result.
    pub fn cancel_tool_batch(&mut self) -> Vec<usize> {
        self.state
            .tool_batch
            .as_mut()
            .map(super::tools::ToolBatch::cancel)
            .unwrap_or_default()
    }

    /// Close the batch and record its single result observation.
    pub fn finish_tool_batch(&mut self, ran: usize) -> Decision {
        let observation = self
            .state
            .tool_batch
            .as_ref()
            .map(|batch| batch.observation(ran))
            .unwrap_or_default();
        self.state.last_tool_batch = Some(observation.clone());
        let decision = self.observe(Observation::ToolBatch(observation));
        self.state.tool_batch = None;
        decision
    }

    /// A plan was drafted. Decide whether it opens the gate, is auto-approved
    /// once, or is skipped, and project the outcome into kernel state.
    pub fn plan_proposed(&mut self, proposal: &PlanProposalObservation) -> PlanProposalDecision {
        let decision = transition::decide_plan_proposal(proposal);
        self.state.plan = match decision.action {
            PlanProposalAction::Skip => PlanGateState::Idle,
            PlanProposalAction::Await => PlanGateState::Pending,
            PlanProposalAction::AutoApprove => PlanGateState::AutoApproved,
        };
        decision
    }

    /// The gate answered. The run loop performs the side effects; the kernel
    /// records which answer it saw so a later proposal starts from truth.
    pub fn plan_resolved(&mut self, decision: PlanGateDecision) {
        self.state.plan = PlanGateState::from(decision);
    }

    /// A completed answer reached the goal gate. The goal content and its
    /// deterministic check stay in the run loop; the kernel decides retry
    /// versus settle and records the counters.
    pub fn goal_checked(&mut self, check: GoalCheckObservation) -> GoalGateDecision {
        let decision = transition::decide_goal_check(&self.state, &check);
        self.state.goal.goal_present = check.goal_present;
        if check.goal_present {
            self.state.goal.satisfied = check.satisfied;
        }
        match decision.action {
            GoalGateAction::Continue { attempt, .. } => self.state.goal.retries = attempt,
            GoalGateAction::SettleIncomplete => self.state.goal.exhausted = true,
            GoalGateAction::Proceed | GoalGateAction::Aborted => {}
        }
        decision
    }

    /// A verification pass finished. The validators and their diagnostics stay
    /// in the run loop; the kernel owns the repair budget and the settle
    /// decision.
    pub fn verification_checked(&mut self, check: VerificationObservation) -> VerificationDecision {
        let decision = transition::decide_verification(&self.state, &check);
        self.state.verification.checks_required = check.required;
        match decision.action {
            VerificationAction::Passed { .. } => {
                self.state.verification.outcome = VerificationOutcome::Passed;
            }
            VerificationAction::Skipped { .. } => {
                self.state.verification.outcome = VerificationOutcome::Skipped;
            }
            VerificationAction::Unavailable => {
                self.state.verification.outcome = VerificationOutcome::Unavailable;
            }
            VerificationAction::Repair { cycle, .. } => {
                self.state.verification.outcome = VerificationOutcome::Failed;
                self.state.verification.repair_cycles = cycle;
            }
            VerificationAction::Exhausted { .. } => {
                self.state.verification.outcome = VerificationOutcome::Failed;
                self.state.verification.exhausted = true;
            }
            VerificationAction::NotRequired | VerificationAction::Aborted => {}
        }
        decision
    }

    /// The recorded terminal outcome, if the kernel settled the run.
    pub fn terminal(&self) -> Option<&super::state::TerminalOutcome> {
        self.state.terminal.as_ref()
    }

    /// The run loop is about to verify the changes it made.
    pub fn enter_verifying(&mut self) {
        if self.state.is_settled() {
            return;
        }
        self.enter(Phase::Verifying, PendingAction::None);
    }

    fn apply(&mut self, decision: &Decision) {
        match &decision.action {
            TurnAction::Stop { .. } => {
                // The Stop edge settles the stage now; the run loop records
                // the reason. The outcome is latched, so a later edge can
                // never rewrite it.
                self.record_terminal(TerminalOutcome::Stopped { reason: None });
                self.enter(Phase::Settled, PendingAction::Settle);
            }
            TurnAction::Timeout { .. } | TurnAction::BudgetExhausted { .. } => {
                // The run loop classifies these as failures and records why;
                // the kernel only closes the stage.
                self.enter(Phase::Settled, PendingAction::Settle);
            }
            TurnAction::BudgetGrace { await_plan } => {
                self.enter(
                    Phase::Provider,
                    if *await_plan {
                        PendingAction::WaitForPlan
                    } else {
                        PendingAction::CallProvider
                    },
                );
            }
            TurnAction::AwaitPlan => {
                // The plan gate only ever holds the provider stage, whatever
                // stage the previous turn left behind.
                self.enter(Phase::Provider, PendingAction::WaitForPlan);
            }
            TurnAction::ProviderStream { .. } => {
                self.state.provider.stream_started = true;
                self.state.phase = Phase::Provider;
            }
            TurnAction::BackoffProvider { retry, .. } => {
                self.state.provider.attempt = *retry;
                self.enter(Phase::Provider, PendingAction::CallProvider);
            }
            TurnAction::RunProvider | TurnAction::RetryProvider => {
                if decision.transition == Transition::RecoverEmptyTurn {
                    self.state.provider.empty_turns =
                        self.state.provider.empty_turns.saturating_add(1);
                }
                if decision.transition == Transition::RecoverTruncatedTurn {
                    self.state.provider.truncated_turns =
                        self.state.provider.truncated_turns.saturating_add(1);
                }
                self.enter(Phase::Provider, PendingAction::CallProvider);
                self.state.step = self.state.step.saturating_add(1);
            }
            TurnAction::RecoverOverflow => {
                self.state.provider.overflow_recovered = true;
                self.enter(Phase::Provider, PendingAction::CallProvider);
                self.state.step = self.state.step.saturating_add(1);
            }
            TurnAction::RunTools => {
                self.state.provider.empty_turns = 0;
                self.state.provider.truncated_turns = 0;
                self.enter(Phase::Tools, PendingAction::RunTools);
            }
            TurnAction::ToolBatchDone => {
                self.enter(Phase::Provider, PendingAction::CallProvider);
            }
            TurnAction::Settle(outcome) | TurnAction::AlreadySettled(outcome) => {
                self.record_terminal(outcome.clone());
                self.enter(Phase::Settled, PendingAction::Settle);
            }
            TurnAction::Idle => {
                if decision.transition == Transition::ProviderDone {
                    self.state.provider.empty_turns = 0;
                    self.state.provider.truncated_turns = 0;
                    self.enter(Phase::Provider, PendingAction::None);
                }
            }
        }
    }

    /// Record the stage and what the run waits for in it.
    ///
    /// `phase` and `pending` are two halves of one fact, so every transition
    /// sets both here; that is what keeps them from drifting apart (`Tools`
    /// while waiting on a provider call, `Settled` while "running tools").
    fn enter(&mut self, phase: Phase, pending: PendingAction) {
        self.state.phase = phase;
        self.state.pending = pending;
    }

    /// The terminal outcome already recorded, if this run is settled.
    ///
    /// The Stop edge settles the stage before the run loop records why, so a
    /// settled stage without an outcome still reports Stop.
    fn settled(&self) -> Option<TerminalOutcome> {
        if !self.state.is_settled() {
            return None;
        }
        Some(
            self.state
                .terminal
                .clone()
                .unwrap_or(TerminalOutcome::Stopped { reason: None }),
        )
    }

    /// Latch a terminal outcome. The first one stands: a late settle may
    /// report it but never replace it.
    fn record_terminal(&mut self, outcome: TerminalOutcome) {
        if self.state.terminal.is_none() {
            self.state.terminal = Some(outcome);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::kernel::dispatch::TurnAction;
    use crate::agent::kernel::signals::{ProviderErrorObservation, ProviderTurnObservation};
    use crate::agent::kernel::state::TerminalOutcome;
    use crate::agent::kernel::transition::{
        Transition, EMPTY_TURN_MESSAGE, MAX_EMPTY_TURN_RETRIES,
    };

    #[test]
    fn begin_turn_consumes_the_grace_turn_through_the_engine() {
        let mut engine = Kernel::new(Some(1));
        let start = TurnStart::observe(false, false, 0, 1_000, false, 1, 0);
        let decision = engine.begin_turn(start);
        assert_eq!(decision.transition, Transition::BudgetGrace);
        assert!(engine.tools_disabled());
        assert!(engine.grace_prompt().contains("1 turns"));

        let again = engine.begin_turn(TurnStart::observe(false, false, 0, 1_000, false, 1, 0));
        assert_eq!(again.transition, Transition::BudgetExhausted);
        assert_eq!(again.action, TurnAction::BudgetExhausted { max_turns: 1 });
    }

    #[test]
    fn abort_does_not_consume_the_grace_turn() {
        let mut engine = Kernel::new(Some(1));
        let decision = engine.begin_turn(TurnStart::observe(true, false, 0, 1_000, false, 1, 0));
        assert_eq!(decision.transition, Transition::AbortWins);
        // The run is over, so the budget is irrelevant, but it must not have
        // been advanced by the abort path.
        assert!(!engine.tools_disabled());
    }

    #[test]
    fn begin_tool_batch_moves_the_phase_and_counts_a_step() {
        let mut engine = Kernel::new(None);
        engine.begin_turn(TurnStart::observe(false, false, 0, 1_000, false, 0, 0));
        let before = engine.state().step;
        let action = engine.begin_tool_batch(vec![ToolCallSpec::classify(
            0,
            "view_file",
            &serde_json::json!({ "path": "src/main.rs" }),
        )]);
        assert!(matches!(action, ToolBatchAction::Run(_)));
        assert_eq!(engine.state().phase, Phase::Tools);
        assert_eq!(engine.state().pending, PendingAction::RunTools);
        assert_eq!(engine.state().step, before + 1);

        // Approval suspension is kernel state, not run-loop bookkeeping.
        engine.tool_approval_requested(0);
        assert_eq!(
            engine.next_tool_action(),
            ToolBatchAction::AwaitApproval { index: 0 }
        );
        engine.tool_approval_resolved(0, true);
        assert_eq!(engine.next_tool_action(), ToolBatchAction::Done);

        let decision = engine.finish_tool_batch(1);
        assert_eq!(decision.transition, Transition::ToolBatchSettled);
        assert_eq!(decision.action, TurnAction::ToolBatchDone);
        assert_eq!(engine.state().phase, Phase::Provider);
        assert_eq!(engine.state().last_tool_batch.as_ref().unwrap().ran, 1);
        assert!(engine.state().tool_batch.is_none());
    }

    #[test]
    fn the_begin_action_is_the_first_step_and_no_call_is_skipped() {
        let mut engine = Kernel::new(None);
        let mut action = engine.begin_tool_batch(
            (0..3)
                .map(|index| {
                    ToolCallSpec::classify(
                        index,
                        "view_file",
                        &serde_json::json!({ "path": "src/main.rs" }),
                    )
                })
                .collect(),
        );
        let mut seen = Vec::new();
        loop {
            match action {
                ToolBatchAction::Run(step) => {
                    seen.push(step.index);
                    engine.settle_tool(step.index);
                }
                ToolBatchAction::Done => break,
                other => panic!("unexpected {other:?}"),
            }
            action = engine.next_tool_action();
        }
        assert_eq!(seen, vec![0, 1, 2]);
    }

    #[test]
    fn a_child_kernel_narrows_the_parent_profile() {
        use crate::agent::kernel::profile::{KernelBudget, PermissionSubset, WriteScope};
        let profile = KernelProfile::child("audit the parser", "sub-1", KernelBudget::turns(2))
            .with_permissions(PermissionSubset::only(["view_file"]))
            .with_write_scope(WriteScope::under(std::env::temp_dir().join("haru-child")));
        let mut engine = Kernel::child(profile);
        assert_eq!(engine.profile().mailbox_id.as_deref(), Some("sub-1"));
        assert!(engine.permits_tool("view_file"));
        assert!(!engine.permits_tool("run_command"));
        assert!(engine.permits_write("src/main.rs"));
        assert!(!engine.permits_write("../../escape.rs"));

        // The same budget accounting as the root: one grace turn, then stop.
        let grace = engine.begin_turn(TurnStart::observe(false, false, 0, 1_000, false, 2, 0));
        assert_eq!(grace.transition, Transition::BudgetGrace);
        assert!(engine.tools_disabled());
        let exhausted = engine.begin_turn(TurnStart::observe(false, false, 0, 1_000, false, 2, 0));
        assert_eq!(exhausted.transition, Transition::BudgetExhausted);
    }

    #[test]
    fn a_child_kernel_keeps_abort_precedence_and_terminal_settlement() {
        use crate::agent::kernel::profile::KernelBudget;
        let profile = KernelProfile::child("audit", "sub-1", KernelBudget::turns(1));
        let mut engine = Kernel::child(profile);
        let decision = engine.begin_turn(TurnStart::observe(true, false, 0, 1_000, false, 0, 0));
        assert_eq!(decision.transition, Transition::AbortWins);
        assert_eq!(
            decision.action,
            TurnAction::Stop {
                plan_rejected: false
            }
        );

        // Settlement is the shared arbitration: the first terminal outcome wins.
        let settle = SettleObservation {
            desired: TerminalOutcome::Completed,
            aborted: true,
            already_terminal: false,
            recorded_status: None,
        };
        assert_eq!(
            Kernel::settlement(&settle).action,
            TurnAction::Settle(TerminalOutcome::Stopped { reason: None })
        );
    }

    #[test]
    fn completion_settles_exactly_once_and_abort_still_wins() {
        use crate::agent::kernel::signals::CompletionObservation;

        let mut engine = Kernel::new(None);
        let done = engine.completion(&CompletionObservation {
            settled: Some(TerminalOutcome::Completed),
            aborted: false,
            recorded_status: Some("running".into()),
        });
        assert!(done.finish_edge);
        assert_eq!(
            done.telemetry,
            Some(crate::agent::kernel::dispatch::RunOutcome::Completed)
        );
        assert_eq!(engine.state().phase, Phase::Settled);
        assert_eq!(engine.terminal(), Some(&TerminalOutcome::Completed));

        // A later path can never own the finish edge again.
        let again = engine.completion(&CompletionObservation {
            settled: None,
            aborted: false,
            recorded_status: Some("completed".into()),
        });
        assert!(!again.finish_edge);
        assert!(!again.terminal_edge);
        assert_eq!(again.transition, Transition::AlreadySettled);

        // Abort before settlement hands the run to the Stop path.
        let aborted = engine.completion(&CompletionObservation {
            settled: None,
            aborted: true,
            recorded_status: Some("running".into()),
        });
        assert_eq!(aborted.transition, Transition::AbortWins);
        assert!(aborted.continue_loop);
        assert!(!aborted.finish_edge);
    }

    #[test]
    fn settlement_goes_through_the_engine_entry_point() {
        let decision = Kernel::settlement(&SettleObservation {
            desired: TerminalOutcome::Completed,
            aborted: true,
            already_terminal: false,
            recorded_status: None,
        });
        assert_eq!(decision.transition, Transition::SettleStopped);
        assert_eq!(
            decision.action,
            TurnAction::Settle(TerminalOutcome::Stopped { reason: None })
        );
    }

    #[test]
    fn a_pending_plan_is_reflected_in_state() {
        let mut engine = Kernel::new(None);
        let decision = engine.begin_turn(TurnStart::observe(false, false, 0, 1_000, true, 0, 0));
        assert_eq!(decision.transition, Transition::AwaitPlan);
        assert_eq!(engine.state().pending, PendingAction::WaitForPlan);
    }

    #[test]
    fn plan_proposals_project_into_kernel_state() {
        use crate::agent::kernel::dispatch::PlanProposalAction;
        use crate::agent::kernel::signals::PlanProposalObservation;

        let mut engine = Kernel::new(None);
        let awaiting = engine.plan_proposed(&PlanProposalObservation::observe(
            true, false, false, false, false, false,
        ));
        assert_eq!(awaiting.action, PlanProposalAction::Await);
        assert_eq!(engine.state().plan, PlanGateState::Pending);

        let auto = engine.plan_proposed(&PlanProposalObservation::observe(
            true, true, false, false, false, false,
        ));
        assert_eq!(auto.action, PlanProposalAction::AutoApprove);
        assert_eq!(engine.state().plan, PlanGateState::AutoApproved);

        engine.plan_resolved(PlanGateDecision::Rejected);
        assert_eq!(engine.state().plan, PlanGateState::Rejected);
    }

    fn policy() -> RetryPolicy {
        RetryPolicy {
            backoff_secs: &[2, 4, 8],
            max_retry_after_secs: 600,
        }
    }

    fn started_engine() -> Kernel {
        let mut engine = Kernel::new(None);
        assert_eq!(
            engine.begin_provider_request(policy()).transition,
            Transition::ProviderStarted
        );
        engine
    }

    fn provider_error(aborted: bool, retryable: bool, overflow: bool) -> Observation {
        Observation::ProviderError(ProviderErrorObservation {
            aborted,
            retryable,
            context_overflow: overflow,
            message: "boom".into(),
            retry_after: None,
        })
    }

    fn blank_turn() -> Observation {
        Observation::ProviderTurn(ProviderTurnObservation {
            aborted: false,
            done: false,
            tool_calls: 0,
            empty: true,
            truncated: false,
            blocked: false,
        })
    }

    #[test]
    fn a_retryable_error_walks_the_backoff_then_exhausts_the_budget() {
        let mut engine = started_engine();
        let mut waits = Vec::new();
        for expected_retry in 1..=3 {
            let decision = engine.observe(provider_error(false, true, false));
            assert_eq!(decision.transition, Transition::RetryProvider);
            match decision.action {
                TurnAction::BackoffProvider {
                    retry,
                    max_retries,
                    wait_secs,
                } => {
                    assert_eq!(retry, expected_retry);
                    assert_eq!(max_retries, 3);
                    waits.push(wait_secs);
                }
                other => panic!("unexpected {other:?}"),
            }
        }
        assert_eq!(waits, vec![2, 4, 8]);
        assert_eq!(engine.provider_attempts(), (4, 4));

        let exhausted = engine.observe(provider_error(false, true, false));
        assert_eq!(exhausted.transition, Transition::SettleFailed);
        assert!(matches!(
            exhausted.action,
            TurnAction::Settle(TerminalOutcome::Failed(_))
        ));
    }

    #[test]
    fn an_abort_racing_an_error_leaves_no_retry_behind() {
        let mut engine = started_engine();
        let decision = engine.observe(provider_error(true, true, false));
        assert_eq!(decision.transition, Transition::AbortWins);
        assert_eq!(
            decision.action,
            TurnAction::Stop {
                plan_rejected: false
            }
        );
        assert_eq!(engine.state().phase, Phase::Settled);
        assert_eq!(engine.state().provider.attempt, 0);
    }

    #[test]
    fn an_overflow_recovers_once_across_the_re_send() {
        let mut engine = started_engine();
        let first = engine.observe(provider_error(false, false, true));
        assert_eq!(first.transition, Transition::RecoverOverflow);
        assert!(engine.state().provider.overflow_recovered);

        // The retry is a new request: attempts reset, the recovery does not.
        assert_eq!(
            engine.begin_provider_request(policy()).transition,
            Transition::ProviderStarted
        );
        let second = engine.observe(provider_error(false, false, true));
        assert_eq!(second.transition, Transition::SettleFailed);
        assert!(matches!(
            second.action,
            TurnAction::Settle(TerminalOutcome::Failed(_))
        ));
    }

    #[test]
    fn a_blank_turn_is_nudged_three_times_then_fails() {
        let mut engine = Kernel::new(None);
        for expected in 1..=MAX_EMPTY_TURN_RETRIES {
            let decision = engine.observe(blank_turn());
            assert_eq!(decision.transition, Transition::RecoverEmptyTurn);
            assert_eq!(decision.action, TurnAction::RetryProvider);
            assert_eq!(engine.state().provider.empty_turns, expected);
        }
        let exhausted = engine.observe(blank_turn());
        assert_eq!(exhausted.transition, Transition::SettleFailed);
        assert_eq!(
            exhausted.action,
            TurnAction::Settle(TerminalOutcome::Failed(EMPTY_TURN_MESSAGE.into()))
        );
    }

    #[test]
    fn an_output_limited_thinking_turn_escalates_then_settles_accurately() {
        let truncated = || {
            Observation::ProviderTurn(ProviderTurnObservation {
                aborted: false,
                done: false,
                tool_calls: 0,
                empty: true,
                truncated: true,
                blocked: false,
            })
        };
        let mut engine = Kernel::new(None);
        for expected in 1..=crate::agent::kernel::transition::MAX_TRUNCATED_TURN_RETRIES {
            let decision = engine.observe(truncated());
            assert_eq!(decision.transition, Transition::RecoverTruncatedTurn);
            assert_eq!(decision.action, TurnAction::RetryProvider);
            assert_eq!(engine.state().provider.truncated_turns, expected);
        }
        let exhausted = engine.observe(truncated());
        assert_eq!(exhausted.transition, Transition::SettleFailed);
        assert_eq!(
            exhausted.action,
            TurnAction::Settle(TerminalOutcome::Failed(
                crate::agent::kernel::transition::TRUNCATED_TURN_MESSAGE.into()
            ))
        );
    }

    #[test]
    fn a_non_empty_turn_resets_the_blank_counter() {
        let mut engine = Kernel::new(None);
        engine.observe(blank_turn());
        assert_eq!(engine.state().provider.empty_turns, 1);
        let decision = engine.observe(Observation::ProviderTurn(ProviderTurnObservation {
            aborted: false,
            done: false,
            tool_calls: 1,
            empty: false,
            truncated: false,
            blocked: false,
        }));
        assert_eq!(decision.transition, Transition::ToolsStage);
        assert_eq!(engine.state().provider.empty_turns, 0);
    }

    #[test]
    fn a_new_turn_restores_the_overflow_recovery() {
        let mut engine = started_engine();
        engine.observe(provider_error(false, false, true));
        assert!(engine.state().provider.overflow_recovered);
        engine.begin_provider_turn();
        assert!(!engine.state().provider.overflow_recovered);
    }

    fn goal_check(aborted: bool, present: bool, satisfied: bool) -> GoalCheckObservation {
        GoalCheckObservation {
            aborted,
            goal_present: present,
            satisfied,
        }
    }

    #[test]
    fn the_goal_gate_retries_once_then_records_exhaustion() {
        let mut engine = Kernel::new(None);
        let first = engine.goal_checked(goal_check(false, true, false));
        assert_eq!(
            first.action,
            GoalGateAction::Continue {
                attempt: 1,
                max_attempts: 2,
            }
        );
        assert_eq!(engine.state().goal.retries, 1);

        let second = engine.goal_checked(goal_check(false, true, false));
        assert_eq!(second.action, GoalGateAction::SettleIncomplete);
        assert!(engine.state().goal.exhausted);
    }

    #[test]
    fn the_no_goal_fast_path_leaves_the_counters_alone() {
        let mut engine = Kernel::new(None);
        let decision = engine.goal_checked(goal_check(false, false, true));
        assert_eq!(decision.action, GoalGateAction::Proceed);
        assert_eq!(engine.state().goal.retries, 0);
        assert!(!engine.state().goal.exhausted);
    }

    fn failed_check() -> VerificationObservation {
        VerificationObservation {
            aborted: false,
            required: true,
            verdict: crate::agent::kernel::signals::VerificationVerdict::Failed,
        }
    }

    #[test]
    fn the_verification_gate_spends_three_repairs_then_exhausts() {
        let mut engine = Kernel::new(None);
        for cycle in 1..=3 {
            let decision = engine.verification_checked(failed_check());
            assert_eq!(
                decision.action,
                VerificationAction::Repair {
                    cycle,
                    max_cycles: 3,
                }
            );
            assert_eq!(engine.state().verification.repair_cycles, cycle);
        }
        let exhausted = engine.verification_checked(failed_check());
        assert_eq!(
            exhausted.action,
            VerificationAction::Exhausted {
                attempt: 4,
                max_cycles: 3,
            }
        );
        assert!(engine.state().verification.exhausted);
    }

    #[test]
    fn the_no_check_fast_path_leaves_the_repair_budget_alone() {
        let mut engine = Kernel::new(None);
        let decision = engine.verification_checked(VerificationObservation {
            aborted: false,
            required: false,
            verdict: crate::agent::kernel::signals::VerificationVerdict::NotRun,
        });
        assert_eq!(decision.action, VerificationAction::NotRequired);
        assert_eq!(engine.state().verification.repair_cycles, 0);
        assert_eq!(
            engine.state().verification.outcome,
            VerificationOutcome::Pending
        );
    }

    fn completed_engine() -> Kernel {
        let mut engine = Kernel::new(None);
        let decision = engine.completion(&CompletionObservation {
            settled: Some(TerminalOutcome::Completed),
            aborted: false,
            recorded_status: Some("running".into()),
        });
        assert!(decision.finish_edge);
        engine
    }

    #[test]
    fn a_late_provider_event_cannot_reopen_a_settled_run() {
        let mut engine = completed_engine();
        let late = engine.observe(Observation::ProviderEvent(ProviderEventObservation {
            kind: ProviderEventKind::Text,
        }));
        assert_eq!(late.transition, Transition::AlreadySettled);
        assert_eq!(
            late.action,
            TurnAction::AlreadySettled(TerminalOutcome::Completed)
        );
        assert_eq!(engine.state().phase, Phase::Settled);
        assert_eq!(engine.state().pending, PendingAction::Settle);
        assert!(!engine.state().provider.stream_started);
    }

    #[test]
    fn a_late_settlement_cannot_replace_the_first_terminal_outcome() {
        let mut engine = started_engine();
        let failed = engine.observe(provider_error(false, false, false));
        assert_eq!(failed.transition, Transition::SettleFailed);
        let recorded = engine.terminal().cloned();
        assert!(matches!(recorded, Some(TerminalOutcome::Failed(_))));

        let late = engine.observe(Observation::Settle(SettleObservation {
            desired: TerminalOutcome::Completed,
            aborted: false,
            already_terminal: true,
            recorded_status: Some("failed".into()),
        }));
        assert_eq!(late.transition, Transition::AlreadySettled);
        assert_eq!(engine.terminal().cloned(), recorded);
        assert_eq!(engine.state().phase, Phase::Settled);
    }

    #[test]
    fn a_late_turn_start_keeps_the_cancel_signal_and_the_settled_stage() {
        let mut engine = Kernel::new(Some(1));
        let stopped = engine.begin_turn(TurnStart::observe(true, false, 0, 1_000, false, 0, 0));
        assert_eq!(stopped.transition, Transition::AbortWins);
        assert!(engine.state().signals.cancel);

        let late = engine.begin_turn(TurnStart::observe(false, false, 0, 1_000, false, 0, 0));
        assert_eq!(late.transition, Transition::AlreadySettled);
        assert!(matches!(late.action, TurnAction::Stop { .. }));
        // Neither the stage nor the latched cancellation moved, and the late
        // start did not consume the grace turn.
        assert_eq!(engine.state().phase, Phase::Settled);
        assert_eq!(engine.state().pending, PendingAction::Settle);
        assert!(engine.state().signals.cancel);
        assert!(!engine.tools_disabled());
    }

    #[test]
    fn a_late_tool_batch_is_refused() {
        let mut engine = completed_engine();
        let action = engine.begin_tool_batch(vec![ToolCallSpec::classify(
            0,
            "view_file",
            &serde_json::json!({ "path": "src/main.rs" }),
        )]);
        assert_eq!(action, ToolBatchAction::Done);
        assert!(engine.state().tool_batch.is_none());
        assert_eq!(engine.state().phase, Phase::Settled);
    }

    #[test]
    fn a_late_verifying_entry_does_not_leave_the_settled_stage() {
        let mut engine = completed_engine();
        engine.enter_verifying();
        assert_eq!(engine.state().phase, Phase::Settled);
        assert_eq!(engine.state().pending, PendingAction::Settle);
    }

    #[test]
    fn verifying_clears_the_pending_provider_call() {
        let mut engine = Kernel::new(None);
        engine.begin_turn(TurnStart::observe(false, false, 0, 1_000, false, 0, 0));
        assert_eq!(engine.state().pending, PendingAction::CallProvider);
        engine.enter_verifying();
        assert_eq!(engine.state().phase, Phase::Verifying);
        assert_eq!(engine.state().pending, PendingAction::None);
    }

    #[test]
    fn the_plan_gate_always_lands_in_the_provider_stage() {
        let mut engine = Kernel::new(None);
        engine.begin_tool_batch(vec![ToolCallSpec::classify(
            0,
            "view_file",
            &serde_json::json!({ "path": "src/main.rs" }),
        )]);
        assert_eq!(engine.state().phase, Phase::Tools);
        let decision = engine.begin_turn(TurnStart::observe(false, false, 0, 1_000, true, 0, 0));
        assert_eq!(decision.transition, Transition::AwaitPlan);
        assert_eq!(engine.state().phase, Phase::Provider);
        assert_eq!(engine.state().pending, PendingAction::WaitForPlan);
    }

    #[test]
    fn a_late_completion_cannot_own_a_second_terminal_edge() {
        let mut engine = started_engine();
        engine.observe(provider_error(false, false, false));
        let recorded = engine.terminal().cloned();
        assert!(matches!(recorded, Some(TerminalOutcome::Failed(_))));

        let late = engine.completion(&CompletionObservation {
            settled: Some(TerminalOutcome::Completed),
            aborted: false,
            recorded_status: Some("failed".into()),
        });
        assert_eq!(late.transition, Transition::AlreadySettled);
        assert!(!late.finish_edge);
        assert!(!late.terminal_edge);
        assert!(late.telemetry.is_none());
        assert_eq!(engine.terminal().cloned(), recorded);
    }

    #[test]
    fn a_terminal_edge_settles_the_stage_and_keeps_the_first_outcome() {
        let mut engine = Kernel::new(None);
        let decision = engine.completion(&CompletionObservation {
            settled: Some(TerminalOutcome::Stopped { reason: None }),
            aborted: true,
            recorded_status: Some("aborted".into()),
        });
        assert!(decision.terminal_edge);
        assert!(decision.continue_loop);
        assert_eq!(engine.state().phase, Phase::Settled);
        assert_eq!(engine.state().pending, PendingAction::Settle);
        assert_eq!(
            engine.terminal().cloned(),
            Some(TerminalOutcome::Stopped { reason: None })
        );
    }

    #[test]
    fn the_stop_edge_latches_stopped_for_late_signals() {
        let mut engine = Kernel::new(None);
        engine.begin_turn(TurnStart::observe(true, false, 0, 1_000, false, 0, 0));
        assert_eq!(
            engine.terminal().cloned(),
            Some(TerminalOutcome::Stopped { reason: None })
        );

        let late = engine.observe(Observation::ProviderTurn(ProviderTurnObservation {
            aborted: false,
            done: true,
            tool_calls: 0,
            empty: false,
            truncated: false,
            blocked: false,
        }));
        assert_eq!(
            late.action,
            TurnAction::AlreadySettled(TerminalOutcome::Stopped { reason: None })
        );
        assert_eq!(engine.state().provider.empty_turns, 0);
    }

    /// `Phase` and `PendingAction` are two halves of one fact: every stage may
    /// only be paired with the waits that belong to it.
    fn assert_paired(engine: &Kernel) {
        let state = engine.state();
        let paired = match state.phase {
            Phase::Provider => matches!(
                state.pending,
                PendingAction::None | PendingAction::CallProvider | PendingAction::WaitForPlan
            ),
            Phase::Tools => state.pending == PendingAction::RunTools,
            Phase::Verifying => state.pending == PendingAction::None,
            Phase::Settled => state.pending == PendingAction::Settle,
        };
        assert!(
            paired,
            "{:?} stage drifted to {:?}",
            state.phase, state.pending
        );
    }

    #[test]
    fn every_stage_keeps_phase_and_pending_paired() {
        let mut engine = Kernel::new(None);
        assert_paired(&engine);
        engine.begin_turn(TurnStart::observe(false, false, 0, 1_000, false, 0, 0));
        assert_paired(&engine);
        engine.begin_tool_batch(vec![ToolCallSpec::classify(
            0,
            "view_file",
            &serde_json::json!({ "path": "src/main.rs" }),
        )]);
        assert_paired(&engine);
        engine.finish_tool_batch(0);
        assert_paired(&engine);
        engine.enter_verifying();
        assert_paired(&engine);
        engine.completion(&CompletionObservation {
            settled: Some(TerminalOutcome::Completed),
            aborted: false,
            recorded_status: Some("running".into()),
        });
        assert_paired(&engine);
    }
}
