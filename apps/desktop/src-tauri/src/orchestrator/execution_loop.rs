use super::events::{ExecutionAudit, OrchestratorEmit, StepRecord};
use super::state::AgentState;
use super::transitions::{transition, OrchestratorEvent};
use crate::retrieval::executor::{execute_step_inner, StepExecutionResult};
use crate::retrieval::planner::{ExecutionPlan, StepKind};
use crate::retrieval::recovery::RecoveryEngine;
use crate::retrieval::snapshot::SnapshotManager;
use crate::validator::{
    self, DiagnosticError, DiagnosticKind, ValidationProfile, ValidationResult,
};

/// Configuration that the orchestrator reads before starting a task loop.
pub struct ExecutionLoopConfig {
    /// Absolute path to the project root (sandbox boundary).
    pub sandbox_root: String,
    /// Which validation profile to apply after patch steps.
    pub validation_profile: ValidationProfile,
    /// Maximum automatic retries before escalating to the user.
    pub max_retries: u32,
    /// Optional patch content to apply during patch steps.
    pub patch_content: Option<String>,
    /// Optional custom command for run command steps.
    pub custom_command: Option<String>,
    pub app_handle: Option<tauri::AppHandle>,
}

/// Result returned after the loop finishes (success or failure).
pub struct LoopResult {
    pub success: bool,
    pub audit: ExecutionAudit,
    pub step_records: Vec<StepRecord>,
    pub final_validation: Option<ValidationResult>,
}

/// Drives the full `Retrieving → Planning → Executing → Validating → Done`
/// lifecycle for a single task.
///
/// # Side effects
/// - Emits `OrchestratorEmit` events via the `emit` callback (sent to the frontend).
/// - Reads / writes files through `execute_step_inner`.
/// - Creates and restores snapshots via `SnapshotManager`.
///
/// # Contract
/// The function does NOT call `retrieve_context` or `plan_task` — the caller
/// is responsible for providing an already-built `ExecutionPlan`. This keeps
/// the loop focused purely on *execution* concerns.
pub fn run_execution_loop<F>(
    plan: &mut ExecutionPlan,
    config: &ExecutionLoopConfig,
    mut emit: F,
) -> LoopResult
where
    F: FnMut(OrchestratorEmit),
{
    let mut state = AgentState::Executing;
    let mut audit = ExecutionAudit::new();
    let mut records: Vec<StepRecord> = Vec::new();
    let mut recovery_engine = RecoveryEngine::new(config.max_retries);
    let snapshot_mgr = SnapshotManager::new(&config.sandbox_root);
    let mut snapshot_handle = None;
    let mut final_validation: Option<ValidationResult> = None;
    let mut step_cursor = 0usize;
    let mut total_iterations = 0usize;
    const MAX_TOTAL_STEPS: usize = 40;

    emit(OrchestratorEmit::StateChanged {
        new_state: state.to_string(),
    });

    'main_loop: loop {
        total_iterations += 1;
        if total_iterations > MAX_TOTAL_STEPS {
            tracing::warn!(
                "Orchestrator: Total step iterations reached limit ({}); circuit breaking loop.",
                MAX_TOTAL_STEPS
            );
            audit.error = Some(format!(
                "Execution halted: maximum iteration limit ({}) reached.",
                MAX_TOTAL_STEPS
            ));
            break 'main_loop;
        }

        match state {
            AgentState::Executing => {
                // Pick the next step from the plan.
                if step_cursor >= plan.steps.len() {
                    // All steps consumed.
                    let ev = OrchestratorEvent::PlanExhausted;
                    state = transition(&state, &ev).unwrap_or(AgentState::Done);
                    emit(OrchestratorEmit::StateChanged {
                        new_state: state.to_string(),
                    });
                    break 'main_loop;
                }

                let step = plan.steps[step_cursor].clone();

                emit(OrchestratorEmit::StepStarted {
                    step_index: step.step_index,
                    description: step.description.clone(),
                });

                // For patch steps: save a snapshot first.
                if matches!(step.kind, StepKind::ApplyPatch) && snapshot_handle.is_none() {
                    match snapshot_mgr.save("before_apply_patch") {
                        Ok(h) => {
                            emit(OrchestratorEmit::SnapshotEvent {
                                action: "saved".to_string(),
                                label: h.label.clone(),
                            });
                            snapshot_handle = Some(h);
                        }
                        Err(e) => {
                            tracing::warn!(
                                "Snapshot save failed: {}. Proceeding without rollback capability.",
                                e
                            );
                        }
                    }
                }

                let result = execute_step_inner(
                    config.app_handle.as_ref().unwrap(),
                    config.sandbox_root.clone(),
                    step.clone(),
                    config.patch_content.clone(),
                    config.custom_command.clone(),
                    None,
                    None,
                );

                let step_result = match result {
                    Ok(r) => r,
                    Err(e) => StepExecutionResult {
                        success: false,
                        output: String::new(),
                        error: Some(e),
                    },
                };

                emit(OrchestratorEmit::StepFinished {
                    step_index: step.step_index,
                    result: step_result.clone(),
                });

                records.push(StepRecord {
                    step: step.clone(),
                    result: step_result.clone(),
                });

                // After an ApplyPatch step — run validation.
                if matches!(step.kind, StepKind::ApplyPatch) && step_result.success {
                    let ev = OrchestratorEvent::ValidationRequired;
                    state = transition(&state, &ev).unwrap_or(AgentState::Validating);
                    emit(OrchestratorEmit::StateChanged {
                        new_state: state.to_string(),
                    });
                    // Don't advance step_cursor — stay on the same position
                    // but transition to Validating.
                    continue 'main_loop;
                }

                if !step_result.success {
                    // Non-patch step failure: just record and continue.
                    tracing::warn!("Step {} failed: {:?}", step.step_index, step_result.error);
                }

                step_cursor += 1;
            }

            AgentState::Validating => {
                let validation_result = match config.validation_profile {
                    ValidationProfile::None => ValidationResult::ok(),
                    ValidationProfile::Syntax => {
                        let mut r = validator::cargo::run_cargo_check(&config.sandbox_root);
                        r.merge(validator::tsc::run_tsc(&config.sandbox_root));
                        r
                    }
                    ValidationProfile::Build => {
                        let mut r = validator::cargo::run_cargo_check(&config.sandbox_root);
                        r.merge(validator::tsc::run_tsc(&config.sandbox_root));
                        r
                    }
                    ValidationProfile::Test => {
                        let mut r = run_shell_validation("cargo test", &config.sandbox_root);
                        let r2 = run_shell_validation("npm test", &config.sandbox_root);
                        r.merge(r2);
                        r
                    }
                    ValidationProfile::Full => {
                        let mut r = validator::cargo::run_cargo_check(&config.sandbox_root);
                        r.merge(validator::tsc::run_tsc(&config.sandbox_root));
                        r.merge(validator::eslint::run_eslint(&config.sandbox_root));
                        let r2 = run_shell_validation("cargo test", &config.sandbox_root);
                        r.merge(r2);
                        r
                    }
                };

                emit(OrchestratorEmit::ValidationCompleted {
                    result: validation_result.clone(),
                });

                final_validation = Some(validation_result.clone());

                if validation_result.success {
                    // Discard snapshot — no rollback needed.
                    if let Some(ref h) = snapshot_handle {
                        let _ = snapshot_mgr.discard(h);
                        emit(OrchestratorEmit::SnapshotEvent {
                            action: "discarded".to_string(),
                            label: h.label.clone(),
                        });
                        snapshot_handle = None;
                    }
                    let ev = OrchestratorEvent::ValidationPassed;
                    state = transition(&state, &ev).unwrap_or(AgentState::Executing);
                    emit(OrchestratorEmit::StateChanged {
                        new_state: state.to_string(),
                    });
                    step_cursor += 1;
                } else {
                    let ev = OrchestratorEvent::ValidationFailed;
                    state = transition(&state, &ev).unwrap_or(AgentState::Recovering);
                    emit(OrchestratorEmit::StateChanged {
                        new_state: state.to_string(),
                    });
                }
            }

            AgentState::Recovering => {
                let diagnostics: Vec<_> = final_validation
                    .as_ref()
                    .map(|v| v.errors.clone())
                    .unwrap_or_default();

                let strategy = recovery_engine.decide_strategy(&diagnostics);

                emit(OrchestratorEmit::RecoveryAction {
                    strategy: format!("{:?}", strategy),
                    retries_used: recovery_engine.budget.current,
                    retries_max: recovery_engine.budget.max,
                });

                // Rollback via snapshot if we need to.
                if strategy == crate::retrieval::recovery::RecoveryStrategy::RollbackPatch {
                    if let Some(ref h) = snapshot_handle {
                        match snapshot_mgr.restore(h) {
                            Ok(_) => {
                                emit(OrchestratorEmit::SnapshotEvent {
                                    action: "restored".to_string(),
                                    label: h.label.clone(),
                                });
                            }
                            Err(e) => {
                                tracing::error!("Snapshot restore failed: {}", e);
                            }
                        }
                        snapshot_handle = None;
                    }
                }

                // Patch the plan with recovery steps.
                recovery_engine.replan_recovery(plan, &diagnostics);

                if !recovery_engine.budget.can_retry() {
                    audit.error = Some("Retry budget exhausted".to_string());
                    let ev = OrchestratorEvent::Cancelled;
                    state = transition(&state, &ev).unwrap_or(AgentState::Done);
                } else {
                    let ev = OrchestratorEvent::RecoveryPlanned;
                    state = transition(&state, &ev).unwrap_or(AgentState::Executing);
                    // Restart from the front of the updated plan.
                    step_cursor = 0;
                }

                emit(OrchestratorEmit::StateChanged {
                    new_state: state.to_string(),
                });
            }

            AgentState::Done => {
                break 'main_loop;
            }

            // These states are handled externally (before calling this function).
            AgentState::Idle | AgentState::Retrieving | AgentState::Planning => {
                break 'main_loop;
            }
        }
    }

    let success =
        audit.error.is_none() && final_validation.as_ref().map(|v| v.success).unwrap_or(true);

    emit(OrchestratorEmit::TaskDone {
        success,
        summary: if success {
            "Task completed successfully.".to_string()
        } else {
            audit
                .error
                .clone()
                .unwrap_or_else(|| "Task failed.".to_string())
        },
        steps_executed: records.len(),
    });

    audit.success = success;

    LoopResult {
        success,
        audit,
        step_records: records,
        final_validation,
    }
}

fn run_shell_validation(command: &str, sandbox_root: &str) -> ValidationResult {
    let output = match crate::proc::hidden_cmd(if cfg!(target_os = "windows") {
        "cmd"
    } else {
        "sh"
    })
    .arg(if cfg!(target_os = "windows") {
        "/C"
    } else {
        "-c"
    })
    .arg(command)
    .current_dir(sandbox_root)
    .output()
    {
        Ok(o) => o,
        Err(e) => {
            return ValidationResult {
                success: false,
                errors: vec![DiagnosticError {
                    kind: DiagnosticKind::BuildFailure,
                    file: None,
                    line: None,
                    col: None,
                    code: None,
                    message: format!("Failed to launch '{}': {}", command, e),
                    source: "shell".to_string(),
                }],
                warnings: Vec::new(),
                raw_output: format!("Shell error: {}", e),
            };
        }
    };

    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    let combined = if stderr.is_empty() {
        stdout.clone()
    } else {
        format!("{}\n{}", stdout, stderr)
    };

    if output.status.success() {
        ValidationResult {
            success: true,
            errors: Vec::new(),
            warnings: Vec::new(),
            raw_output: combined,
        }
    } else {
        ValidationResult {
            success: false,
            errors: vec![DiagnosticError {
                kind: DiagnosticKind::TestFailure,
                file: None,
                line: None,
                col: None,
                code: None,
                message: format!(
                    "'{}' failed with exit code {:?}",
                    command,
                    output.status.code()
                ),
                source: "shell".to_string(),
            }],
            warnings: Vec::new(),
            raw_output: combined,
        }
    }
}
