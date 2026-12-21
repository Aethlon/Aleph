//! The result memo.
//!
//! A bounded, hash-keyed table of compiled packages. Bounded because it is the
//! only structure in the engine that grows without a natural limit, and an agent
//! asking a thousand questions in a session must not leave a thousand answers
//! resident.
//!
//! Eviction is least-recently-used rather than first-in: a long session revisits
//! recent work, and dropping what was just used is the worst of both.

use std::collections::HashMap;

use vanta_core::{ContextPackage, VantaError};

use crate::fingerprint::PackageFingerprint;
use crate::invalidation::Validity;

/// Why a lookup did not return a result.
///
/// Named rather than returning `None`, because "never computed" and "computed and
/// thrown away" call for different responses: the first is a normal compile, the
/// second means the eviction policy is fighting the workload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MissReason {
    /// Nothing has ever been stored under this key.
    Absent,
    /// Present, but evicted. The key was once known — a caller keeping a
    /// `Validity` for it should recompile rather than treat it as a first run.
    Evicted,
    /// Present, but not yet eligible to be served.
    NotReady,
}

impl MissReason {
    /// Whether the miss is a cold start rather than a policy problem.
    pub fn is_cold(&self) -> bool {
        matches!(self, MissReason::Absent)
    }
}

#[derive(Debug, Clone)]
struct Entry {
    key: String,
    package: ContextPackage,
    validity: Validity,
    /// Monotonic counter, standing in for a clock.
    ///
    /// A counter rather than a timestamp so ordering is exact and the memo has no
    /// dependency on the system clock being sane.
    touched: u64,
    hits: u32,
}

/// A bounded LRU table of compiled results.
#[derive(Debug, Clone, Default)]
pub struct Memo {
    entries: HashMap<String, Entry>,
    capacity: usize,
    clock: u64,
    evictions: u64,
    hits: u64,
    misses: u64,
    /// Keys that were evicted, so a later lookup can tell an eviction from a
    /// first run. Bounded alongside the table, since an unbounded record of what
    /// was thrown away is the same problem the memo was built to avoid.
    recently_evicted: Vec<String>,
}

const EVICTION_MEMORY: usize = 256;

impl Memo {
    pub fn new(capacity: usize) -> Self {
        Memo {
            capacity: capacity.max(1),
            ..Default::default()
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// Change the ceiling, evicting immediately if the new one is smaller.
    pub fn set_capacity(&mut self, capacity: usize) {
        self.capacity = capacity.max(1);
        self.enforce_capacity();
    }

    /// Look up a result, marking it as used.
    pub fn get(&mut self, key: &str) -> Result<&ContextPackage, MissReason> {
        self.clock += 1;
        let clock = self.clock;
        match self.entries.get_mut(key) {
            Some(entry) => {
                entry.touched = clock;
                entry.hits += 1;
                self.hits += 1;
                Ok(&entry.package)
            }
            None => {
                self.misses += 1;
                Err(if self.recently_evicted.iter().any(|k| k == key) {
                    MissReason::Evicted
                } else {
                    MissReason::Absent
                })
            }
        }
    }

    /// Look up without marking as used.
    pub fn peek(&self, key: &str) -> Option<&ContextPackage> {
        self.entries.get(key).map(|e| &e.package)
    }

    pub fn validity_of(&self, key: &str) -> Option<Validity> {
        self.entries.get(key).map(|e| e.validity.clone())
    }

    /// Store a result, along with what it was compiled against.
    pub fn insert(
        &mut self,
        key: &str,
        package: ContextPackage,
        validity: Validity,
    ) -> Result<(), VantaError> {
        if key.is_empty() {
            return Err(VantaError::internal("memo key must not be empty"));
        }
        self.clock += 1;
        let clock = self.clock;
        self.entries.insert(
            key.to_string(),
            Entry {
                key: key.to_string(),
                package,
                validity,
                touched: clock,
                hits: 0,
            },
        );
        // An insert clears any eviction record: the key is resident again, and a
        // stale "evicted" note would make the next miss report the wrong reason.
        self.recently_evicted.retain(|k| k != key);
        self.enforce_capacity();
        Ok(())
    }

    /// Drop one result.
    ///
    /// Absent is not an error: invalidation can name a result that a previous
    /// invalidation already dropped.
    pub fn evict(&mut self, key: &str) -> bool {
        if self.entries.remove(key).is_some() {
            self.remember_evicted(key);
            true
        } else {
            false
        }
    }

    /// Drop one result by its numeric id, for the dependency graph's vocabulary.
    pub fn evict_result(&mut self, result: u64) -> bool {
        let key = result.to_string();
        if self.entries.remove(&key).is_some() {
            self.remember_evicted(&key);
            true
        } else {
            false
        }
    }

    /// Replace a result's recorded validity without recompiling.
    ///
    /// Used when a cutoff confirms the answer is unchanged: the content stands,
    /// only the recorded revision and epochs advance.
    pub fn refresh_validity(&mut self, key: &str, validity: Validity) -> bool {
        match self.entries.get_mut(key) {
            Some(entry) => {
                entry.validity = validity;
                true
            }
            None => false,
        }
    }

    /// Whether a key is resident.
    pub fn contains(&self, key: &str) -> bool {
        self.entries.contains_key(key)
    }

    pub fn keys(&self) -> Vec<String> {
        self.entries.keys().cloned().collect()
    }

    /// The most recently used key, for a diagnostic.
    pub fn most_recent(&self) -> Option<&str> {
        self.entries
            .values()
            .max_by_key(|e| e.touched)
            .map(|e| e.key.as_str())
    }

    /// The least recently used key, for a diagnostic.
    pub fn least_recent(&self) -> Option<&str> {
        self.entries
            .values()
            .min_by_key(|e| e.touched)
            .map(|e| e.key.as_str())
    }

    pub fn hits_for(&self, key: &str) -> Option<u32> {
        self.entries.get(key).map(|e| e.hits)
    }

    pub fn stats(&self) -> MemoStats {
        MemoStats {
            entries: self.entries.len(),
            capacity: self.capacity,
            hits: self.hits,
            misses: self.misses,
            evictions: self.evictions,
        }
    }

    /// Hit rate, `0.0` when nothing has been asked.
    pub fn hit_rate(&self) -> f64 {
        let total = self.hits + self.misses;
        if total == 0 {
            0.0
        } else {
            self.hits as f64 / total as f64
        }
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.recently_evicted.clear();
    }

    fn enforce_capacity(&mut self) {
        while self.entries.len() > self.capacity {
            let victim = self
                .entries
                .values()
                .min_by_key(|e| e.touched)
                .map(|e| e.key.clone());
            match victim {
                Some(key) => {
                    self.entries.remove(&key);
                    self.remember_evicted(&key);
                }
                // `len() > capacity` with no victim is impossible, since every
                // entry has a key. Handled rather than looped on.
                None => break,
            }
        }
    }

    fn remember_evicted(&mut self, key: &str) {
        self.evictions += 1;
        if self.recently_evicted.iter().any(|k| k == key) {
            return;
        }
        self.recently_evicted.push(key.to_string());
        if self.recently_evicted.len() > EVICTION_MEMORY {
            self.recently_evicted.remove(0);
        }
    }
}

/// What the memo has done.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MemoStats {
    pub entries: usize,
    pub capacity: usize,
    pub hits: u64,
    pub misses: u64,
    pub evictions: u64,
}

/// The key a query is memoized under.
///
/// A fingerprint of the *question*, not the answer: two agents asking the same
/// question at different revisions want the same key, so the second can be
/// answered from the first's work if nothing moved. The revision is deliberately
/// absent — including it would make every save a cold cache.
pub fn memo_key(query: &str, domains: &[&str]) -> String {
    let mut key = String::with_capacity(query.len() + 16);
    key.push_str(query);
    // Sorted and delimited, so `("a", "bc")` and `("ab", "c")` cannot collide.
    let mut sorted: Vec<&str> = domains.to_vec();
    sorted.sort_unstable();
    for domain in sorted {
        key.push('\u{1}');
        key.push_str(domain);
    }
    key
}

/// The key for a result addressed by id rather than by question.
pub fn result_key(result: u64) -> String {
    result.to_string()
}

/// Record a package's fingerprint as the memo's validity for it.
pub fn validity_for(package: &ContextPackage) -> Validity {
    Validity::new(
        package.revision,
        package.epochs.clone(),
        PackageFingerprint::of(package),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use vanta_core::{EpochSnapshot, PackageTrace, Revision};

    fn package(query: &str) -> ContextPackage {
        ContextPackage {
            revision: Revision::new(1),
            epochs: EpochSnapshot::default(),
            query: query.to_string(),
            matches: vec![],
            relationships: Default::default(),
            files: vec![],
            rules: vec![],
            active_agents: vec![],
            active_claims: vec![],
            recent_changes: vec![],
            trace: PackageTrace::default(),
        }
    }

    fn validity() -> Validity {
        Validity::new(
            Revision::new(1),
            EpochSnapshot::default(),
            PackageFingerprint::ZERO,
        )
    }

    fn memo_with(keys: &[&str], capacity: usize) -> Memo {
        let mut memo = Memo::new(capacity);
        for key in keys {
            memo.insert(key, package(key), validity()).expect("insert");
        }
        memo
    }

    #[test]
    fn a_stored_result_is_returned() {
        let mut memo = Memo::new(4);
        memo.insert("q", package("serve"), validity())
            .expect("insert");
        assert!(memo.get("q").is_ok());
        assert!(memo.contains("q"));
    }

    #[test]
    fn an_unknown_key_reports_a_cold_miss() {
        let mut memo = Memo::new(4);
        let miss = memo.get("nope").expect_err("miss");
        assert_eq!(miss, MissReason::Absent);
        assert!(miss.is_cold());
    }

    #[test]
    fn the_memo_stays_within_its_capacity() {
        // The only unbounded-structure guard in the engine.
        let mut memo = Memo::new(3);
        for i in 0..10 {
            memo.insert(&format!("q{}", i), package("q"), validity())
                .expect("insert");
        }
        assert_eq!(memo.len(), 3);
        assert_eq!(memo.stats().evictions, 7);
    }

    #[test]
    fn the_least_recently_used_entry_is_evicted_first() {
        // A long session revisits recent work; dropping what was just used is the
        // worst of both orders.
        let mut memo = Memo::new(2);
        memo.insert("a", package("a"), validity()).expect("insert");
        memo.insert("b", package("b"), validity()).expect("insert");
        memo.get("a").expect("touch a");
        memo.insert("c", package("c"), validity()).expect("insert");
        assert!(memo.contains("a"), "recently used");
        assert!(!memo.contains("b"), "least recently used");
    }

    #[test]
    fn an_evicted_key_is_distinguished_from_a_cold_one() {
        // A caller holding a `Validity` for an evicted key should recompile, not
        // treat it as a first run.
        let mut memo = Memo::new(1);
        memo.insert("a", package("a"), validity()).expect("insert");
        memo.insert("b", package("b"), validity()).expect("insert");
        assert_eq!(memo.get("a").expect_err("evicted"), MissReason::Evicted);
        assert_eq!(
            memo.get("never-seen").expect_err("cold"),
            MissReason::Absent
        );
    }

    #[test]
    fn a_reinserted_key_is_no_longer_reported_as_evicted() {
        let mut memo = Memo::new(1);
        memo.insert("a", package("a"), validity()).expect("insert");
        memo.insert("b", package("b"), validity()).expect("insert");
        memo.get("a").expect_err("evicted");
        memo.insert("a", package("a"), validity())
            .expect("reinsert");
        assert!(memo.get("a").is_ok());
    }

    #[test]
    fn the_eviction_memory_is_bounded() {
        // Recording what was thrown away must not become the same problem the memo
        // avoids.
        let mut memo = Memo::new(1);
        for i in 0..(EVICTION_MEMORY * 2) {
            memo.insert(&format!("q{}", i), package("q"), validity())
                .expect("insert");
        }
        assert!(memo.recently_evicted.len() <= EVICTION_MEMORY);
    }

    #[test]
    fn peeking_does_not_count_as_use() {
        let mut memo = Memo::new(2);
        memo.insert("a", package("a"), validity()).expect("insert");
        memo.insert("b", package("b"), validity()).expect("insert");
        assert!(memo.peek("a").is_some());
        memo.insert("c", package("c"), validity()).expect("insert");
        assert!(!memo.contains("a"), "peek must not protect an entry");
    }

    #[test]
    fn an_empty_key_is_refused() {
        // An empty key would collide with every other empty key and make the
        // eviction log useless.
        let mut memo = Memo::new(4);
        assert!(memo.insert("", package("q"), validity()).is_err());
    }

    #[test]
    fn shrinking_the_capacity_evicts_immediately() {
        let mut memo = memo_with(&["a", "b", "c", "d"], 4);
        memo.set_capacity(2);
        assert_eq!(memo.len(), 2);
    }

    #[test]
    fn a_zero_capacity_is_treated_as_one() {
        // A degenerate configuration must not produce a memo that stores nothing
        // and reports every lookup as a hit.
        let mut memo = Memo::new(0);
        memo.insert("a", package("a"), validity()).expect("insert");
        assert_eq!(memo.len(), 1);
    }

    #[test]
    fn evicting_absent_is_not_an_error() {
        // Invalidation can name a result a previous invalidation already dropped.
        let mut memo = Memo::new(4);
        assert!(!memo.evict("nope"));
    }

    #[test]
    fn validity_can_be_refreshed_without_recompiling() {
        // The cutoff path: the content stands, only the recorded state advances.
        let mut memo = Memo::new(4);
        memo.insert("q", package("q"), validity()).expect("insert");
        let before = memo.peek("q").expect("resident").clone();
        let advanced = Validity::new(
            Revision::new(9),
            EpochSnapshot::default(),
            PackageFingerprint::of(&before),
        );
        assert!(memo.refresh_validity("q", advanced.clone()));
        assert_eq!(
            memo.validity_of("q").expect("validity").revision,
            Revision::new(9)
        );
        assert_eq!(
            memo.peek("q").expect("resident"),
            &before,
            "content unchanged"
        );
        assert!(!memo.refresh_validity("absent", advanced));
    }

    #[test]
    fn hit_and_miss_counts_are_tracked() {
        let mut memo = Memo::new(4);
        memo.insert("q", package("q"), validity()).expect("insert");
        memo.get("q").expect("hit");
        memo.get("q").expect("hit");
        memo.get("absent").expect_err("miss");
        let stats = memo.stats();
        assert_eq!(stats.hits, 2);
        assert_eq!(stats.misses, 1);
        assert!((memo.hit_rate() - 2.0 / 3.0).abs() < 1e-9);
    }

    #[test]
    fn an_untouched_memo_reports_a_zero_hit_rate() {
        assert_eq!(Memo::new(4).hit_rate(), 0.0);
    }

    #[test]
    fn per_key_hit_counts_are_available() {
        let mut memo = Memo::new(4);
        memo.insert("q", package("q"), validity()).expect("insert");
        memo.get("q").expect("hit");
        memo.get("q").expect("hit");
        assert_eq!(memo.hits_for("q"), Some(2));
        assert_eq!(memo.hits_for("absent"), None);
    }

    #[test]
    fn recency_is_observable() {
        let mut memo = Memo::new(4);
        memo.insert("a", package("a"), validity()).expect("insert");
        memo.insert("b", package("b"), validity()).expect("insert");
        memo.get("a").expect("touch a");
        assert_eq!(memo.most_recent(), Some("a"));
        assert_eq!(memo.least_recent(), Some("b"));
    }

    #[test]
    fn keys_ignore_the_revision_so_a_save_does_not_cold_start() {
        // The whole reason the memo exists. If the revision were in the key, every
        // commit would orphan every cached result.
        let before = memo_key("serve", &["auth"]);
        let after = memo_key("serve", &["auth"]);
        assert_eq!(before, after);
        assert_ne!(before, memo_key("serve", &["db"]));
    }

    #[test]
    fn the_domain_order_does_not_change_the_key() {
        assert_eq!(memo_key("q", &["a", "b"]), memo_key("q", &["b", "a"]));
    }

    #[test]
    fn domain_boundaries_are_delimited() {
        // Without the separator, `["a", "bc"]` and `["ab", "c"]` would collide.
        assert_ne!(memo_key("q", &["a", "bc"]), memo_key("q", &["ab", "c"]));
    }

    #[test]
    fn a_result_key_round_trips() {
        assert_eq!(result_key(42), "42");
    }

    #[test]
    fn validity_is_read_off_the_package() {
        let mut p = package("q");
        p.revision = Revision::new(4);
        let v = validity_for(&p);
        assert_eq!(v.revision, Revision::new(4));
        assert_eq!(v.fingerprint, PackageFingerprint::of(&p));
    }

    #[test]
    fn clearing_forgets_everything() {
        let mut memo = memo_with(&["a", "b"], 4);
        memo.clear();
        assert!(memo.is_empty());
        assert_eq!(memo.get("a").expect_err("cleared"), MissReason::Absent);
    }
}
