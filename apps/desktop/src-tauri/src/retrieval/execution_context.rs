use crate::retrieval::compression::CompressedSegment;
use crate::retrieval::context_expansion::ExpansionTrace;
use crate::retrieval::evidence_node::EvidenceNode;
use crate::retrieval::evidence_path::EvidencePath;
use crate::retrieval::quality_score::ContextQuality;
use crate::retrieval::query_analysis::TaskType;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ExecutionContext {
    pub task_type: TaskType,
    pub query_terms: Vec<String>,
    pub ranked_nodes: Vec<EvidenceNode>,
    pub compressed_segments: Vec<CompressedSegment>,
    pub quality: ContextQuality,
    pub traces: Vec<ExpansionTrace>,
    pub evidence_paths: Vec<EvidencePath>,
    pub primary_symbols: Vec<String>,
    pub dependency_paths: Vec<String>,
    /// Knowledge facts relevant to this context (from memory store)
    #[serde(default)]
    pub knowledge_facts: Vec<crate::memory::KnowledgeFact>,
    /// Similar plans found in memory
    #[serde(default)]
    pub similar_plans: Vec<crate::memory::Plan>,
    /// Related decisions from memory
    #[serde(default)]
    pub related_decisions: Vec<crate::memory::Decision>,
}
