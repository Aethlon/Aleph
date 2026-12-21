use crate::retrieval::evidence_graph_builder::EvidenceGraph;
use crate::retrieval::evidence_node::EvidenceKind;
use crate::retrieval::execution_context::ExecutionContext;
use crate::retrieval::query_analysis::TaskType;

#[derive(Debug, Clone, serde::Serialize)]
pub struct SymbolReference {
    pub name: String,
    pub file_path: String,
    pub line: usize,
    pub end_line: usize,
    pub kind: String,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct CodeRegionDetails {
    pub file_path: String,
    pub start_line: usize,
    pub end_line: usize,
    pub content: String,
    pub explanation: String,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct DependencyPathDetails {
    pub source_node: String,
    pub target_node: String,
    pub dependency_type: String,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct ValidationStepDetails {
    pub name: String,
    pub command: Option<String>,
    pub file_targets: Vec<String>,
    pub check_type: String,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct ObjectivePackage {
    pub objective: String,
    pub task_type: TaskType,
    pub confidence: f32,
    pub primary_symbols: Vec<SymbolReference>,
    pub supporting_symbols: Vec<SymbolReference>,
    pub code_regions: Vec<CodeRegionDetails>,
    pub dependency_paths: Vec<DependencyPathDetails>,
    pub validation_requirements: Vec<ValidationStepDetails>,
    pub suggested_tools: Vec<String>,
}

impl ObjectivePackage {
    pub fn build_from(query: &str, context: &ExecutionContext, graph: &EvidenceGraph) -> Self {
        let mut primary_symbols = Vec::new();
        let mut supporting_symbols = Vec::new();

        for node in &context.ranked_nodes {
            if node.kind != EvidenceKind::File && node.kind != EvidenceKind::Unknown {
                let sym_ref = SymbolReference {
                    name: node.name.clone(),
                    file_path: node.file_path.clone(),
                    line: node.line_start,
                    end_line: node.line_end,
                    kind: node.kind.as_str().to_string(),
                };
                if node.importance_score > 1.2 {
                    primary_symbols.push(sym_ref);
                } else {
                    supporting_symbols.push(sym_ref);
                }
            }
        }

        let code_regions = context
            .compressed_segments
            .iter()
            .map(|seg| CodeRegionDetails {
                file_path: seg.file_path.clone(),
                start_line: seg.line_start,
                end_line: seg.line_end,
                content: seg.content.clone(),
                explanation: format!("Retrieved via path: {}", seg.provenance),
            })
            .collect();

        let mut dependency_paths = Vec::new();
        for (from, edges) in &graph.edges {
            for (to, edge_type) in edges {
                dependency_paths.push(DependencyPathDetails {
                    source_node: from.clone(),
                    target_node: to.clone(),
                    dependency_type: edge_type.as_str().to_string(),
                });
            }
        }

        let mut validation_requirements = Vec::new();
        let mut has_rust = false;
        let mut has_js_ts = false;

        for node in &context.ranked_nodes {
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

        match context.task_type {
            TaskType::Edit | TaskType::Refactor | TaskType::Create | TaskType::Validation => {
                if has_rust {
                    validation_requirements.push(ValidationStepDetails {
                        name: "Cargo Check validation".to_string(),
                        command: Some("cargo check".to_string()),
                        file_targets: Vec::new(),
                        check_type: "compilation".to_string(),
                    });
                }
                if has_js_ts {
                    validation_requirements.push(ValidationStepDetails {
                        name: "TypeScript compilation check".to_string(),
                        command: Some("npm run build".to_string()),
                        file_targets: Vec::new(),
                        check_type: "compilation".to_string(),
                    });
                }
            }
            TaskType::Test => {
                if has_rust {
                    validation_requirements.push(ValidationStepDetails {
                        name: "Cargo Test execution".to_string(),
                        command: Some("cargo test".to_string()),
                        file_targets: Vec::new(),
                        check_type: "test".to_string(),
                    });
                }
                if has_js_ts {
                    validation_requirements.push(ValidationStepDetails {
                        name: "Vitest/Jest test execution".to_string(),
                        command: Some("npm run test".to_string()),
                        file_targets: Vec::new(),
                        check_type: "test".to_string(),
                    });
                }
            }
            _ => {}
        }

        let suggested_tools = match context.task_type {
            TaskType::Search | TaskType::Navigate | TaskType::Explain => {
                vec![
                    "read_file".to_string(),
                    "view_file".to_string(),
                    "grep_search".to_string(),
                ]
            }
            TaskType::Edit | TaskType::Refactor | TaskType::Create => {
                vec![
                    "replace_file_content".to_string(),
                    "write_to_file".to_string(),
                    "run_command".to_string(),
                ]
            }
            TaskType::Debug => {
                vec![
                    "view_file".to_string(),
                    "run_command".to_string(),
                    "replace_file_content".to_string(),
                ]
            }
            _ => vec!["read_file".to_string(), "run_command".to_string()],
        };

        ObjectivePackage {
            objective: query.to_string(),
            task_type: context.task_type.clone(),
            confidence: context.quality.answerability_score,
            primary_symbols,
            supporting_symbols,
            code_regions,
            dependency_paths,
            validation_requirements,
            suggested_tools,
        }
    }
}
