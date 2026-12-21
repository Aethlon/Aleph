//! Monotonic revisions and per-domain epochs.
//!
//! Two independent invalidation signals, deliberately separated because they
//! answer different questions:
//!
//! * a [`Revision`] is a global monotonic counter, bumped once per committed
//!   change batch. It answers "has anything at all moved since I looked?".
//! * an [`EpochTable`] gives every dependency domain its own counter, bumped
//!   only when that domain is touched. It answers "did anything I actually read
//!   move?".
//!
//! Collapsing them into one counter is what makes naive generation-based
//! invalidation defeat early cutoff: a save in `src/auth/` would bump a global
//! revision and invalidate a cached context about the database layer that was
//! perfectly correct. The epoch tier is the cheap reject that prevents that.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// A committed point in the project's history. `0` is the empty repository.
///
/// `Ord` is derived because revisions are compared constantly - a cached result
/// against the current one, a pinned snapshot against the store - and the
/// numeric order is exactly the semantic one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Revision(u64);

impl Default for Revision {
    /// The empty repository. Not an arbitrary default: a `ChangeSet` built
    /// against `Revision::default()` must mean "before anything happened".
    fn default() -> Self {
        Revision::ZERO
    }
}

impl Revision {
    pub const ZERO: Revision = Revision(0);

    pub const fn new(value: u64) -> Self {
        Revision(value)
    }

    pub const fn value(self) -> u64 {
        self.0
    }

    pub const fn next(self) -> Revision {
        Revision(self.0 + 1)
    }

    /// The gap between two revisions: how many batches were committed since.
    pub const fn since(self, earlier: Revision) -> u64 {
        self.0.saturating_sub(earlier.0)
    }
}

impl std::fmt::Display for Revision {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "@{}", self.0)
    }
}

/// A dependency domain: a unit of code whose contents change together.
///
/// Domains are what an agent's context is actually built from ("the auth
/// subsystem", "the database layer"), so a context that recorded
/// `auth=42, db=91` can be rejected in two comparisons rather than by
/// rebuilding its dependency list.
///
/// `Ord` is derived on the name because the domain table is kept sorted, and a
/// sorted table is what makes the epoch snapshot deterministic - two agents
/// reading the same store must record the same epoch set in the same order.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Domain(String);

impl Domain {
    pub fn new(name: impl Into<String>) -> Self {
        Domain(name.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for Domain {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// Per-domain change counters.
///
/// Unseen domains read as epoch `0` rather than erroring, so a context that
/// mentions a domain this process has never touched is still cheap to check.
#[derive(Debug, Default, Clone)]
pub struct EpochTable {
    epochs: HashMap<Domain, u64>,
}

impl EpochTable {
    pub fn new() -> Self {
        EpochTable::default()
    }

    /// Current epoch for a domain, `0` if it has never been touched.
    pub fn get(&self, domain: &Domain) -> u64 {
        self.epochs.get(domain).copied().unwrap_or(0)
    }

    /// Bump a domain because something inside it changed. Returns the new value.
    pub fn bump(&mut self, domain: &Domain) -> u64 {
        let slot = self.epochs.entry(domain.clone()).or_insert(0);
        *slot = slot.saturating_add(1);
        *slot
    }

    /// A domain is stale if its epoch moved past what the reader recorded.
    pub fn is_stale(&self, observed: &EpochSnapshot) -> bool {
        observed.domains.iter().any(|(d, seen)| self.get(d) > *seen)
    }

    /// Domains whose epoch moved past what the reader recorded, in name order.
    ///
    /// Ordered so two readers of the same state report the same list: a log or a
    /// prompt that reorders itself between two runs cannot be compared, and
    /// "what moved" is exactly the thing being compared.
    pub fn moved_since(&self, observed: &EpochSnapshot) -> Vec<Domain> {
        let mut moved: Vec<Domain> = observed
            .domains
            .iter()
            .filter(|(domain, seen)| self.get(domain) > **seen)
            .map(|(domain, _)| domain.clone())
            .collect();
        moved.sort();
        moved
    }

    pub fn snapshot(&self) -> EpochSnapshot {
        EpochSnapshot {
            domains: self.epochs.clone(),
        }
    }

    /// Bump every listed domain in one pass. Used at commit time, where a
    /// batch may touch several domains and the whole set has to move together
    /// or a reader could observe a half-applied batch.
    pub fn bump_all(&mut self, domains: impl IntoIterator<Item = Domain>) -> Vec<(Domain, u64)> {
        let mut bumped = Vec::new();
        for d in domains {
            let next = self.bump(&d);
            bumped.push((d, next));
        }
        bumped
    }
}

/// What a reader saw when it computed a result.
///
/// Cloning the whole table per query would be wasteful, so a snapshot records
/// only the domains that were actually read.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EpochSnapshot {
    pub domains: HashMap<Domain, u64>,
}

impl EpochSnapshot {
    pub fn record(&mut self, domain: &Domain, epoch: u64) {
        self.domains.insert(domain.clone(), epoch);
    }

    /// Fold another snapshot in, keeping the higher epoch per domain. A context
    /// assembled from several sub-results must carry the union.
    pub fn merge(&mut self, other: &EpochSnapshot) {
        for (d, e) in &other.domains {
            let slot = self.domains.entry(d.clone()).or_insert(0);
            if *e > *slot {
                *slot = *e;
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        self.domains.is_empty()
    }

    pub fn len(&self) -> usize {
        self.domains.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn revisions_advance_by_one_per_batch() {
        let a = Revision::ZERO;
        let b = a.next();
        assert_eq!(b.since(a), 1);
        assert_eq!(b.next().since(b), 1);
    }

    #[test]
    fn since_clamps_instead_of_underflowing() {
        // A snapshot from a later run compared against an earlier table must
        // not wrap around to "very stale".
        let newer = Revision::new(10);
        let older = Revision::new(3);
        assert_eq!(newer.since(older), 7);
        assert_eq!(older.since(newer), 0);
    }

    #[test]
    fn an_untouched_domain_reads_as_epoch_zero() {
        let table = EpochTable::new();
        assert_eq!(table.get(&Domain::new("never-seen")), 0);
    }

    #[test]
    fn bumping_one_domain_leaves_the_others_alone() {
        // The entire point of the epoch tier: an auth save must not invalidate
        // a context about the database layer.
        let mut table = EpochTable::new();
        table.bump(&Domain::new("auth"));
        assert_eq!(table.get(&Domain::new("auth")), 1);
        assert_eq!(table.get(&Domain::new("database")), 0);
    }

    #[test]
    fn a_snapshot_detects_only_the_domains_that_moved() {
        let auth = Domain::new("auth");
        let db = Domain::new("database");
        let mut table = EpochTable::new();
        table.bump(&auth);
        table.bump(&db);

        let mut observed = EpochSnapshot::default();
        observed.record(&auth, table.get(&auth));
        observed.record(&db, table.get(&db));
        assert!(!table.is_stale(&observed));

        table.bump(&db);
        assert!(table.is_stale(&observed), "db moved after the snapshot");
    }

    #[test]
    fn a_reader_that_never_read_a_domain_is_never_stale_for_it() {
        let mut table = EpochTable::new();
        table.bump(&Domain::new("auth"));
        let observed = EpochSnapshot::default();
        assert!(observed.is_empty());
        assert!(!table.is_stale(&observed));
    }

    #[test]
    fn merging_keeps_the_higher_epoch_per_domain() {
        let mut a = EpochSnapshot::default();
        a.record(&Domain::new("auth"), 3);
        let mut b = EpochSnapshot::default();
        b.record(&Domain::new("auth"), 7);
        b.record(&Domain::new("db"), 2);
        a.merge(&b);
        assert_eq!(a.domains[&Domain::new("auth")], 7);
        assert_eq!(a.domains[&Domain::new("db")], 2);
    }

    #[test]
    fn merge_does_not_regress_on_an_older_snapshot() {
        let mut a = EpochSnapshot::default();
        a.record(&Domain::new("auth"), 9);
        let mut b = EpochSnapshot::default();
        b.record(&Domain::new("auth"), 4);
        a.merge(&b);
        assert_eq!(a.domains[&Domain::new("auth")], 9);
    }
}
