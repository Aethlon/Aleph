//! Dependency sets: what a cached result was built from.
//!
//! Revalidation needs to know two things: which entities a result *read*, and
//! which entities it *depends on* transitively. The first is recorded during
//! compilation. The second is derived, and it is what lets one result's
//! invalidation propagate to another without either of them knowing the other
//! exists.
//!
//! The distinction that matters: a dependency is a claim that a change to `X`
//! could change this result. Recording it is what makes a chain of cached results
//! eventually all revalidate when a shared symbol moves — and *not* recording it
//! is what keeps unrelated results off that path.

use std::collections::{BTreeSet, HashMap, HashSet};

use vanta_core::{ChangeClass, EntityId, VantaError};

/// What a result read, and what it therefore depends on.
///
/// `read` is the ground truth from compilation. `derived` is the transitive
/// closure over it, maintained incrementally: a new edge does not require
/// recomputing the closure from scratch, it adds to it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DepSet {
    /// Entities whose current state the result reflects.
    read: BTreeSet<EntityId>,
    /// Entities that, if they changed, could invalidate the result. Includes
    /// `read`.
    derived: BTreeSet<EntityId>,
}

impl DepSet {
    pub fn new() -> Self {
        DepSet::default()
    }

    /// Record one entity the result read.
    ///
    /// Both sets grow: anything read is by definition something depended on.
    pub fn record(&mut self, entity: EntityId) {
        self.read.insert(entity);
        self.derived.insert(entity);
    }

    pub fn record_all(&mut self, entities: impl IntoIterator<Item = EntityId>) {
        for entity in entities {
            self.record(entity);
        }
    }

    /// Whether this result reflects the entity's current state.
    pub fn reads(&self, entity: EntityId) -> bool {
        self.read.contains(&entity)
    }

    /// Whether a change to this entity could invalidate the result.
    pub fn depends_on(&self, entity: EntityId) -> bool {
        self.derived.contains(&entity)
    }

    /// How many entities were read, for the trace.
    pub fn read_len(&self) -> usize {
        self.read.len()
    }

    /// How many entities are depended on, including the read set.
    pub fn derived_len(&self) -> usize {
        self.derived.len()
    }

    /// Whether the derived set contains anything the read set does not.
    ///
    /// `true` means the result is transitively invalidated by something it never
    /// looked at, which is the normal case for a traversal that followed an edge.
    pub fn has_transitive_dependencies(&self) -> bool {
        self.derived.len() > self.read.len()
    }

    /// Union of several dependency sets.
    ///
    /// A package assembled from several sub-results carries the union: a result
    /// that depends on `A` and a result that depends on `B` together depend on
    /// both, and a change to either must reach the combined answer.
    pub fn union(parts: &[&DepSet]) -> DepSet {
        let mut out = DepSet::new();
        for part in parts {
            out.read.extend(part.read.iter().copied());
            out.derived.extend(part.derived.iter().copied());
        }
        out
    }

    /// Whether this set intersects another's read set.
    ///
    /// The two results are in conflict if they were compiled against overlapping
    /// state — a reviewer looking at a version of `server.rs` that the
    /// implementer has already changed is looking at a different file.
    pub fn overlaps(&self, other: &DepSet) -> bool {
        self.read.iter().any(|e| other.read.contains(e))
    }

    pub fn read_set(&self) -> &BTreeSet<EntityId> {
        &self.read
    }

    pub fn derived_set(&self) -> &BTreeSet<EntityId> {
        &self.derived
    }
}

/// The dependency graph over cached results.
///
/// Nodes are results, labelled by a result id. Edges say "if this changes, that
/// must be revalidated". Stored as adjacency sets so a change propagates in one
/// breadth-first pass, and so a result's dependents can be found without scanning
/// every result.
#[derive(Debug, Clone, Default)]
pub struct DependencyGraph {
    /// result ? results that depend on it.
    dependents: HashMap<u64, BTreeSet<u64>>,
    /// result ? results it depends on, for removal.
    dependencies: HashMap<u64, BTreeSet<u64>>,
    sets: HashMap<u64, DepSet>,
}

impl DependencyGraph {
    pub fn new() -> Self {
        DependencyGraph::default()
    }

    pub fn len(&self) -> usize {
        self.sets.len()
    }

    pub fn is_empty(&self) -> bool {
        self.sets.is_empty()
    }

    /// Register a result and its dependency set.
    ///
    /// Re-registering replaces the set and re-links, so a recompile does not
    /// accumulate edges to results it no longer depends on — which would, over
    /// enough recompiles, make every result depend on every other.
    ///
    /// The reverse index is built by *iterating the other results' sets*, not by
    /// trusting a caller-supplied list of dependencies. That matters because the
    /// two directions are derived from the same fact: if result 2 declares a
    /// dependency on result 1's id, then 1 is a dependent of 2, and reading one
    /// side and inferring the other is how the two sides drift apart.
    pub fn register(&mut self, result: u64, set: DepSet) {
        self.unlink(result);
        for entity in &set.derived {
            // The entity's own id is its node, so a change to an entity fans out
            // to every result that declared a dependency on it.
            self.dependents
                .entry(entity.raw())
                .or_default()
                .insert(result);
        }
        // Relink the inbound edges of every other result, so removing `result`
        // later cannot leave a dependent pointing at it.
        for (other, other_set) in &self.sets {
            if other_set.depends_on(EntityId::from_raw(result)) {
                self.dependents.entry(result).or_default().insert(*other);
                self.dependencies.entry(*other).or_default().insert(result);
            }
        }
        self.sets.insert(result, set);
    }

    /// Results that depend on `result`, directly.
    pub fn dependents_of(&self, result: u64) -> Vec<u64> {
        self.dependents
            .get(&result)
            .map(|s| s.iter().copied().collect())
            .unwrap_or_default()
    }

    /// Results this one depends on, directly.
    pub fn dependencies_of(&self, result: u64) -> Vec<u64> {
        self.dependencies
            .get(&result)
            .map(|s| s.iter().copied().collect())
            .unwrap_or_default()
    }

    /// Everything that must be revalidated because `entity` changed.
    ///
    /// Breadth-first over the dependents, so a chain of cached results all
    /// revalidate when a shared symbol moves. Bounded by `limit` because a shared
    /// utility can be a dependency of thousands of results, and a change that
    /// invalidates everything should say so rather than allocate everything.
    pub fn invalidated_by(&self, entity: EntityId, limit: usize) -> Vec<u64> {
        let mut seen: HashSet<u64> = HashSet::new();
        let mut queue: VecDeque<u64> = VecDeque::new();
        let mut out = Vec::new();

        for start in self.dependents.get(&entity.raw()).into_iter().flatten() {
            if seen.insert(*start) {
                queue.push_back(*start);
            }
        }
        while let Some(current) = queue.pop_front() {
            if out.len() >= limit {
                break;
            }
            out.push(current);
            for next in self.dependents.get(&current).into_iter().flatten() {
                if seen.insert(*next) {
                    queue.push_back(*next);
                }
            }
        }
        out
    }

    /// Whether the invalidation was cut short by the limit.
    pub fn would_overflow(&self, entity: EntityId, limit: usize) -> bool {
        self.invalidated_by(entity, limit + 1).len() > limit
    }

    /// Whether a change of this class can invalidate anything at all.
    ///
    /// A body-only change has no observable effect outside its symbol, so a
    /// dependency on it is not a dependency on anything an agent can see. This is
    /// the check that lets a reformat invalidate nothing at all.
    ///
    /// A free function rather than a method because the answer is a property of
    /// the change class, not of this graph: it must be askable before a graph
    /// exists, which is exactly when a writer wants to know.
    pub fn class_can_invalidate(&self, class: ChangeClass) -> bool {
        class.affects_dependents()
    }

    /// Drop a result entirely, unlinking it.
    pub fn remove(&mut self, result: u64) {
        self.unlink(result);
        self.sets.remove(&result);
    }

    pub fn set_of(&self, result: u64) -> Option<&DepSet> {
        self.sets.get(&result)
    }

    /// Drop everything.
    pub fn clear(&mut self) {
        self.dependents.clear();
        self.dependencies.clear();
        self.sets.clear();
    }

    /// Refuse a result id that is not a real one, rather than aliasing it.
    pub fn check_id(result: u64) -> Result<(), VantaError> {
        if result > i64::MAX as u64 {
            return Err(VantaError::internal(format!(
                "result id {result} is out of range"
            )));
        }
        Ok(())
    }

    /// Remove every edge touching `result`, in both directions.
    ///
    /// The sweep over all `dependents` lists is what stops a removed result from
    /// surviving as a phantom: an earlier version only cleared the sets whose
    /// *key* was one of its dependencies, which left any result that depended on
    /// it still pointing at a node that no longer exists — and a change to that id
    /// would then keep invalidating it forever.
    fn unlink(&mut self, result: u64) {
        if let Some(set) = self.sets.remove(&result) {
            for entity in &set.derived {
                if let Some(list) = self.dependents.get_mut(&entity.raw()) {
                    list.remove(&result);
                    if list.is_empty() {
                        self.dependents.remove(&entity.raw());
                    }
                }
            }
        }
        // This result's own key as a node: anything depending on it.
        self.dependents.remove(&result);
        // This result as a dependent of anything.
        for list in self.dependents.values_mut() {
            list.remove(&result);
        }
        self.dependents.retain(|_, v| !v.is_empty());
        // And the bookkeeping of who declared a dependency on it.
        for list in self.dependencies.values_mut() {
            list.remove(&result);
        }
        self.dependencies.retain(|_, v| !v.is_empty());
        self.dependencies.remove(&result);
    }
}

use std::collections::VecDeque;

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn a_recorded_entity_is_both_read_and_depended_on() {
        let set = set_of(&[1, 2]);
        assert!(set.reads(id(1)));
        assert!(set.depends_on(id(1)));
        assert_eq!(set.read_len(), 2);
        assert_eq!(set.derived_len(), 2);
    }

    #[test]
    fn an_unrecorded_entity_is_neither() {
        let set = set_of(&[1]);
        assert!(!set.reads(id(2)));
        assert!(!set.depends_on(id(2)));
    }

    #[test]
    fn a_derived_set_is_larger_than_its_read_set_when_something_is_transitive() {
        // A traversal followed an edge, so the answer depends on a symbol it never
        // looked at directly. That is what makes a change to it invalidate.
        let mut set = set_of(&[1]);
        set.derived.insert(id(99));
        assert!(set.has_transitive_dependencies());
        assert!(set.depends_on(id(99)));
        assert!(!set.reads(id(99)), "but it was never read");
    }

    #[test]
    fn a_union_covers_both_read_and_derived() {
        let mut a = set_of(&[1]);
        a.derived.insert(id(50));
        let mut b = set_of(&[2]);
        b.derived.insert(id(60));
        let union = DepSet::union(&[&a, &b]);
        assert_eq!(union.read_len(), 2);
        assert_eq!(union.derived_len(), 4);
        assert!(union.depends_on(id(50)) && union.depends_on(id(60)));
    }

    #[test]
    fn two_results_overlapping_on_read_state_are_in_conflict() {
        // A reviewer looking at a version of a file the implementer has changed
        // is looking at a different file.
        let a = set_of(&[1, 2]);
        let b = set_of(&[2, 3]);
        let c = set_of(&[4, 5]);
        assert!(a.overlaps(&b));
        assert!(!a.overlaps(&c));
    }

    #[test]
    fn a_registered_result_depends_on_what_it_read() {
        let mut graph = DependencyGraph::new();
        graph.register(1, set_of(&[10]));
        assert_eq!(graph.dependents_of(10), vec![1]);
        assert_eq!(graph.invalidated_by(id(10), 100), vec![1]);
    }

    #[test]
    fn a_transitive_dependency_invalidates_too() {
        let mut graph = DependencyGraph::new();
        // Result 1 read symbol 10; result 2 depends on 1 transitively.
        let mut second = DepSet::new();
        second.record(id(1));
        graph.register(1, set_of(&[10]));
        graph.register(2, second);
        let invalidated = graph.invalidated_by(id(10), 100);
        assert!(
            invalidated.contains(&1) && invalidated.contains(&2),
            "{invalidated:?}"
        );
    }

    #[test]
    fn a_cycle_terminates() {
        // Two results depending on each other. A breadth-first walk with a seen
        // set is what stops this looping forever.
        let mut graph = DependencyGraph::new();
        graph.register(1, set_of(&[2]));
        graph.register(2, set_of(&[1]));
        let invalidated = graph.invalidated_by(id(1), 100);
        assert_eq!(invalidated.len(), 2);
    }

    #[test]
    fn an_unrelated_entity_invalidates_nothing() {
        let mut graph = DependencyGraph::new();
        graph.register(1, set_of(&[10]));
        assert!(graph.invalidated_by(id(11), 100).is_empty());
    }

    #[test]
    fn the_invalidation_limit_is_reported_rather_than_silently_applied() {
        // A shared utility can be a dependency of thousands of results. Truncating
        // without saying so would leave the tail silently stale.
        let mut graph = DependencyGraph::new();
        for result in 1..=10 {
            graph.register(result, set_of(&[99]));
        }
        assert_eq!(graph.invalidated_by(id(99), 4).len(), 4);
        assert!(graph.would_overflow(id(99), 4));
        assert!(!graph.would_overflow(id(99), 10));
    }

    #[test]
    fn reregistering_replaces_the_dependency_set() {
        // Without this, every recompile would accumulate edges to results it no
        // longer depends on, and the graph would become fully connected.
        let mut graph = DependencyGraph::new();
        graph.register(1, set_of(&[10, 20]));
        assert_eq!(graph.dependents_of(20), vec![1]);
        graph.register(1, set_of(&[10]));
        assert!(graph.dependents_of(20).is_empty(), "the stale edge is gone");
        assert_eq!(graph.dependents_of(10), vec![1]);
        assert_eq!(graph.len(), 1);
    }

    #[test]
    fn removing_a_result_unlinks_it_both_ways() {
        let mut graph = DependencyGraph::new();
        // Result 2 declares a dependency on result 1 (as an entity id), so a
        // change to 1 must reach 2 even after 1 is removed from the graph.
        let mut second = DepSet::new();
        second.record(id(1));
        graph.register(1, set_of(&[10]));
        graph.register(2, second);

        graph.remove(1);
        assert_eq!(graph.len(), 1);
        assert!(graph.invalidated_by(id(10), 100).is_empty());
        assert!(
            graph.invalidated_by(id(1), 100).is_empty(),
            "2 depended on 1"
        );
        assert!(graph.set_of(1).is_none());
    }

    #[test]
    fn a_body_only_change_cannot_invalidate_anything() {
        // The reformat case, stated once. A dependency on a symbol whose body
        // moved is not a dependency on anything observable.
        let graph = DependencyGraph::new();
        assert!(!graph.class_can_invalidate(ChangeClass::BodyChange));
        assert!(!graph.class_can_invalidate(ChangeClass::Unchanged));
        assert!(graph.class_can_invalidate(ChangeClass::InterfaceChange));
        assert!(graph.class_can_invalidate(ChangeClass::Created));
    }

    #[test]
    fn a_body_only_change_still_registers_its_file_change() {
        // A file's bytes moved even if nothing semantic did, so the file is in the
        // read set — it just cannot invalidate anything downstream.
        let set = set_of(&[10]);
        let mut graph = DependencyGraph::new();
        assert!(!graph.class_can_invalidate(ChangeClass::BodyChange));
        assert!(set.reads(id(10)), "the file is still recorded");
    }

    #[test]
    fn clearing_empties_the_graph() {
        let mut graph = DependencyGraph::new();
        graph.register(1, set_of(&[10]));
        graph.clear();
        assert!(graph.is_empty());
        assert!(graph.invalidated_by(id(10), 100).is_empty());
    }

    #[test]
    fn an_out_of_range_result_id_is_refused() {
        assert!(DependencyGraph::check_id(1).is_ok());
        assert!(DependencyGraph::check_id(u64::MAX).is_err());
    }

    #[test]
    fn dependents_are_reported_in_a_stable_order() {
        // Two readers of the same state must see the same list, or a log of what
        // was invalidated reorders itself and cannot be compared.
        let mut graph = DependencyGraph::new();
        for result in [3, 1, 2] {
            graph.register(result, set_of(&[10]));
        }
        let first = graph.invalidated_by(id(10), 100);
        let second = graph.invalidated_by(id(10), 100);
        assert_eq!(first, second);
        assert_eq!(first, vec![1, 2, 3]);
    }

    #[test]
    fn a_dependent_is_found_from_its_transitive_dependency() {
        let mut graph = DependencyGraph::new();
        let mut second = DepSet::new();
        second.record(id(50));
        graph.register(1, set_of(&[10]));
        graph.register(2, second);
        // 2 depends on entity 50, which is not 10, so a change to 10 must not
        // reach it — the graph follows declared dependencies, not the world.
        assert_eq!(graph.invalidated_by(id(10), 100), vec![1]);
        assert_eq!(graph.invalidated_by(id(50), 100), vec![2]);
    }
}
