//! The query engine: compile a bounded `ContextPackage`, and reuse it well.
//!
//! A query answers "what does an agent need to work on this, and nothing more".
//! The two halves are separate concerns that a naive implementation conflates:
//!
//! - **Compiling** ([`compile`]) gathers matches, relationships, file spans and
//!   live state, then enforces the budget. Bounded is the point: the failure mode
//!   of a retrieval system is returning everything.
//! - **Reusing** ([`memo`]) decides whether a previous answer still stands, using
//!   the three tiers in [`invalidation`].
//!
//! The engine holds no state of its own beyond the memo table, and the memo table
//! holds nothing the store cannot rebuild. That is what keeps a restart cheap and
//! makes a stale cache a non-event.

pub mod compile;
pub mod deps;
pub mod fingerprint;
pub mod invalidation;
pub mod memo;

pub use compile::{compile, CompilationInput, Compiler};
pub use deps::{DepSet, DependencyGraph};
pub use fingerprint::{check_cutoff, CutoffVerdict, PackageFingerprint};
pub use invalidation::{assess, cutoff_and_trace, moved_domains, Acceptance, Freshness, Validity};
pub use memo::{Memo, MemoStats, MissReason};

use vanta_core::{Budget, EpochTable, Revision};

/// The whole query engine.
pub struct QueryEngine {
    memo: Memo,
    deps: DependencyGraph,
    budget: Budget,
    /// Ceiling on how many cached results one entity change may invalidate.
    ///
    /// Bounded because a shared utility can be a dependency of thousands of
    /// results, and a change that invalidates everything should say so rather
    /// than allocate everything.
    pub invalidation_limit: usize,
    /// Ceiling on cached results. The table is the only unbounded structure in
    /// the engine.
    pub memo_capacity: usize,
}

impl QueryEngine {
    pub fn new(budget: Budget) -> Self {
        QueryEngine {
            memo: Memo::new(1_024),
            deps: DependencyGraph::new(),
            budget,
            invalidation_limit: 4_096,
            memo_capacity: 1_024,
        }
    }

    pub fn budget(&self) -> &Budget {
        &self.budget
    }

    pub fn memo(&self) -> &Memo {
        &self.memo
    }

    pub fn memo_mut(&mut self) -> &mut Memo {
        &mut self.memo
    }

    pub fn dependencies(&self) -> &DependencyGraph {
        &self.deps
    }

    pub fn dependencies_mut(&mut self) -> &mut DependencyGraph {
        &mut self.deps
    }

    pub fn stats(&self) -> MemoStats {
        self.memo.stats()
    }

    /// Record a result and what it depends on.
    pub fn register(&mut self, result: u64, set: DepSet) {
        if let Err(e) = DependencyGraph::check_id(result) {
            // A malformed id is a programming error, not a runtime condition;
            // dropping the registration is better than aliasing it onto a live
            // result, and the caller learns from the missing entry.
            let _ = e;
            return;
        }
        self.deps.register(result, set);
    }

    /// How many cached results a change to `entity` invalidated.
    pub fn invalidate_entity(&mut self, entity: vanta_core::EntityId) -> usize {
        let affected = self.deps.invalidated_by(entity, self.invalidation_limit);
        for result in &affected {
            // The graph addresses results by id, the memo by its own key space.
            // `evict_result` is the bridge, so neither side has to know the
            // other's key convention.
            self.memo.evict_result(*result);
        }
        affected.len()
    }

    /// Whether a change of this class can invalidate anything.
    pub fn class_can_invalidate(&mut self, class: vanta_core::ChangeClass) -> bool {
        self.deps.class_can_invalidate(class)
    }

    /// Commit a new revision: bump the memo's notion of the world and report
    /// what that touched.
    ///
    /// Called once per committed batch. Returns how many cached results became
    /// stale, which is the number a save's cost is really made of.
    pub fn on_commit(
        &mut self,
        revision: Revision,
        epochs: &EpochTable,
        changed: &[vanta_core::EntityId],
    ) -> CommitReport {
        let mut report = CommitReport {
            revision,
            invalidated: 0,
            overflow: false,
            epoch_digest: 0,
        };
        for entity in changed {
            if self.deps.would_overflow(*entity, self.invalidation_limit) {
                report.overflow = true;
            }
            report.invalidated += self.invalidate_entity(*entity) as u32;
        }
        // Epochs are observed rather than stored: the engine is handed the table
        // at check time, so there is nothing to keep in sync here. Recorded so the
        // report says what state the invalidation was judged against.
        report.epoch_digest = epochs.snapshot().len();
        report
    }

    /// Drop everything. Cheap, and the reason the memo is not a cache of record.
    pub fn reset(&mut self) {
        self.memo.clear();
        self.deps.clear();
    }
}

impl Default for QueryEngine {
    fn default() -> Self {
        QueryEngine::new(Budget::default())
    }
}

/// What one commit cost.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommitReport {
    pub revision: Revision,
    /// Cached results evicted.
    pub invalidated: u32,
    /// Whether the invalidation limit was hit, so the count is a floor.
    pub overflow: bool,
    /// Domains observed at the time of the commit.
    pub epoch_digest: usize,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DepSet;
    use vanta_core::{ChangeClass, EntityId};

    fn id(n: u32) -> EntityId {
        EntityId::new(0, n)
    }

    fn set_of(entities: &[u32]) -> DepSet {
        let mut set = DepSet::new();
        for e in entities {
            set.record(id(*e));
        }
        set
    }

    /// The cache outcome, when this verdict accepted the result.
    ///
    /// `None` when a recompile is required — there is no cache outcome for
    /// "nothing was decided", and inventing one would let a caller treat a
    /// pending recompile as a hit.
    #[test]
    fn a_fresh_engine_is_empty() {
        let engine = QueryEngine::default();
        assert!(engine.memo().is_empty());
        assert!(engine.dependencies().is_empty());
        assert_eq!(engine.stats().entries, 0);
    }

    #[test]
    fn a_registered_result_is_invalidated_by_its_dependency() {
        let mut engine = QueryEngine::default();
        engine.register(1, set_of(&[10]));
        assert_eq!(engine.invalidate_entity(id(10)), 1);
    }

    #[test]
    fn an_unrelated_change_invalidates_nothing() {
        let mut engine = QueryEngine::default();
        engine.register(1, set_of(&[10]));
        assert_eq!(engine.invalidate_entity(id(11)), 0);
    }

    #[test]
    fn a_body_only_change_is_reported_as_incapable_of_invalidating() {
        // The reformat case. If this returned true, a 1,200-symbol formatting
        // pass would evict the entire memo.
        let mut engine = QueryEngine::default();
        assert!(!engine.class_can_invalidate(ChangeClass::BodyChange));
        assert!(!engine.class_can_invalidate(ChangeClass::Unchanged));
        assert!(engine.class_can_invalidate(ChangeClass::InterfaceChange));
    }

    #[test]
    fn a_commit_reports_what_it_invalidated() {
        let mut engine = QueryEngine::default();
        engine.register(1, set_of(&[10]));
        engine.register(2, set_of(&[11]));
        let table = EpochTable::new();
        let report = engine.on_commit(Revision::new(7), &table, &[id(10)]);
        assert_eq!(report.revision, Revision::new(7));
        assert_eq!(report.invalidated, 1);
        assert!(!report.overflow);
    }

    #[test]
    fn a_commit_reports_an_overflow_rather_than_silently_truncating() {
        let mut engine = QueryEngine::default();
        engine.invalidation_limit = 4;
        for result in 1..=10 {
            engine.register(result, set_of(&[99]));
        }
        let table = EpochTable::new();
        let report = engine.on_commit(Revision::new(1), &table, &[id(99)]);
        assert!(
            report.overflow,
            "the count is a floor, and the report says so"
        );
        assert_eq!(report.invalidated, 4);
    }

    #[test]
    fn an_out_of_range_result_id_is_not_registered() {
        let mut engine = QueryEngine::default();
        engine.register(u64::MAX, set_of(&[10]));
        assert!(engine.dependencies().is_empty());
    }

    #[test]
    fn resetting_empties_both_the_memo_and_the_graph() {
        let mut engine = QueryEngine::default();
        engine.register(1, set_of(&[10]));
        engine.reset();
        assert!(engine.dependencies().is_empty());
        assert_eq!(engine.invalidate_entity(id(10)), 0);
    }

    #[test]
    fn the_default_budget_is_the_shared_one() {
        // The engine must not invent its own limits; a user who configures
        // `max_index_memory_mb` expects it to apply.
        let engine = QueryEngine::default();
        assert_eq!(
            engine.budget().max_index_memory_mb,
            Budget::default().max_index_memory_mb
        );
    }
}
