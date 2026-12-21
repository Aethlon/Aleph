use crate::retrieval::planner::{ExecutionPlan, ExecutionStep, StepKind};
use crate::validator::DiagnosticError;
use serde::{Deserialize, Serialize};

// ── Retry Budget ──────────────────────────────────────────────────────────────

/// Tracks how many automated retries remain for the current task.
///
/// When `current` reaches `max`, further recovery attempts are escalated to
/// the user instead of being retried automatically.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RetryBudget {
    pub max: u32,
    pub current: u32,
}

impl RetryBudget {
    pub fn new(max: u32) -> Self {
        RetryBudget { max, current: 0 }
    }

    /// Returns true if at least one automatic retry is still allowed.
    pub fn can_retry(&self) -> bool {
        self.current < self.max
    }

    /// Consumes one retry token.
    pub fn consume(&mut self) {
        self.current += 1;
    }

    /// Resets the counter (e.g. after the user resolves an issue manually).
    pub fn reset(&mut self) {
        self.current = 0;
    }

    /// Fraction of budget consumed, 0.0–1.0.
    pub fn utilisation(&self) -> f32 {
        if self.max == 0 {
            1.0
        } else {
            self.current as f32 / self.max as f32
        }
    }
}

// ── Recovery Strategy ─────────────────────────────────────────────────────────

/// What the recovery engine should do when a step fails validation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum RecoveryStrategy {
    /// Re-submit the same patch/command after minor adjustments.
    RetryPatch,
    /// Gather more context before re-planning.
    RetrieveMoreContext,
    /// Roll back the last applied patch to the snapshot.
    RollbackPatch,
    /// Pause and surface the error to the user for manual intervention.
    EscalateToUser,
}

// ── Recovery Engine ───────────────────────────────────────────────────────────

/// Analyses validation failures and produces a recovery action.
pub struct RecoveryEngine {
    pub budget: RetryBudget,
    pub history_signatures: Vec<String>,
}

impl RecoveryEngine {
    pub fn new(max_retries: u32) -> Self {
        RecoveryEngine {
            budget: RetryBudget::new(max_retries),
            history_signatures: Vec::new(),
        }
    }

    /// Determines the appropriate `RecoveryStrategy` given the diagnostics
    /// produced by the validator and the current retry budget.
    pub fn decide_strategy(&self, diagnostics: &[DiagnosticError]) -> RecoveryStrategy {
        if !self.budget.can_retry() {
            return RecoveryStrategy::EscalateToUser;
        }

        // Loop Prevention: if the exact same diagnostic error repeated twice in a row, circuit-break!
        let current_sig = self.compute_diagnostic_signature(diagnostics);
        if let Some(last_sig) = self.history_signatures.last() {
            if last_sig == &current_sig && !current_sig.is_empty() {
                tracing::warn!("RecoveryEngine: Repetitive failure loop detected! Circuit-breaking to RetrieveMoreContext.");
                return RecoveryStrategy::RetrieveMoreContext;
            }
        }

        // Missing symbols almost always mean we need more context before retrying.
        let has_missing_symbol = diagnostics.iter().any(|d| {
            matches!(
                d.kind,
                crate::validator::DiagnosticKind::MissingSymbol
                    | crate::validator::DiagnosticKind::ImportError
            )
        });
        if has_missing_symbol {
            return RecoveryStrategy::RetrieveMoreContext;
        }

        // Type errors can often be fixed with a targeted patch retry.
        let has_type_error = diagnostics
            .iter()
            .any(|d| matches!(d.kind, crate::validator::DiagnosticKind::TypeError));
        if has_type_error {
            return RecoveryStrategy::RetryPatch;
        }

        // Build failures that aren't type errors likely mean the patch itself was bad.
        RecoveryStrategy::RollbackPatch
    }

    fn compute_diagnostic_signature(&self, diagnostics: &[DiagnosticError]) -> String {
        if diagnostics.is_empty() {
            return String::new();
        }
        let first = &diagnostics[0];
        format!(
            "{:?}:{}:{}",
            first.kind,
            first.file.as_deref().unwrap_or(""),
            first.message
        )
    }

    /// Patches additional recovery steps onto the front of an existing plan
    /// based on the decided strategy.
    ///
    /// Consumes one retry token.
    pub fn replan_recovery(&mut self, plan: &mut ExecutionPlan, diagnostics: &[DiagnosticError]) {
        let sig = self.compute_diagnostic_signature(diagnostics);
        self.history_signatures.push(sig);

        let strategy = self.decide_strategy(diagnostics);
        self.budget.consume();

        let mut extra_steps: Vec<ExecutionStep> = Vec::new();

        match strategy {
            RecoveryStrategy::RetryPatch => {
                extra_steps.push(ExecutionStep {
                    step_index: 0, // will be re-numbered by orchestrator
                    kind: StepKind::CreatePatch,
                    description: format!(
                        "Recovery: retry patch — {} diagnostics found",
                        diagnostics.len()
                    ),
                    target_file: diagnostics.first().and_then(|d| d.file.clone()),
                    target_symbol: None,
                    check_command: None,
                });
            }
            RecoveryStrategy::RetrieveMoreContext => {
                extra_steps.push(ExecutionStep {
                    step_index: 0,
                    kind: StepKind::RetrieveMore,
                    description: "Recovery: retrieve more context before re-attempting patch"
                        .to_string(),
                    target_file: None,
                    target_symbol: diagnostics.first().and_then(|d| {
                        // Heuristically extract a symbol name from the error message.
                        let words: Vec<&str> = d.message.split_whitespace().collect();
                        words
                            .iter()
                            .find(|&&w| w.starts_with('\'') || w.starts_with('`'))
                            .map(|s| s.trim_matches(|c| c == '\'' || c == '`').to_string())
                    }),
                    check_command: None,
                });
            }
            RecoveryStrategy::RollbackPatch => {
                // RollbackPatch is handled by the orchestrator via the snapshot manager;
                // we insert a Validate step so the orchestrator can confirm rollback success.
                extra_steps.push(ExecutionStep {
                    step_index: 0,
                    kind: StepKind::Validate,
                    description: "Recovery: validate after rollback".to_string(),
                    target_file: None,
                    target_symbol: None,
                    check_command: Some("cargo check".to_string()),
                });
            }
            RecoveryStrategy::EscalateToUser => {
                extra_steps.push(ExecutionStep {
                    step_index: 0,
                    kind: StepKind::Stop,
                    description: "Recovery: retry budget exhausted — escalating to user"
                        .to_string(),
                    target_file: None,
                    target_symbol: None,
                    check_command: None,
                });
            }
        }

        // Re-index and prepend the recovery steps.
        let offset = extra_steps.len();
        for s in plan.steps.iter_mut() {
            s.step_index += offset;
        }
        for (i, s) in extra_steps.iter_mut().enumerate() {
            s.step_index = i + 1;
        }
        extra_steps.append(&mut plan.steps);
        plan.steps = extra_steps;
    }
}
