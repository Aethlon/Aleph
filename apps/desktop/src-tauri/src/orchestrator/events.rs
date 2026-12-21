use crate::retrieval::executor::StepExecutionResult;
use crate::retrieval::planner::ExecutionStep;
use crate::validator::ValidationResult;
use serde::{Deserialize, Serialize};

/// Events emitted by the orchestrator during execution.
///
/// These are broadcast to the frontend via Tauri `emit` so the UI can
/// show real-time pipeline progress without polling.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", content = "payload")]
pub enum OrchestratorEmit {
    /// The orchestrator entered a new lifecycle state.
    StateChanged { new_state: String },

    /// A plan step started execution.
    StepStarted {
        step_index: usize,
        description: String,
    },

    /// A plan step finished (success or failure).
    StepFinished {
        step_index: usize,
        result: StepExecutionResult,
    },

    /// Validation ran and produced diagnostics.
    ValidationCompleted { result: ValidationResult },

    /// Recovery engine took an action.
    RecoveryAction {
        strategy: String,
        retries_used: u32,
        retries_max: u32,
    },

    /// The snapshot manager saved or restored a snapshot.
    SnapshotEvent {
        action: String, // "saved" | "restored" | "discarded"
        label: String,
    },

    /// The entire task is complete.
    TaskDone {
        success: bool,
        summary: String,
        steps_executed: usize,
    },

    /// Per-message context usage snapshot for the frontend dashboard.
    ContextUsageSnapshot {
        system_tokens: usize,
        dependency_map_tokens: usize,
        symbol_sig_tokens: usize,
        memory_tokens: usize,
        file_content_tokens: usize,
        conversation_tokens: usize,
        input_tokens: usize,
        output_tokens: usize,
        cached_tokens: usize,
        reasoning_tokens: usize,
        cost_usd: f64,
        session_total_cost: f64,
        budget_remaining: Option<f64>,
        tool_calls: Vec<ToolCallSummary>,
        retrieval_ms: u64,
        llm_ms: u64,
        total_ms: u64,
        answerability_score: f64,
        files_touched: Vec<String>,
        symbols_resolved: Vec<String>,
    },

    /// An unrecoverable error stopped the orchestrator.
    FatalError { message: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolCallSummary {
    pub name: String,
    pub count: usize,
    pub cost: f64,
}

/// Lightweight audit record written to the database after each task.
///
/// Gives a traceable breadcrumb for debugging: which retrieval context,
/// plan, patches, and validations were used for a given task.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExecutionAudit {
    /// UUID of the retrieval context used.
    pub retrieval_id: Option<String>,
    /// UUID of the plan that was executed.
    pub plan_id: Option<String>,
    /// UUIDs of all patches applied (in order).
    pub patch_ids: Vec<String>,
    /// UUIDs of all validation runs.
    pub validation_ids: Vec<String>,
    /// Final success status.
    pub success: bool,
    /// Optional error message if the task failed.
    pub error: Option<String>,
}

impl ExecutionAudit {
    pub fn new() -> Self {
        ExecutionAudit {
            retrieval_id: None,
            plan_id: None,
            patch_ids: Vec::new(),
            validation_ids: Vec::new(),
            success: false,
            error: None,
        }
    }
}

impl Default for ExecutionAudit {
    fn default() -> Self {
        Self::new()
    }
}

/// A summary record for a single step produced by the execution loop.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StepRecord {
    pub step: ExecutionStep,
    pub result: StepExecutionResult,
}
