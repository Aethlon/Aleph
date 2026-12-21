use crate::retrieval::answerability::AnswerabilityEngine;
use crate::retrieval::evidence_graph_builder::{EvidenceGraph, EvidenceGraphBuilder};
use crate::retrieval::evidence_ranker::EvidenceRanker;
use crate::retrieval::query_analysis::TaskType;
use rusqlite::Connection;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ExpansionTrace {
    pub path_id: String, // e.g., "R-100", "R-101"
    pub description: String,
    pub nodes_added: Vec<String>,
}

pub struct ContextExpansionEngine {
    pub max_depth: usize,
    pub max_nodes: usize,
    pub max_expansions: usize,
}

impl ContextExpansionEngine {
    pub fn new(max_depth: usize, max_nodes: usize, max_expansions: usize) -> Self {
        Self {
            max_depth,
            max_nodes,
            max_expansions,
        }
    }

    pub fn run_expansion(
        &self,
        conn: &Connection,
        seed_symbols: &[String],
        seed_files: &[String],
        task_type: &TaskType,
        concept_terms: &[String],
        ranker: &EvidenceRanker,
    ) -> Result<(EvidenceGraph, Vec<ExpansionTrace>), String> {
        let mut traces = Vec::new();

        // Phase 1: Build seed-level graph (depth 0)
        let builder_seed =
            EvidenceGraphBuilder::new(0, self.max_nodes / 2, self.max_expansions / 2);
        let mut graph = builder_seed.build(conn, seed_symbols, seed_files, "R-100", ranker)?;

        let initial_nodes: Vec<String> = graph.nodes.keys().cloned().collect();
        traces.push(ExpansionTrace {
            path_id: "R-100".to_string(),
            description: "Seed file and symbol retrieval".to_string(),
            nodes_added: initial_nodes,
        });

        // Phase 2: Bounded expansion loop gated by Answerability
        let mut current_depth = 1;
        while current_depth <= self.max_depth {
            let (can_answer, score, _paths) = AnswerabilityEngine::assess(
                &graph,
                task_type,
                seed_symbols,
                concept_terms,
                seed_files,
            );

            if can_answer {
                tracing::info!("Answerability satisfied at depth {} (score = {:.2}). Stopping graph expansion.", current_depth - 1, score);
                break;
            }

            let builder_level =
                EvidenceGraphBuilder::new(current_depth, self.max_nodes, self.max_expansions);
            let next_graph = builder_level.build(
                conn,
                seed_symbols,
                seed_files,
                &format!("R-10{}", current_depth),
                ranker,
            )?;

            let mut added_nodes = Vec::new();
            for (node_id, node) in next_graph.nodes {
                if let std::collections::hash_map::Entry::Vacant(e) = graph.nodes.entry(node_id) {
                    added_nodes.push(e.key().clone());
                    e.insert(node);
                }
            }

            for (from_id, edges) in next_graph.edges {
                let entry = graph.edges.entry(from_id).or_insert_with(Vec::new);
                for (to_id, edge_type) in edges {
                    if !entry.iter().any(|(t, e)| t == &to_id && e == &edge_type) {
                        entry.push((to_id, edge_type));
                    }
                }
            }

            traces.push(ExpansionTrace {
                path_id: format!("R-10{}", current_depth),
                description: format!("Context expansion depth {}", current_depth),
                nodes_added: added_nodes,
            });

            current_depth += 1;
        }

        Ok((graph, traces))
    }
}
