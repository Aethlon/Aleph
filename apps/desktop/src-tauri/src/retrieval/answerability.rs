use crate::retrieval::evidence_graph_builder::EvidenceGraph;
use crate::retrieval::evidence_node::EvidenceKind;
use crate::retrieval::evidence_path::EvidencePath;
use crate::retrieval::query_analysis::TaskType;

#[derive(Debug, Clone)]
pub enum ProofRequirement {
    ExplainRenderFlow { target_symbol: String },
    ExplainReferenceFlow { target_symbol: String },
    GeneralSymbolDefinition { target_symbol: String },
    FileContextOnly { target_file: String },
    GenericFallback,
}

pub struct AnswerabilityEngine;

impl AnswerabilityEngine {
    pub fn determine_requirement(
        symbol_terms: &[String],
        concept_terms: &[String],
        file_terms: &[String],
    ) -> ProofRequirement {
        if let Some(sym) = symbol_terms.first() {
            let concept_lower: Vec<String> =
                concept_terms.iter().map(|c| c.to_lowercase()).collect();
            if concept_lower.iter().any(|c| c == "render" || c == "import") {
                ProofRequirement::ExplainRenderFlow {
                    target_symbol: sym.clone(),
                }
            } else if concept_lower
                .iter()
                .any(|c| c == "call" || c == "reference" || c == "use")
            {
                ProofRequirement::ExplainReferenceFlow {
                    target_symbol: sym.clone(),
                }
            } else {
                ProofRequirement::GeneralSymbolDefinition {
                    target_symbol: sym.clone(),
                }
            }
        } else if let Some(file) = file_terms.first() {
            ProofRequirement::FileContextOnly {
                target_file: file.clone(),
            }
        } else {
            ProofRequirement::GenericFallback
        }
    }

    pub fn assess(
        graph: &EvidenceGraph,
        _task_type: &TaskType,
        symbol_terms: &[String],
        concept_terms: &[String],
        file_terms: &[String],
    ) -> (bool, f32, Vec<EvidencePath>) {
        let req = Self::determine_requirement(symbol_terms, concept_terms, file_terms);
        let mut paths = Vec::new();

        match req {
            ProofRequirement::ExplainRenderFlow { target_symbol } => {
                let term_lower = target_symbol.to_lowercase();
                let mut symbol_node = None;
                for node in graph.nodes.values() {
                    if node.kind != EvidenceKind::File && node.name.to_lowercase() == term_lower {
                        symbol_node = Some(node);
                        break;
                    }
                }

                if let Some(s_node) = symbol_node {
                    let file_s_id = format!("file:{}", s_node.file_path);
                    let mut imported_by_file = None;

                    // Search graph edges to find if any other file node imports file_s_id
                    for (from_id, edges) in &graph.edges {
                        if from_id.starts_with("file:") && from_id != &file_s_id {
                            for (to_id, _edge_type) in edges {
                                if to_id == &file_s_id {
                                    imported_by_file = Some(from_id.clone());
                                    break;
                                }
                            }
                        }
                    }

                    if let Some(importing_file) = imported_by_file {
                        let proves_str = format!(
                            "Symbol {} (defined in {}) is imported and rendered by {}",
                            s_node.name,
                            s_node.file_path,
                            importing_file.trim_start_matches("file:")
                        );
                        paths.push(EvidencePath {
                            path_id: format!("P-{}", paths.len() + 1),
                            nodes: vec![importing_file, file_s_id, s_node.id.clone()],
                            proves: proves_str,
                        });
                        (true, 0.95, paths)
                    } else {
                        // We have definition but no importing/rendering file path resolved yet
                        let proves_str = format!(
                            "Symbol {} definition found in {}, but import/render path is not yet resolved",
                            s_node.name, s_node.file_path
                        );
                        paths.push(EvidencePath {
                            path_id: format!("P-{}", paths.len() + 1),
                            nodes: vec![file_s_id, s_node.id.clone()],
                            proves: proves_str,
                        });
                        (false, 0.60, paths)
                    }
                } else {
                    (false, 0.15, paths)
                }
            }

            ProofRequirement::ExplainReferenceFlow { target_symbol } => {
                let term_lower = target_symbol.to_lowercase();
                let mut symbol_node = None;
                for node in graph.nodes.values() {
                    if node.kind != EvidenceKind::File && node.name.to_lowercase() == term_lower {
                        symbol_node = Some(node);
                        break;
                    }
                }

                if let Some(s_node) = symbol_node {
                    let mut caller_node = None;

                    // Trace caller-callee calls in edges
                    for (from_id, edges) in &graph.edges {
                        for (to_id, _edge_type) in edges {
                            if to_id == &s_node.id {
                                if let Some(caller) = graph.nodes.get(from_id) {
                                    caller_node = Some(caller);
                                    break;
                                }
                            }
                        }
                    }

                    if let Some(c_node) = caller_node {
                        let proves_str = format!(
                            "Symbol {} is referenced/called by {} in {}",
                            s_node.name, c_node.name, c_node.file_path
                        );
                        paths.push(EvidencePath {
                            path_id: format!("P-{}", paths.len() + 1),
                            nodes: vec![c_node.id.clone(), s_node.id.clone()],
                            proves: proves_str,
                        });
                        (true, 0.95, paths)
                    } else {
                        let proves_str = format!(
                            "Symbol {} definition found in {}, but caller references are not yet resolved",
                            s_node.name, s_node.file_path
                        );
                        paths.push(EvidencePath {
                            path_id: format!("P-{}", paths.len() + 1),
                            nodes: vec![format!("file:{}", s_node.file_path), s_node.id.clone()],
                            proves: proves_str,
                        });
                        (false, 0.50, paths)
                    }
                } else {
                    (false, 0.15, paths)
                }
            }

            ProofRequirement::GeneralSymbolDefinition { target_symbol } => {
                let term_lower = target_symbol.to_lowercase();
                let mut symbol_node = None;
                for node in graph.nodes.values() {
                    if node.kind != EvidenceKind::File && node.name.to_lowercase() == term_lower {
                        symbol_node = Some(node);
                        break;
                    }
                }

                if let Some(s_node) = symbol_node {
                    let file_id = format!("file:{}", s_node.file_path);
                    let proves_str = format!(
                        "Definition of symbol {} found in {}",
                        s_node.name, s_node.file_path
                    );
                    paths.push(EvidencePath {
                        path_id: format!("P-{}", paths.len() + 1),
                        nodes: vec![file_id, s_node.id.clone()],
                        proves: proves_str,
                    });
                    (true, 0.90, paths)
                } else {
                    (false, 0.10, paths)
                }
            }

            ProofRequirement::FileContextOnly { target_file } => {
                let file_lower = target_file.to_lowercase();
                let mut found_file = None;
                for node in graph.nodes.values() {
                    if node.kind == EvidenceKind::File
                        && node.name.to_lowercase().contains(&file_lower)
                    {
                        found_file = Some(node);
                        break;
                    }
                }

                if let Some(f_node) = found_file {
                    let proves_str = format!("File context for {} loaded", f_node.file_path);
                    paths.push(EvidencePath {
                        path_id: format!("P-{}", paths.len() + 1),
                        nodes: vec![f_node.id.clone()],
                        proves: proves_str,
                    });
                    (true, 0.85, paths)
                } else {
                    (false, 0.10, paths)
                }
            }

            ProofRequirement::GenericFallback => {
                let has_nodes = !graph.nodes.is_empty();
                if has_nodes {
                    (true, 0.70, paths)
                } else {
                    (false, 0.0, paths)
                }
            }
        }
    }
}
