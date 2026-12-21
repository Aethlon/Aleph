use serde::{Deserialize, Serialize};

/// The set of states an agent session can be in at any point in time.
///
/// Transitions are governed by `transitions.rs`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum AgentState {
    /// No active task. Waiting for a new user request.
    Idle,
    /// Retrieving context from the indexer. Before planning.
    Retrieving,
    /// Planner is building or revising the execution plan.
    Planning,
    /// Executor is running steps from the active plan.
    Executing,
    /// Validator is checking outputs after a patch was applied.
    Validating,
    /// A step failed validation. Recovery engine is deciding what to do.
    Recovering,
    /// Task is finished (either success or user-cancelled).
    Done,
}

impl std::fmt::Display for AgentState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AgentState::Idle => write!(f, "Idle"),
            AgentState::Retrieving => write!(f, "Retrieving"),
            AgentState::Planning => write!(f, "Planning"),
            AgentState::Executing => write!(f, "Executing"),
            AgentState::Validating => write!(f, "Validating"),
            AgentState::Recovering => write!(f, "Recovering"),
            AgentState::Done => write!(f, "Done"),
        }
    }
}
