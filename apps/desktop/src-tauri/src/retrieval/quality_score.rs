use crate::retrieval::evidence_node::EvidenceNode;
use std::collections::HashSet;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ContextQuality {
    pub coverage_score: f32,
    pub precision_score: f32,
    pub retrieval_cost_score: f32,
    pub answerability_score: f32,
}

pub fn evaluate_context_quality(nodes: &[EvidenceNode], query_terms: &[String]) -> ContextQuality {
    // 1. Coverage
    let query_term_set: HashSet<String> = query_terms.iter().map(|t| t.to_lowercase()).collect();
    let mut matched_terms = HashSet::new();
    for node in nodes {
        let node_name_lower = node.name.to_lowercase();
        let content_lower = node
            .content
            .as_ref()
            .map(|c| c.to_lowercase())
            .unwrap_or_default();
        for term in &query_term_set {
            if node_name_lower.contains(term) || content_lower.contains(term) {
                matched_terms.insert(term.clone());
            }
        }
    }
    let coverage_score = if query_term_set.is_empty() {
        1.0
    } else {
        matched_terms.len() as f32 / query_term_set.len() as f32
    };

    // 2. Precision
    let high_score_nodes = nodes.iter().filter(|n| n.importance_score > 0.5).count();
    let precision_score = if nodes.is_empty() {
        1.0
    } else {
        high_score_nodes as f32 / nodes.len() as f32
    };

    // 3. Cost (estimated token count)
    let total_chars: usize = nodes
        .iter()
        .map(|n| n.content.as_ref().map(|c| c.len()).unwrap_or(0))
        .sum();
    let retrieval_cost_score = total_chars as f32 / 4.0;

    // 4. Answerability
    let cost_penalty = if retrieval_cost_score > 12000.0 {
        0.5
    } else if retrieval_cost_score > 6000.0 {
        0.8
    } else {
        1.0
    };
    let answerability_score = (coverage_score * 0.6 + precision_score * 0.4) * cost_penalty;

    ContextQuality {
        coverage_score,
        precision_score,
        retrieval_cost_score,
        answerability_score,
    }
}
