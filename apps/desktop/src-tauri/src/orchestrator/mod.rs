pub mod command;
pub mod events;
pub mod execution_loop;
pub mod roster;
pub mod state;
pub mod transitions;

pub use command::run_orchestrated_plan;
pub use events::{ExecutionAudit, OrchestratorEmit, StepRecord};
pub use execution_loop::{run_execution_loop, ExecutionLoopConfig, LoopResult};
pub use roster::{orchestration_plan, orchestration_roster};
pub use state::AgentState;
pub use transitions::{transition, OrchestratorEvent};
