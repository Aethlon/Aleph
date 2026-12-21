//! VANTA indexing layer: sparse influence matrices, direct indexes, the store.
//!
//! Three kinds of index, chosen for the access pattern each one serves:
//!
//! - **Direct** ([`direct`]) — name → id, path → id. A hash lookup, and the
//!   only index that must be correct for a *resolution* to be right.
//! - **Influence** ([`influence`]) — who is affected by a change. Sparse bitmaps,
//!   so expansion costs the frontier and not the repository.
//! - **Prefilter** ([`bloom`]) — "is there anything at all here?". A bloom filter
//!   answers no without touching the store, which is the case that dominates a
//!   poll loop over a large repository.
//!
//! ## Whole-graph questions
//!
//! Four modules answer questions about the graph as a whole rather than about one
//! changed entity:
//!
//! - [`cluster`] — Louvain community detection using modularity optimization and
//!   adaptive sub-community splitting.
//! - [`scc`] — Tarjan's algorithm, iterative with fixed-size call frames. Recursion
//!   is avoided to eliminate stack overflow on deep dependency graphs (200,000+ deep).
//! - [`dedup`] — MinHash and Jaro-Winkler over entity names. Uses union-find clustering
//!   to resolve non-transitive name similarities.
//! - [`analysis`] — shortest path, god nodes, Brandes betweenness. Shortest path
//!   explicitly reports truncation in its return type.
//!
//! ## Authority
//!
//! The store is authoritative; every index here is derived. That is not a
//! simplification — it is what makes [`VantaError::IndexDiverged`] recoverable by
//! [`Index::rebuild`] rather than by a restore, and it is why a corrupted
//! resident index costs a slow save rather than lost work.
//!
//! ## Sharding
//!
//! The id space is already shard-aware ([`EntityId`]) and the router is a trait,
//! so partitioning later is a new router rather than a relabelling. Today every
//! row is shard 0, and [`Index::shard_of`] is where a multi-shard build would
//! start reading.

pub mod analysis;
pub mod bloom;
pub mod cluster;
pub mod dedup;
pub mod direct;
pub mod emeans;
pub mod influence;
pub mod leiden;
pub mod scc;
pub mod snapshot;
pub mod store;
pub mod trigram;

pub use analysis::{
    centrality, god_nodes, god_nodes_per_community, shortest_path, shortest_path_anywhere,
    Centrality, CentralityReport, Direction, GodNode, PathOutcome, DEFAULT_GOD_NODE_LIMIT,
    DEFAULT_MAX_VISITED,
};
pub use bloom::{validate_config, BloomConfig, BloomPrefilter, PathPrefilter};
pub use cluster::{
    cohesion_score, label_communities, louvain, members, split_oversized, Communities, CommunityId,
    MAX_COMMUNITY_FRACTION, MIN_SPLIT_SIZE,
};
pub use dedup::{
    dedup_by_name, dedup_symbols_by_name, symbol_candidates, DedupCandidate, DedupCluster,
    DedupConfig, DedupResult, Signature,
};
pub use direct::{DirectIndex, NameHit};
pub use emeans::{emeans, graph_features, lloyd, EMeansConfig, EMeansResult};
pub use influence::{partition_by_confidence, EdgeDetail, InfluenceMatrix, FLOOR};
pub use leiden::refine_connected as leiden_refine;
pub use scc::{inverse_pairs, tarjan_scc, CycleId, CycleStore, SccGraph, StrongComponent};
pub use snapshot::{
    compile as compile_snapshot, compile_store, CompileStats, EdgeRef, EdgeSlice, PathHop,
    PathOptions, PathView, Snapshot, SnapshotCandidate, SnapshotError, SnapshotStats, SymbolView,
};
pub use store::{
    GraphInputs, Index, RemovalScope, Store, StoreBatch, StoreError, StoreRow, SymbolRow,
};
pub use trigram::{Candidates, TrigramIndex};

use vanta_core::{Budget, Domain, EpochSnapshot, Revision, VantaError};

/// A cheap read of the index's shape, for the budget and for diagnostics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct IndexStats {
    pub files: usize,
    pub symbols: u64,
    pub edges: usize,
    pub approx_bytes: u64,
    pub revision: u64,
}

impl IndexStats {
    pub fn empty() -> Self {
        IndexStats {
            files: 0,
            symbols: 0,
            edges: 0,
            approx_bytes: 0,
            revision: 0,
        }
    }
}

/// The index's view of one domain's freshness.
pub trait DomainEpochs {
    /// Epochs as a reader would record them.
    fn snapshot(&self) -> EpochSnapshot;
    /// Whether anything this reader cares about has moved since `recorded`.
    fn is_stale(&self, recorded: &EpochSnapshot) -> bool;
    /// The current revision.
    fn revision(&self) -> Revision;
    /// Domains whose epoch moved after `recorded`.
    fn moved_domains(&self, recorded: &EpochSnapshot) -> Vec<Domain>;
}

/// Where one tier should live, given the budget and observed pressure.
///
/// Thin on purpose. The per-entity tier decision belongs to the entity that owns
/// it, and the demotion latch belongs to `Resolver`, so this only answers the
/// question a caller has *before* it has done any work: may I build this resident
/// state at all?
pub fn may_reside(tier: vanta_core::Tier, budget: &Budget) -> bool {
    budget.allows_resident(tier)
}

/// Whether an error means "drop the index and rebuild" rather than "surface it".
pub fn is_recoverable(error: &VantaError) -> bool {
    error.needs_rebuild()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_index_reports_empty_stats() {
        assert_eq!(IndexStats::empty().files, 0);
        assert_eq!(IndexStats::empty().revision, 0);
    }

    #[test]
    fn a_diverged_index_is_the_only_recoverable_failure() {
        // The distinction the rebuild path depends on.
        assert!(is_recoverable(&VantaError::IndexDiverged {
            detail: "x".into()
        }));
        assert!(is_recoverable(&VantaError::SchemaMismatch {
            expected: 2,
            found: 1
        }));
        assert!(!is_recoverable(&VantaError::UnknownEntity { id: 1 }));
    }

    #[test]
    fn a_cold_tier_is_never_eligible_to_be_resident() {
        let budget = Budget::default();
        assert!(!may_reside(vanta_core::Tier::Cold, &budget));
        assert!(may_reside(vanta_core::Tier::Hot, &budget));
    }
}
