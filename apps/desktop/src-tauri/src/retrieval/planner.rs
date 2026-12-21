use crate::retrieval::execution_context::ExecutionContext;
use crate::retrieval::query_analysis::TaskType;
use std::collections::HashSet;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Default)]
pub enum StepKind {
    #[default]
    ReadFile,
    ReadLines,
    SearchReferences,
    SearchDependencies,
    GenerateExplanation,
    CreatePatch,
    ApplyPatch,
    RunCommand,
    Validate,
    RetrieveMore,
    Stop,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ExecutionStep {
    pub step_index: usize,
    pub kind: StepKind,
    pub description: String,
    pub target_file: Option<String>,
    pub target_symbol: Option<String>,
    pub check_command: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq)]
pub enum PlanRisk {
    Low,
    Medium,
    High,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ExecutionPlan {
    pub steps: Vec<ExecutionStep>,
    pub risk_level: PlanRisk,
    pub allowed_scope: Vec<String>,
    pub validation_requirements: Vec<String>,
    pub escalation_policy: String,
    pub stop_condition: String,
}

impl ExecutionPlan {
    pub fn build(context: &ExecutionContext) -> Self {
        let mut allowed_scope_set = HashSet::new();
        let mut has_rust = false;
        let mut has_js_ts = false;

        for node in &context.ranked_nodes {
            allowed_scope_set.insert(node.file_path.clone());
            if node.file_path.ends_with(".rs") {
                has_rust = true;
            }
            if node.file_path.ends_with(".ts")
                || node.file_path.ends_with(".tsx")
                || node.file_path.ends_with(".js")
                || node.file_path.ends_with(".jsx")
            {
                has_js_ts = true;
            }
        }
        let allowed_scope: Vec<String> = allowed_scope_set.into_iter().collect();

        // 1. Determine Risk Level
        let risk_level = match context.task_type {
            TaskType::Explain | TaskType::Search | TaskType::Navigate | TaskType::Review => {
                PlanRisk::Low
            }
            TaskType::Edit | TaskType::Refactor | TaskType::Debug => {
                if allowed_scope.len() <= 2 {
                    PlanRisk::Medium
                } else {
                    PlanRisk::High
                }
            }
            TaskType::Create | TaskType::Validation | TaskType::Test => PlanRisk::High,
        };

        // 2. Automated Validation Builder
        let mut validation_requirements = Vec::new();
        let is_read_only = matches!(
            context.task_type,
            TaskType::Explain | TaskType::Search | TaskType::Navigate | TaskType::Review
        );

        if !is_read_only {
            if has_rust {
                match risk_level {
                    PlanRisk::Low => {
                        validation_requirements.push("cargo check".to_string());
                    }
                    PlanRisk::Medium | PlanRisk::High => {
                        validation_requirements.push("cargo check".to_string());
                        validation_requirements.push("cargo test".to_string());
                    }
                }
            }
            if has_js_ts {
                match risk_level {
                    PlanRisk::Low => {
                        validation_requirements.push("npm run build".to_string());
                    }
                    PlanRisk::Medium | PlanRisk::High => {
                        validation_requirements.push("npm run build".to_string());
                        validation_requirements.push("npm run test".to_string());
                    }
                }
            }
        }

        // 3. Fallback: Low Confidence Check
        if context.quality.answerability_score < 0.45 || context.ranked_nodes.is_empty() {
            return ExecutionPlan {
                steps: vec![
                    ExecutionStep {
                        step_index: 1,
                        kind: StepKind::RetrieveMore,
                        description: format!(
                            "Confidence score ({:.2}) is below threshold (0.45). Retrieve more context using a more specific query.",
                            context.quality.answerability_score
                        ),
                        target_file: None,
                        target_symbol: None,
                        check_command: None },
                    ExecutionStep {
                        step_index: 2,
                        kind: StepKind::Stop,
                        description: "Stop execution due to insufficient confidence.".to_string(),
                        target_file: None,
                        target_symbol: None,
                        check_command: None },
                ],
                risk_level,
                allowed_scope,
                validation_requirements,
                escalation_policy: "Low confidence fallback active. Prompt user to clarify intent and suggest precise terms.".to_string(),
                stop_condition: "Confidence threshold not met.".to_string(),
            };
        }

        // 4. Generate Specific Execution Steps
        let mut steps = Vec::new();
        let primary_symbol = context.primary_symbols.first().cloned();
        let primary_node = context.ranked_nodes.first();
        let primary_file = primary_node.map(|n| n.file_path.clone());

        match context.task_type {
            TaskType::Explain => {
                // ReadFile(main) -> SearchReferences(App) -> ReadFile(App.tsx) -> GenerateExplanation
                steps.push(ExecutionStep {
                    step_index: 1,
                    kind: StepKind::ReadFile,
                    description: "Read the entrypoint file to check imports and setup.".to_string(),
                    target_file: primary_file.clone(),
                    target_symbol: None,
                    check_command: None,
                });
                if let Some(ref sym) = primary_symbol {
                    steps.push(ExecutionStep {
                        step_index: 2,
                        kind: StepKind::SearchReferences,
                        description: format!(
                            "Search references of symbol '{}' across workspace.",
                            sym
                        ),
                        target_file: None,
                        target_symbol: Some(sym.clone()),
                        check_command: None,
                    });
                }
                // Try to find a file different from primary_file if available
                let secondary_file = context
                    .ranked_nodes
                    .iter()
                    .map(|n| n.file_path.clone())
                    .find(|f| Some(f) != primary_file.as_ref());

                steps.push(ExecutionStep {
                    step_index: 3,
                    kind: StepKind::ReadFile,
                    description: "Read secondary code file to parse full implementation."
                        .to_string(),
                    target_file: secondary_file.or_else(|| primary_file.clone()),
                    target_symbol: None,
                    check_command: None,
                });
                steps.push(ExecutionStep {
                    step_index: 4,
                    kind: StepKind::GenerateExplanation,
                    description: "Synthesize findings and present rendering flow explanation."
                        .to_string(),
                    target_file: None,
                    target_symbol: None,
                    check_command: None,
                });
                steps.push(ExecutionStep {
                    step_index: 5,
                    kind: StepKind::Stop,
                    description: "Explanation task completed successfully.".to_string(),
                    target_file: None,
                    target_symbol: None,
                    check_command: None,
                });
            }
            TaskType::Search | TaskType::Navigate | TaskType::Review => {
                if let Some(ref sym) = primary_symbol {
                    steps.push(ExecutionStep {
                        step_index: 1,
                        kind: StepKind::SearchReferences,
                        description: format!(
                            "Search references to symbol '{}' to trace usages.",
                            sym
                        ),
                        target_file: None,
                        target_symbol: Some(sym.clone()),
                        check_command: None,
                    });
                }
                steps.push(ExecutionStep {
                    step_index: 2,
                    kind: StepKind::ReadFile,
                    description: "Read details of the primary matching file.".to_string(),
                    target_file: primary_file,
                    target_symbol: None,
                    check_command: None,
                });
                steps.push(ExecutionStep {
                    step_index: 3,
                    kind: StepKind::GenerateExplanation,
                    description: "Report search findings and paths back to user.".to_string(),
                    target_file: None,
                    target_symbol: None,
                    check_command: None,
                });
                steps.push(ExecutionStep {
                    step_index: 4,
                    kind: StepKind::Stop,
                    description: "Search task completed.".to_string(),
                    target_file: None,
                    target_symbol: None,
                    check_command: None,
                });
            }
            TaskType::Edit | TaskType::Refactor | TaskType::Debug => {
                steps.push(ExecutionStep {
                    step_index: 1,
                    kind: StepKind::ReadFile,
                    description: "Read source file content to locate modification points."
                        .to_string(),
                    target_file: primary_file.clone(),
                    target_symbol: None,
                    check_command: None,
                });
                steps.push(ExecutionStep {
                    step_index: 2,
                    kind: StepKind::CreatePatch,
                    description: "Create patch specifying modifications to target file."
                        .to_string(),
                    target_file: primary_file.clone(),
                    target_symbol: None,
                    check_command: None,
                });
                steps.push(ExecutionStep {
                    step_index: 3,
                    kind: StepKind::ApplyPatch,
                    description: "Apply modifications safely to workspace target.".to_string(),
                    target_file: primary_file,
                    target_symbol: None,
                    check_command: None,
                });
                let check_cmd = validation_requirements.first().cloned();
                steps.push(ExecutionStep {
                    step_index: 4,
                    kind: StepKind::Validate,
                    description: "Run compilation/lint commands to verify code validity."
                        .to_string(),
                    target_file: None,
                    target_symbol: None,
                    check_command: check_cmd,
                });
                steps.push(ExecutionStep {
                    step_index: 5,
                    kind: StepKind::Stop,
                    description: "Modifications successfully validated.".to_string(),
                    target_file: None,
                    target_symbol: None,
                    check_command: None,
                });
            }
            TaskType::Create => {
                steps.push(ExecutionStep {
                    step_index: 1,
                    kind: StepKind::CreatePatch,
                    description: "Create patch defining new files and structures.".to_string(),
                    target_file: primary_file.clone(),
                    target_symbol: None,
                    check_command: None,
                });
                steps.push(ExecutionStep {
                    step_index: 2,
                    kind: StepKind::ApplyPatch,
                    description: "Apply patch to write new code file to disk.".to_string(),
                    target_file: primary_file,
                    target_symbol: None,
                    check_command: None,
                });
                let check_cmd = validation_requirements.first().cloned();
                steps.push(ExecutionStep {
                    step_index: 3,
                    kind: StepKind::Validate,
                    description: "Validate build compiles cleanly with new file.".to_string(),
                    target_file: None,
                    target_symbol: None,
                    check_command: check_cmd,
                });
                steps.push(ExecutionStep {
                    step_index: 4,
                    kind: StepKind::Stop,
                    description: "Creation verification completed.".to_string(),
                    target_file: None,
                    target_symbol: None,
                    check_command: None,
                });
            }
            TaskType::Test => {
                steps.push(ExecutionStep {
                    step_index: 1,
                    kind: StepKind::ReadFile,
                    description: "Read implementation files to map functional constraints."
                        .to_string(),
                    target_file: primary_file.clone(),
                    target_symbol: None,
                    check_command: None,
                });
                steps.push(ExecutionStep {
                    step_index: 2,
                    kind: StepKind::CreatePatch,
                    description: "Write test cases matching expected behavior.".to_string(),
                    target_file: primary_file.clone(),
                    target_symbol: None,
                    check_command: None,
                });
                steps.push(ExecutionStep {
                    step_index: 3,
                    kind: StepKind::ApplyPatch,
                    description: "Apply test patch to the test suite files.".to_string(),
                    target_file: primary_file,
                    target_symbol: None,
                    check_command: None,
                });
                let test_cmd = validation_requirements
                    .iter()
                    .find(|cmd| cmd.contains("test"))
                    .cloned();
                steps.push(ExecutionStep {
                    step_index: 4,
                    kind: StepKind::Validate,
                    description: "Execute validation test suite.".to_string(),
                    target_file: None,
                    target_symbol: None,
                    check_command: test_cmd.or_else(|| validation_requirements.first().cloned()),
                });
                steps.push(ExecutionStep {
                    step_index: 5,
                    kind: StepKind::Stop,
                    description: "Test coverage validation finished.".to_string(),
                    target_file: None,
                    target_symbol: None,
                    check_command: None,
                });
            }
            TaskType::Validation => {
                let check_cmd = validation_requirements.first().cloned();
                steps.push(ExecutionStep {
                    step_index: 1,
                    kind: StepKind::Validate,
                    description: "Execute validation check directly on current target.".to_string(),
                    target_file: None,
                    target_symbol: None,
                    check_command: check_cmd,
                });
                steps.push(ExecutionStep {
                    step_index: 2,
                    kind: StepKind::Stop,
                    description: "Validation command execution completed.".to_string(),
                    target_file: None,
                    target_symbol: None,
                    check_command: None,
                });
            }
        }

        let escalation_policy = if risk_level == PlanRisk::High {
            "CRITICAL: If verification fails, immediately revert changes using git checkout/reset and report full compiler/test diagnostic output to user. Do not try blind fixes.".to_string()
        } else {
            "If verification fails, review compilation diagnostics, fix syntax errors, and re-run verification.".to_string()
        };

        ExecutionPlan {
            steps,
            risk_level,
            allowed_scope,
            validation_requirements,
            escalation_policy,
            stop_condition: if is_read_only {
                "Explanation formulated and presented successfully.".to_string()
            } else {
                "All validation steps run and pass successfully without compilation or runtime errors.".to_string()
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::retrieval::evidence_node::{EvidenceKind, EvidenceNode};
    use crate::retrieval::quality_score::ContextQuality;

    fn make_mock_context(
        task_type: TaskType,
        answerability: f32,
        files: Vec<&str>,
    ) -> ExecutionContext {
        let ranked_nodes = files
            .into_iter()
            .map(|f| EvidenceNode {
                id: format!("file:{}", f),
                name: f.split('/').next_back().unwrap().to_string(),
                kind: EvidenceKind::File,
                file_path: f.to_string(),
                line_start: 1,
                line_end: 1,
                col_start: 1,
                col_end: 1,
                importance_score: 0.8,
                content: Some("Mock content".to_string()),
                provenance: "seed".to_string(),
            })
            .collect();

        ExecutionContext {
            task_type,
            query_terms: vec!["mock".to_string()],
            ranked_nodes,
            compressed_segments: vec![],
            quality: ContextQuality {
                coverage_score: 1.0,
                precision_score: 1.0,
                retrieval_cost_score: 10.0,
                answerability_score: answerability,
            },
            traces: vec![],
            evidence_paths: vec![],
            primary_symbols: vec!["mock".to_string()],
            dependency_paths: vec![],
            knowledge_facts: vec![],
            similar_plans: vec![],
            related_decisions: vec![],
        }
    }

    #[test]
    fn test_low_confidence_fallback() {
        let ctx = make_mock_context(TaskType::Edit, 0.3, vec!["src/main.rs"]);
        let plan = ExecutionPlan::build(&ctx);
        assert_eq!(plan.steps.len(), 2);
        assert_eq!(plan.steps[0].kind, StepKind::RetrieveMore);
        assert_eq!(plan.steps[1].kind, StepKind::Stop);
    }

    #[test]
    fn test_explain_has_no_validation() {
        let ctx = make_mock_context(TaskType::Explain, 0.8, vec!["src/main.rs"]);
        let plan = ExecutionPlan::build(&ctx);
        assert_eq!(plan.risk_level, PlanRisk::Low);
        assert_eq!(plan.steps[0].kind, StepKind::ReadFile);
        assert_eq!(plan.steps[1].kind, StepKind::SearchReferences);
        assert_eq!(plan.steps[4].kind, StepKind::Stop);
        assert!(plan.validation_requirements.is_empty()); // Verify zero validation commands!
    }

    #[test]
    fn test_js_ts_medium_risk_plan() {
        let ctx = make_mock_context(TaskType::Edit, 0.8, vec!["src/App.tsx"]);
        let plan = ExecutionPlan::build(&ctx);
        assert_eq!(plan.risk_level, PlanRisk::Medium);
        assert_eq!(plan.steps[0].kind, StepKind::ReadFile);
        assert_eq!(plan.steps[1].kind, StepKind::CreatePatch);
        assert_eq!(plan.steps[2].kind, StepKind::ApplyPatch);
        assert_eq!(plan.steps[3].kind, StepKind::Validate);
        assert_eq!(plan.steps[4].kind, StepKind::Stop);
        assert_eq!(
            plan.validation_requirements,
            vec!["npm run build".to_string(), "npm run test".to_string()]
        );
    }
}
