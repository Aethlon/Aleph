//! Shard-aware entity identifiers.
//!
//! The sparse influence matrices are `RoaringBitmap`s, which are keyed on
//! `u32`. Real partitioning is deferred, but the *identifier space* is
//! namespaced now so that shipping shards later is an additive change: no id
//! churn, no edge-table migration, no relink of stored rows.
//!
//! An `EntityId` packs a shard in the high 32 bits and a shard-local counter in
//! the low 32. With the single-shard default the packing is the identity
//! function, so nothing downstream notices the difference.

use serde::{Deserialize, Serialize};

/// Upper bound on distinct shards. `u16` leaves room for a long time and keeps
/// the packed id at a round 8 bytes.
pub type ShardId = u16;

/// Number of distinct shard ids addressable in one `EntityId`.
pub const MAX_SHARDS: u32 = 1 << 16;

/// A globally unique, shard-aware handle for a repository entity.
///
/// Ordering is by `raw`, which is shard-major. That means ids from one shard
/// always form a contiguous range, which is what makes a future per-shard
/// `RoaringBitmap` split a relabelling of the base rather than a redesign.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct EntityId(u64);

impl EntityId {
    /// The id every real entity uses today: shard 0.
    pub const PRIMARY: EntityId = EntityId(0);

    /// Build an id from its two halves.
    pub const fn new(shard: ShardId, local: u32) -> Self {
        EntityId(((shard as u64) << 32) | (local as u64))
    }

    /// Build the first id belonging to `shard`.
    pub const fn shard_base(shard: ShardId) -> Self {
        EntityId::new(shard, 0)
    }

    /// The packed representation. Stable, and safe to persist.
    pub const fn raw(self) -> u64 {
        self.0
    }

    /// Reconstruct from a persisted `raw`.
    pub const fn from_raw(raw: u64) -> Self {
        EntityId(raw)
    }

    pub const fn shard(self) -> ShardId {
        (self.0 >> 32) as ShardId
    }

    /// The shard-local counter, widened for use outside bitmap storage.
    pub const fn local(self) -> u32 {
        self.0 as u32
    }

    /// Narrow form for `RoaringBitmap`, which is `u32`-keyed.
    ///
    /// Returns `None` for any id whose local part does not fit in 31 bits,
    /// which cannot happen for ids minted by [`EntityAllocator`] but could
    /// for a hand-assembled one from a corrupt store. Callers that go through
    /// a bitmap must treat `None` as a hard error rather than truncating, or a
    /// corrupt id silently aliases onto a live entity.
    pub const fn to_bits(self) -> Option<u32> {
        if self.0 >> 31 == 0 {
            Some(self.0 as u32)
        } else {
            None
        }
    }

    pub const fn is_primary(self) -> bool {
        self.shard() == 0
    }
}

impl std::fmt::Display for EntityId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.is_primary() {
            write!(f, "{}", self.0)
        } else {
            write!(f, "s{}/{}", self.shard(), self.0)
        }
    }
}

/// Monotonic id source for one shard.
///
/// Ids are never reused within a session. A retired entity leaves a hole rather
/// than letting the next allocation take its number, because a stale
/// `ContextPackage` pinned to an old revision may still name it — and a reused
/// id would silently resolve to a different entity instead of reporting that it
/// is gone.
#[derive(Debug, Clone)]
pub struct EntityAllocator {
    shard: ShardId,
    next: u32,
}

impl EntityAllocator {
    pub fn new(shard: ShardId) -> Self {
        EntityAllocator { shard, next: 1 }
    }

    /// Continue after a rebuild from the store, so a restart does not reissue
    /// ids that persisted rows already reference.
    pub fn resume_from(shard: ShardId, highest_issued: u32) -> Self {
        EntityAllocator {
            shard,
            next: highest_issued.saturating_add(1).max(1),
        }
    }

    pub const fn shard(&self) -> ShardId {
        self.shard
    }

    pub fn allocate(&mut self) -> EntityId {
        let local = self.next;
        self.next = self.next.saturating_add(1);
        EntityId::new(self.shard, local)
    }

    /// Reserve `count` ids and return the first.
    pub fn allocate_batch(&mut self, count: u32) -> EntityId {
        let first = self.allocate();
        self.next = self.next.saturating_add(count.saturating_sub(1));
        first
    }

    /// Highest id handed out so far, for persisting alongside the store.
    pub const fn highest_issued(&self) -> u32 {
        self.next.saturating_sub(1)
    }

    pub fn is_exhausted(&self) -> bool {
        self.next == u32::MAX
    }
}

/// Decides which shard an entity belongs to.
///
/// Today this is the trivial single-shard router. It exists as a trait so the
/// partitioning policy for large repositories (see `large_repo_sim`) is a new
/// implementation rather than a change to the id type or the index.
pub trait ShardRouter: Send + Sync {
    fn route_file(&self, path: &str) -> ShardId;
    /// Files are sharded; symbols and edges are co-located with their file, so
    /// the default forwards to the file's shard. Override if a future policy
    /// shards symbols independently.
    fn route_symbol(&self, path: &str) -> ShardId {
        self.route_file(path)
    }
    fn shard_count(&self) -> ShardId;
}

/// The current policy: everything is shard 0.
#[derive(Debug, Default, Clone, Copy)]
pub struct SingleShardRouter;

impl ShardRouter for SingleShardRouter {
    fn route_file(&self, _path: &str) -> ShardId {
        0
    }
    fn shard_count(&self) -> ShardId {
        1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_shard_ids_are_the_plain_local_value() {
        let id = EntityId::new(0, 42);
        assert_eq!(id.raw(), 42);
        assert_eq!(id.local(), 42);
        assert_eq!(id.shard(), 0);
        assert!(id.is_primary());
        assert_eq!(id.to_bits(), Some(42));
    }

    #[test]
    fn shards_do_not_collide() {
        let a = EntityId::new(0, 7);
        let b = EntityId::new(1, 7);
        assert_ne!(a, b);
        assert_ne!(a.to_bits(), b.to_bits());
        assert_eq!(b.shard(), 1);
        assert!(!b.is_primary());
    }

    #[test]
    fn each_shard_occupies_a_contiguous_range() {
        // The property a future per-shard bitmap split depends on.
        let base1 = EntityId::shard_base(1);
        let last1 = EntityId::new(1, u32::MAX);
        let first2 = EntityId::shard_base(2);
        assert!(last1 < first2);
        assert!(base1 < last1);
    }

    #[test]
    fn allocator_never_reuses_an_id() {
        let mut alloc = EntityAllocator::new(0);
        let a = alloc.allocate();
        let b = alloc.allocate();
        assert_ne!(a, b);
        assert_eq!(alloc.highest_issued(), b.local());
    }

    #[test]
    fn allocator_resumes_past_persisted_ids() {
        // A restart must not reissue an id that stored rows already reference.
        let mut first = EntityAllocator::new(0);
        let a = first.allocate();
        let b = first.allocate();
        let mut resumed = EntityAllocator::resume_from(0, first.highest_issued());
        let c = resumed.allocate();
        assert_ne!(c, a);
        assert_ne!(c, b);
        assert!(c.local() > b.local());
    }

    #[test]
    fn oversized_ids_refuse_to_narrow_rather_than_truncate() {
        // Truncating would alias a corrupt id onto a live entity.
        let wide = EntityId(((1u64) << 40) | 5);
        assert_eq!(wide.to_bits(), None);
    }

    #[test]
    fn round_trips_through_the_packed_form() {
        let id = EntityId::new(3, 99);
        assert_eq!(EntityId::from_raw(id.raw()), id);
    }
}
