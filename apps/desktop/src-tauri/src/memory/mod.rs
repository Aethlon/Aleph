pub mod compression;
pub mod conversation;
pub mod decision;
pub mod execution;
pub mod graph_engine;
pub mod knowledge;
pub mod planning;
pub mod ranking;
pub mod repository;
pub mod retrieval;
pub mod schema;
pub mod semantic;

// HARU Memory System v2 Modules
pub mod constraint_memory;
pub mod continuity;
pub mod decision_graph;
pub mod domains;
pub mod episodic_memory;
pub mod extraction;
pub mod health;
pub mod layers;
pub mod pattern_memory;
pub mod preferences;
pub mod scheduler;
pub mod workers;

// Knowledge graph. Only a deprecation shim remains: the graph is the Vanta index
// (`crate::vanta::graph`), and this module exists solely because `lib.rs`
// registers `memory::graph::commands::*` and is owned elsewhere. It re-exports
// nothing — the `graph_nodes`/`graph_edges` payload types it used to publish live
// in `crate::vanta::graph` now, and a second copy of them is a second shape to
// keep in step.
pub mod graph;
pub mod shared;

#[cfg(test)]
pub mod load_tests;

pub use constraint_memory::{ConstraintMemoryEngine, MemoryConstraint};
pub use conversation::ConversationSummary;
pub use decision::Decision;
pub use decision_graph::{DecisionGraphManager, DecisionNode};
pub use domains::{MemoryDomain, MemoryDomainEngine};
pub use episodic_memory::{EpisodicMemoryEngine, EpisodicRecord};
pub use execution::ExecutionRecord;
pub use extraction::{ExtractionGate, ExtractionOutcome, Milestone};
pub use knowledge::KnowledgeFact;
pub use layers::{
    LayeredMemory, MemoryInspection, MemoryLayer, MemoryRecord, MemoryScope, MemoryStatus,
    RecallFilter, RememberInput, WorkingMemory,
};
pub use pattern_memory::{CodePattern, PatternMemoryEngine};
pub use planning::Plan;
pub use preferences::{
    Preference, PreferenceFilter, PreferenceInput, PreferenceKind, PreferenceScope,
};
pub use ranking::{rank_by_term_overlap, RankedItem};
pub use retrieval::{MemoryOverview, UnifiedSearchResult};
pub use semantic::SemanticResult;
