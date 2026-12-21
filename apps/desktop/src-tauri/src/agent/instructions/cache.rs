//! Content-hash snapshot cache.
//!
//! Compiling the same layers twice must not re-serialize them. A snapshot is
//! addressed by its total hash, so an unchanged turn is an `Arc` clone of the
//! previous snapshot with the same revision - the provider prompt is not
//! rebuilt and nothing downstream has to diff it again.
//!
//! The cache is bounded (least-recently-inserted evicted first) and can be
//! shared across compilers. The [compiler](super::compiler) owns precedence and
//! dedupe; this module only stores and hands out finished snapshots.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use parking_lot::Mutex;

use super::layer::{InstructionDelta, InstructionSnapshot, LayerSnapshot};

/// A cached snapshot plus its rendered prompt.
///
/// The rendered text is stored once per revision. `stable_prefix_len` is the
/// byte length of the trusted prefix, so a caller can hand the provider the
/// prefix and the volatile tail separately without re-rendering either.
#[derive(Debug)]
pub struct SnapshotEntry {
    snapshot: InstructionSnapshot,
    rendered: String,
    stable_prefix_len: usize,
}

impl SnapshotEntry {
    pub fn snapshot(&self) -> &InstructionSnapshot {
        &self.snapshot
    }

    pub fn revision(&self) -> u64 {
        self.snapshot.revision
    }

    pub fn total_hash(&self) -> &str {
        &self.snapshot.total_hash
    }

    pub fn layers(&self) -> &[LayerSnapshot] {
        &self.snapshot.layers
    }

    /// The full rendered prompt.
    pub fn render(&self) -> &str {
        &self.rendered
    }

    /// The part of the prompt before the first volatile (L7/L8) layer. A
    /// provider can cache these tokens across turns.
    pub fn stable_prefix(&self) -> &str {
        &self.rendered[..self.stable_prefix_len]
    }

    /// L7/L8 content after the stable prefix.
    pub fn volatile_tail(&self) -> &str {
        &self.rendered[self.stable_prefix_len..]
    }
}

struct CacheState {
    entries: HashMap<String, Arc<SnapshotEntry>>,
    /// Insertion order, for bounded eviction.
    order: VecDeque<String>,
    /// revision -> total hash, so a delta can still be computed by revision.
    revisions: HashMap<u64, String>,
    next_revision: u64,
}

impl Default for CacheState {
    fn default() -> Self {
        Self {
            entries: HashMap::new(),
            order: VecDeque::new(),
            revisions: HashMap::new(),
            next_revision: 0,
        }
    }
}

/// A bounded, thread-safe store of compiled instruction snapshots.
pub struct SnapshotCache {
    capacity: usize,
    state: Mutex<CacheState>,
}

impl Default for SnapshotCache {
    fn default() -> Self {
        Self::new(128)
    }
}

impl SnapshotCache {
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(1),
            state: Mutex::new(CacheState::default()),
        }
    }

    /// Allocate the next revision number. Revisions are content identities:
    /// a snapshot that returns to earlier content reuses its earlier revision.
    pub fn next_revision(&self) -> u64 {
        let mut state = self.state.lock();
        state.next_revision += 1;
        state.next_revision
    }

    pub fn get(&self, total_hash: &str) -> Option<Arc<SnapshotEntry>> {
        self.state.lock().entries.get(total_hash).cloned()
    }

    /// Store a compiled snapshot. If the same content is already cached (a
    /// concurrent compile won the race), the existing entry is returned and
    /// the new one is dropped.
    pub fn insert(
        &self,
        snapshot: InstructionSnapshot,
        rendered: String,
        stable_prefix_len: usize,
    ) -> Arc<SnapshotEntry> {
        let mut state = self.state.lock();
        if let Some(existing) = state.entries.get(&snapshot.total_hash) {
            return Arc::clone(existing);
        }
        let hash = snapshot.total_hash.clone();
        let revision = snapshot.revision;
        let entry = Arc::new(SnapshotEntry {
            snapshot,
            rendered,
            stable_prefix_len,
        });
        state.entries.insert(hash.clone(), Arc::clone(&entry));
        state.revisions.insert(revision, hash.clone());
        state.order.push_back(hash);
        while state.order.len() > self.capacity {
            if let Some(evicted_hash) = state.order.pop_front() {
                if let Some(evicted) = state.entries.remove(&evicted_hash) {
                    state.revisions.remove(&evicted.snapshot.revision);
                }
            }
        }
        entry
    }

    /// Delta between two revisions still resident in the cache.
    pub fn delta(&self, from: u64, to: u64) -> Option<InstructionDelta> {
        let state = self.state.lock();
        let from_entry = state.entries.get(state.revisions.get(&from)?)?;
        let to_entry = state.entries.get(state.revisions.get(&to)?)?;
        Some(InstructionDelta::between(
            &from_entry.snapshot,
            &to_entry.snapshot,
        ))
    }

    pub fn len(&self) -> usize {
        self.state.lock().entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }
}

/// The result of one compile: the snapshot (shared when unchanged), its
/// rendered prompt, and the delta against the compiler's previous compile.
#[derive(Debug, Clone)]
pub struct CompiledInstructions {
    entry: Arc<SnapshotEntry>,
    delta: Option<InstructionDelta>,
    reused: bool,
}

impl CompiledInstructions {
    pub(crate) fn new(
        entry: Arc<SnapshotEntry>,
        delta: Option<InstructionDelta>,
        reused: bool,
    ) -> Self {
        Self {
            entry,
            delta,
            reused,
        }
    }

    pub fn snapshot(&self) -> &InstructionSnapshot {
        &self.entry.snapshot
    }

    pub fn revision(&self) -> u64 {
        self.entry.snapshot.revision
    }

    pub fn total_hash(&self) -> &str {
        &self.entry.snapshot.total_hash
    }

    pub fn layers(&self) -> &[LayerSnapshot] {
        &self.entry.snapshot.layers
    }

    pub fn layer(&self, id: &str) -> Option<&LayerSnapshot> {
        self.entry.snapshot.layer(id)
    }

    /// The layers of one authority layer, in snapshot order.
    pub fn layers_of(
        &self,
        layer: super::layer::InstructionLayer,
    ) -> impl Iterator<Item = &LayerSnapshot> {
        self.entry.snapshot.layers_of(layer)
    }

    pub fn render(&self) -> &str {
        self.entry.render()
    }

    pub fn stable_prefix(&self) -> &str {
        self.entry.stable_prefix()
    }

    pub fn volatile_tail(&self) -> &str {
        self.entry.volatile_tail()
    }

    /// What changed since the previous compile of the same compiler, if
    /// anything. `None` on the first compile and on exact reuse.
    pub fn delta(&self) -> Option<&InstructionDelta> {
        self.delta.as_ref()
    }

    /// True when the content hash was already cached: nothing was rebuilt.
    pub fn reused(&self) -> bool {
        self.reused
    }

    /// True when both results share the same cached snapshot allocation.
    pub fn same_snapshot(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.entry, &other.entry)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::instructions::layer::{content_hash, LayerSnapshot};

    fn snapshot(revision: u64, text: &str) -> InstructionSnapshot {
        let layers = vec![LayerSnapshot {
            id: "L0.policy.test".into(),
            scope: "global".into(),
            hash: content_hash(text),
            text: text.into(),
        }];
        InstructionSnapshot {
            revision,
            total_hash: InstructionSnapshot::hash_layers(&layers),
            layers,
        }
    }

    #[test]
    fn identical_content_is_returned_from_the_cache_once() {
        let cache = SnapshotCache::new(4);
        let first = cache.insert(snapshot(1, "stable"), "stable".into(), 6);
        let again = cache.insert(snapshot(2, "stable"), "different render".into(), 0);
        assert!(Arc::ptr_eq(&first, &again));
        assert_eq!(again.revision(), 1);
        assert_eq!(again.render(), "stable");
        assert_eq!(cache.len(), 1);
    }

    #[test]
    fn eviction_is_bounded_and_delta_needs_both_revisions() {
        let cache = SnapshotCache::new(2);
        let one = cache.insert(snapshot(1, "one"), "one".into(), 3);
        let two = cache.insert(snapshot(2, "two"), "two".into(), 3);
        assert_eq!(cache.len(), 2);
        let delta = cache.delta(two.revision(), one.revision()).unwrap();
        assert_eq!(delta.changed, vec!["L0.policy.test"]);

        let three = cache.insert(snapshot(3, "three"), "three".into(), 5);
        assert_eq!(cache.len(), 2);
        assert!(cache.get(one.total_hash()).is_none());
        assert!(cache.get(two.total_hash()).is_some());
        assert!(cache.get(three.total_hash()).is_some());
        assert!(cache.delta(1, 3).is_none(), "evicted revision has no delta");
    }
}
