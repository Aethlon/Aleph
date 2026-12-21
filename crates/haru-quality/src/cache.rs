//! Incremental per-file cache for the gate's text checks.
//!
//! A key is `(check, project-relative path, content hash, policy revision)`.
//! Content is hashed from the bytes the check reads, so a touched-but-unchanged
//! file hits, and the policy revision is part of the key *and* the revision the
//! cache was built under: any policy edit clears the whole map instead of
//! returning a result computed under different thresholds.
//!
//! The cache is bounded ([`QualityCache::new`] capacity, least-recently-used
//! eviction) and optional: `QualityProviders::cache = None` runs every check
//! from scratch. It stores findings for per-file text checks only (`size`,
//! `design_tokens`); graph checks (boundaries, affected tests) are not
//! per-file and are not cached here.
//!
//! The cache is interior-mutable and `Sync`, so a host can hold one
//! process-wide instance across runs and pass `&cache` to each.

use std::collections::HashMap;
use std::sync::Mutex;

use super::hash::fnv1a;
use super::QualityFinding;

/// Default entries held by [`QualityCache::default`].
pub const DEFAULT_CACHE_CAPACITY: usize = 4_096;

/// Which per-file check produced an entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CacheKind {
    Size,
    DesignTokens,
}

impl CacheKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Size => "size",
            Self::DesignTokens => "design_tokens",
        }
    }
}

/// Content hash used as the cache's file identity.
pub fn content_hash(bytes: &[u8]) -> u64 {
    fnv1a(bytes)
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Key {
    kind: CacheKind,
    file: String,
    content: u64,
    revision: u64,
}

#[derive(Debug, Clone)]
struct Entry {
    findings: Vec<QualityFinding>,
    used: u64,
}

#[derive(Debug)]
struct State {
    revision: Option<u64>,
    entries: HashMap<Key, Entry>,
    clock: u64,
    hits: u64,
    misses: u64,
    evictions: u64,
}

/// A snapshot of cache activity for the report's `cache` row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CacheStats {
    pub hits: u64,
    pub misses: u64,
    pub evictions: u64,
    pub entries: usize,
    pub capacity: usize,
}

/// Bounded, revision-invalidated cache of per-file findings.
#[derive(Debug)]
pub struct QualityCache {
    capacity: usize,
    state: Mutex<State>,
}

impl Default for QualityCache {
    fn default() -> Self {
        Self::new(DEFAULT_CACHE_CAPACITY)
    }
}

impl QualityCache {
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(1),
            state: Mutex::new(State {
                revision: None,
                entries: HashMap::new(),
                clock: 0,
                hits: 0,
                misses: 0,
                evictions: 0,
            }),
        }
    }

    /// Drop everything. Called implicitly when `policy_revision` changes.
    pub fn clear(&self) {
        let mut state = self.lock();
        state.entries.clear();
        state.revision = None;
    }

    /// The current policy revision the cache is holding entries for, if any.
    pub fn revision(&self) -> Option<u64> {
        self.lock().revision
    }

    pub fn stats(&self) -> CacheStats {
        let state = self.lock();
        CacheStats {
            hits: state.hits,
            misses: state.misses,
            evictions: state.evictions,
            entries: state.entries.len(),
            capacity: self.capacity,
        }
    }

    /// Return the cached findings or compute and store them.
    ///
    /// The returned bool is `true` on a hit. A policy revision different from
    /// the one the entries were stored under clears the map first.
    pub fn get_or_compute(
        &self,
        kind: CacheKind,
        file: &str,
        content: u64,
        policy_revision: u64,
        compute: impl FnOnce() -> Vec<QualityFinding>,
    ) -> (Vec<QualityFinding>, bool) {
        let key = Key {
            kind,
            file: file.to_string(),
            content,
            revision: policy_revision,
        };
        {
            let mut state = self.lock();
            if state.revision != Some(policy_revision) {
                state.entries.clear();
                state.revision = Some(policy_revision);
            }
            state.clock += 1;
            let clock = state.clock;
            if let Some(entry) = state.entries.get_mut(&key) {
                entry.used = clock;
                let findings = entry.findings.clone();
                state.hits += 1;
                return (findings, true);
            }
            state.misses += 1;
        }

        let findings = compute();

        let mut state = self.lock();
        // The revision may have changed while computing; do not store stale
        // results under the new revision.
        if state.revision != Some(policy_revision) {
            return (findings, false);
        }
        if state.entries.len() >= self.capacity {
            if let Some(oldest) = state
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.used)
                .map(|(key, _)| key.clone())
            {
                state.entries.remove(&oldest);
                state.evictions += 1;
            }
        }
        state.clock += 1;
        let used = state.clock;
        state.entries.insert(
            key,
            Entry {
                findings: findings.clone(),
                used,
            },
        );
        (findings, false)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::QualityLevel;

    fn finding(rule: &str) -> QualityFinding {
        QualityFinding::new(rule, QualityLevel::Advisory, None, None, "x")
    }

    #[test]
    fn identical_content_and_revision_hit() {
        let cache = QualityCache::new(8);
        let (first, hit) = cache.get_or_compute(CacheKind::Size, "src/a.rs", 7, 1, || {
            vec![finding("file_size")]
        });
        assert!(!hit);
        assert_eq!(first.len(), 1);
        let (second, hit) = cache.get_or_compute(CacheKind::Size, "src/a.rs", 7, 1, || {
            panic!("must not recompute")
        });
        assert!(hit);
        assert_eq!(second, first);
        assert_eq!(cache.stats().hits, 1);
        assert_eq!(cache.stats().misses, 1);
    }

    #[test]
    fn changed_content_or_kind_misses() {
        let cache = QualityCache::new(8);
        cache.get_or_compute(CacheKind::Size, "src/a.rs", 7, 1, || vec![finding("a")]);
        let (_, hit) =
            cache.get_or_compute(CacheKind::Size, "src/a.rs", 8, 1, || vec![finding("b")]);
        assert!(!hit, "content hash is part of the key");
        let (_, hit) = cache.get_or_compute(CacheKind::DesignTokens, "src/a.rs", 7, 1, || {
            vec![finding("c")]
        });
        assert!(!hit, "check kind is part of the key");
    }

    #[test]
    fn a_policy_change_invalidates_every_entry() {
        let cache = QualityCache::new(8);
        cache.get_or_compute(CacheKind::Size, "src/a.rs", 7, 1, || vec![finding("a")]);
        assert_eq!(cache.revision(), Some(1));
        let (_, hit) =
            cache.get_or_compute(CacheKind::Size, "src/a.rs", 7, 2, || vec![finding("b")]);
        assert!(!hit, "a new revision must not reuse old results");
        assert_eq!(cache.revision(), Some(2));
        assert_eq!(cache.stats().entries, 1);
        assert_eq!(cache.stats().hits, 0);
    }

    #[test]
    fn the_cache_is_bounded_and_evicts_the_least_recently_used() {
        let cache = QualityCache::new(2);
        cache.get_or_compute(CacheKind::Size, "a", 1, 1, Vec::new);
        cache.get_or_compute(CacheKind::Size, "b", 1, 1, Vec::new);
        // Touch `a` so `b` is the oldest.
        cache.get_or_compute(CacheKind::Size, "a", 1, 1, || panic!("hit"));
        cache.get_or_compute(CacheKind::Size, "c", 1, 1, Vec::new);
        let stats = cache.stats();
        assert_eq!(stats.entries, 2);
        assert_eq!(stats.capacity, 2);
        assert_eq!(stats.evictions, 1);
        let (_, hit) = cache.get_or_compute(CacheKind::Size, "a", 1, 1, || panic!("hit"));
        assert!(hit, "a was touched, so it survived");
        let (_, hit) = cache.get_or_compute(CacheKind::Size, "b", 1, 1, Vec::new);
        assert!(!hit, "b was evicted");
    }

    #[test]
    fn content_hash_is_stable_and_content_sensitive() {
        assert_eq!(content_hash(b"fn a() {}"), content_hash(b"fn a() {}"));
        assert_ne!(content_hash(b"fn a() {}"), content_hash(b"fn b() {}"));
    }
}
