use super::state::AgentState;

/// Events that drive the orchestrator state machine forward.
///
/// The orchestrator receives an `OrchestratorEvent`, calls
/// `transition(state, event)` to get the next state, and then executes
/// the appropriate side effects for that state.
#[derive(Debug, Clone)]
pub enum OrchestratorEvent {
    /// A new user request arrived — start a fresh task cycle.
    TaskReceived,
    /// Context retrieval succeeded.
    RetrievalComplete,
    /// Planner produced a valid execution plan.
    PlanReady,
    /// The executor finished a step successfully.
    StepComplete,
    /// All steps in the plan have been executed.
    PlanExhausted,
    /// A step produced output that needs validation.
    ValidationRequired,
    /// Validation passed — the change is safe.
    ValidationPassed,
    /// Validation failed — recovery logic should run.
    ValidationFailed,
    /// Recovery engine decided on a strategy and updated the plan.
    RecoveryPlanned,
    /// Retry budget exhausted or user explicitly cancelled.
    Cancelled,
}

/// Pure state-transition function — no side effects.
///
/// Returns the new state, or `None` if the event is not valid for the
/// current state (which indicates a programming error in the orchestrator).
pub fn transition(state: &AgentState, event: &OrchestratorEvent) -> Option<AgentState> {
    match (state, event) {
        (AgentState::Idle, OrchestratorEvent::TaskReceived) => Some(AgentState::Retrieving),

        (AgentState::Retrieving, OrchestratorEvent::RetrievalComplete) => {
            Some(AgentState::Planning)
        }

        (AgentState::Planning, OrchestratorEvent::PlanReady) => Some(AgentState::Executing),

        (AgentState::Executing, OrchestratorEvent::StepComplete) => Some(AgentState::Executing),
        (AgentState::Executing, OrchestratorEvent::PlanExhausted) => Some(AgentState::Done),
        (AgentState::Executing, OrchestratorEvent::ValidationRequired) => {
            Some(AgentState::Validating)
        }

        (AgentState::Validating, OrchestratorEvent::ValidationPassed) => {
            Some(AgentState::Executing)
        }
        (AgentState::Validating, OrchestratorEvent::ValidationFailed) => {
            Some(AgentState::Recovering)
        }

        (AgentState::Recovering, OrchestratorEvent::RecoveryPlanned) => Some(AgentState::Executing),
        (AgentState::Recovering, OrchestratorEvent::Cancelled) => Some(AgentState::Done),

        // Cancellation is valid from any other active state.
        (
            AgentState::Retrieving
            | AgentState::Planning
            | AgentState::Executing
            | AgentState::Validating,
            OrchestratorEvent::Cancelled,
        ) => Some(AgentState::Done),

        _ => None, // Invalid transition
    }
}
