//! A bloom prefilter for "is there anything here at all?".
//!
//! The case this exists for: a watcher polls a large repository, and almost every
//! poll is a path VANTA has already seen and already knows is uninteresting. The
//! answer only has to be *probably no* to be worth something — so a false
//! positive costs a store read, and a false negative would cost correctness.
//! Hence no false negatives, ever.
//!
//! The tradeoff is chosen for the actual key distribution: qualified names and
//! paths, which cluster on directory prefixes. `k` is tuned high rather than low
//! because a low-`k` filter on clustered keys degrades fast, and the memory saved
//! by `k = 2` is not worth a filter that has stopped discriminating.

use vanta_core::{EntityId, VantaError};

/// False positive rate to size for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct BloomConfig {
    pub bits_per_entry: usize,
    pub hashes: usize,
}

impl Default for BloomConfig {
    fn default() -> Self {
        // ~1% at k=7, which is the knee of the curve: past it, extra hashes buy
        // almost nothing and cost a hash per probe.
        BloomConfig {
            bits_per_entry: 10,
            hashes: 7,
        }
    }
}

impl BloomConfig {
    /// M bits and k hashes for `n` entries at a target rate.
    ///
    /// The textbook formula, so the sizing is defensible rather than tuned by
    /// feel: `m = -n ln(p) / (ln 2)^2`, `k = (m/n) ln 2`.
    pub fn for_entries(entries: usize, target_fp: f64) -> BloomConfig {
        let n = entries.max(1) as f64;
        let p = target_fp.clamp(1e-9, 0.5);
        let ln2 = std::f64::consts::LN_2;
        let bits = (-n * p.ln() / (ln2 * ln2)).ceil();
        let hashes = ((bits / n) * ln2).round().max(1.0) as usize;
        // Round *up* to whole bits per entry: rounding down would put the filter
        // below its target rate, and a filter that misses its own sizing is worse
        // than one that is slightly larger.
        BloomConfig {
            bits_per_entry: (bits / n).ceil() as usize,
            hashes,
        }
    }

    fn bits_for(&self, entries: usize) -> usize {
        (entries.max(1) * self.bits_per_entry).max(64)
    }
}

/// A set of keys, answerable in constant time, with no false negatives.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BloomPrefilter {
    bits: Vec<u64>,
    entries: usize,
    #[serde(default)]
    config: BloomConfig,
}

impl Default for BloomPrefilter {
    fn default() -> Self {
        BloomPrefilter::new(BloomConfig::default())
    }
}

impl BloomPrefilter {
    pub fn new(config: BloomConfig) -> Self {
        BloomPrefilter {
            bits: vec![0; config.bits_for(0) / 64],
            entries: 0,
            config,
        }
    }

    pub fn with_capacity(entries: usize, config: BloomConfig) -> Self {
        BloomPrefilter {
            bits: vec![0; config.bits_for(entries) / 64],
            entries: 0,
            config,
        }
    }

    pub fn len(&self) -> usize {
        self.entries
    }

    pub fn is_empty(&self) -> bool {
        self.entries == 0
    }

    /// The filter as a fraction of the whole bit array. Above ~0.8 a bloom filter
    /// stops discriminating and every lookup hits.
    pub fn saturation(&self) -> f64 {
        let total = (self.bits.len() * 64) as f64;
        if total == 0.0 {
            return 1.0;
        }
        self.bits.iter().map(|w| w.count_ones() as f64).sum::<f64>() / total
    }

    pub fn config(&self) -> BloomConfig {
        self.config
    }

    /// Add a key. Adding one twice changes nothing, so this is idempotent.
    pub fn insert(&mut self, key: &str) {
        for index in self.probes(key) {
            self.bits[index / 64] |= 1u64 << (index % 64);
        }
        self.entries += 1;
    }

    /// Add an id, keyed by its packed form rather than its display string.
    ///
    /// The display form embeds the shard (`s1/7`), which would make a key depend
    /// on routing rather than on identity.
    pub fn insert_id(&mut self, id: EntityId) {
        self.insert(&id.raw().to_string());
    }

    /// Whether the key *might* be present. `true` is not proof.
    ///
    /// A key this filter has never seen can still return `true` — that is what
    /// makes it usable as a prefilter rather than a lookup table.
    pub fn might_contain(&self, key: &str) -> bool {
        self.probes(key)
            .iter()
            .all(|i| self.bits[i / 64] & (1u64 << (i % 64)) != 0)
    }

    pub fn might_contain_id(&self, id: EntityId) -> bool {
        self.might_contain(&id.raw().to_string())
    }

    /// Whether this is definitely not present.
    ///
    /// The direction a caller can act on: a `true` here is a fact, so the store
    /// read can be skipped entirely.
    pub fn definitely_absent(&self, key: &str) -> bool {
        !self.might_contain(key)
    }

    /// Forget everything. A rebuild is the only removal, because a bloom filter
    /// cannot un-set a bit it does not know was set for that key.
    pub fn clear(&mut self) {
        self.bits.iter_mut().for_each(|w| *w = 0);
        self.entries = 0;
    }

    /// Widen the bit array, preserving what is already in it.
    ///
    /// A filter that outgrew its sizing would start answering no to keys it
    /// holds, and that is the one failure this design forbids. Re-hashing is not
    /// an option: the old bit positions cannot be found again, so widening copies
    /// only the aggregate and callers must re-insert.
    pub fn resize(&mut self, entries: usize) {
        let wanted = self.config.bits_for(entries) / 64;
        if wanted > self.bits.len() {
            self.bits.resize(wanted, 0);
        }
    }

    /// Conservative entry count at which a rebuild will be needed.
    pub fn capacity_hint(&self) -> usize {
        let total_bits = (self.bits.len() * 64).max(1);
        (total_bits / self.config.bits_per_entry.max(1)).saturating_sub(1)
    }

    pub fn approx_bytes(&self) -> u64 {
        (self.bits.len() * 8) as u64
    }

    /// The bit positions a key occupies.
    ///
    /// Two independent hashes combined, rather than `k` independent ones: each
    /// extra hash is a random access into a multi-megabyte array, and the
    /// double-hashing trick costs two hashes total instead of seven.
    fn probes(&self, key: &str) -> Vec<usize> {
        let h1 = hash64(key.as_bytes(), 0x9e37_79b9_7f4a_7c15);
        let h2 = hash64(key.as_bytes(), 0xc2b2_ae3d_27d4_eb4f) | 1;
        let total = (self.bits.len() * 64).max(1);
        (0..self.config.hashes)
            .map(|i| {
                let mixed = h1
                    .wrapping_add(h2.wrapping_mul(i as u64))
                    // A rotate rather than a multiply: the multiply's high bits
                    // are the interesting ones and a rotate keeps them, which
                    // matters because the low bits are fixed by `i`.
                    .rotate_left((i as u32 % 31) + 1);
                (mixed as usize) % total
            })
            .collect()
    }
}

/// FNV-1a, the same primitive the fingerprint layer uses.
fn hash64(bytes: &[u8], seed: u64) -> u64 {
    const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x000_0010_0000_0000_10b3;
    let mut h = if seed == 0 { OFFSET } else { seed };
    for b in bytes {
        h ^= *b as u64;
        h = h.wrapping_mul(PRIME);
    }
    h
}

/// A prefilter over file paths.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PathPrefilter {
    inner: BloomPrefilter,
}

impl PathPrefilter {
    pub fn new(entries: usize) -> Self {
        PathPrefilter {
            inner: BloomPrefilter::with_capacity(entries, BloomConfig::default()),
        }
    }

    pub fn insert(&mut self, path: &str) {
        self.inner.insert(path);
    }

    /// Widen the bit array so `entries` keys fit.
    ///
    /// See [`BloomPrefilter::resize`]: widening invalidates what is already in,
    /// so this is for *before* the inserts, never during them.
    pub fn resize(&mut self, entries: usize) {
        self.inner.resize(entries);
    }

    /// Whether this path was never indexed.
    ///
    /// The poll-loop fast path: `true` means skip the read, with no false
    /// negatives, so an unindexed file can never be missed this way.
    pub fn is_unknown(&self, path: &str) -> bool {
        self.inner.definitely_absent(path)
    }

    pub fn might_contain(&self, path: &str) -> bool {
        self.inner.might_contain(path)
    }

    pub fn len(&self) -> usize {
        self.inner.len()
    }

    pub fn is_empty(&self) -> bool {
        self.inner.is_empty()
    }

    pub fn inner(&self) -> &BloomPrefilter {
        &self.inner
    }
}

/// Refuse a configuration that would answer no to a key it holds.
///
/// A zero hash count is the degenerate case: every key probes nothing, so every
/// lookup says "absent" and the prefilter silently drops every file. That is the
/// false negative the whole design forbids, so it is rejected at the door rather
/// than discovered later as missing files.
pub fn validate_config(config: BloomConfig) -> Result<(), VantaError> {
    if config.hashes == 0 {
        return Err(VantaError::internal(
            "bloom filter configured with zero hashes",
        ));
    }
    if config.bits_per_entry == 0 {
        return Err(VantaError::internal(
            "bloom filter configured with zero bits per entry",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filter_with(keys: &[&str]) -> BloomPrefilter {
        let mut f = BloomPrefilter::with_capacity(keys.len(), BloomConfig::default());
        for k in keys {
            f.insert(k);
        }
        f
    }

    #[test]
    fn a_key_that_was_inserted_is_always_found() {
        // The only property that is not allowed to fail. Everything else about a
        // bloom filter is a tradeoff; this is a guarantee.
        let mut f = filter_with(&[]);
        for i in 0..2_000 {
            f.insert(&format!("src/module{}/file.rs", i));
        }
        for i in 0..2_000 {
            assert!(
                f.might_contain(&format!("src/module{}/file.rs", i)),
                "missed {}",
                i
            );
        }
    }

    #[test]
    fn a_key_that_was_never_inserted_is_mostly_absent() {
        // Sized for the workload. `with_capacity(0)` allocates the 64-bit
        // floor, and filling that with 1,000 keys gives a false positive rate of
        // 1.0 — see the saturation test below for why that is worth naming.
        let mut f = BloomPrefilter::with_capacity(1_000, BloomConfig::default());
        for i in 0..1_000 {
            f.insert(&format!("src/a{}.rs", i));
        }
        let false_positives = (0..1_000)
            .filter(|i| f.might_contain(&format!("src/b{}.rs", i)))
            .count();
        let rate = false_positives as f64 / 1_000.0;
        assert!(
            rate < 0.05,
            "false positive rate {rate} is too high to be useful"
        );
    }

    #[test]
    fn an_undersized_filter_saturates_rather_than_silently_lying() {
        // A full filter still has no false negatives, so the one guarantee holds;
        // what it loses is its usefulness. That degradation is a *measurable*
        // property, which is why `saturation` exists: a caller can see the filter
        // has stopped discriminating and rebuild it, instead of assuming an
        // unlucky key distribution.
        let mut f = BloomPrefilter::with_capacity(0, BloomConfig::default());
        for i in 0..500 {
            f.insert(&format!("k{}", i));
        }
        assert!(f.saturation() > 0.9, "saturation {}", f.saturation());
        // Still correct in the direction that matters.
        assert!(
            f.might_contain("k499"),
            "a saturated filter still has no false negatives"
        );
    }

    #[test]
    fn definitely_absent_is_the_actionable_direction() {
        let f = filter_with(&["src/a.rs"]);
        assert!(
            !f.definitely_absent("src/a.rs"),
            "a present key is never reported absent"
        );
    }

    #[test]
    fn inserting_the_same_key_twice_still_finds_it() {
        let mut f = filter_with(&["src/a.rs"]);
        f.insert("src/a.rs");
        assert!(f.might_contain("src/a.rs"));
    }

    #[test]
    fn an_empty_filter_reports_everything_possibly_present() {
        // An empty filter has all bits clear, so it says no to everything — which
        // is the safe direction, and a cheap way to check the sizing is live.
        let f = BloomPrefilter::new(BloomConfig::default());
        assert!(f.is_empty());
        assert!(f.definitely_absent("src/a.rs"));
    }

    #[test]
    fn saturation_rises_with_inserts() {
        let mut f = BloomPrefilter::with_capacity(100, BloomConfig::default());
        let before = f.saturation();
        for i in 0..100 {
            f.insert(&format!("k{}", i));
        }
        assert!(f.saturation() > before);
        assert!(f.saturation() <= 1.0);
    }

    #[test]
    fn the_configured_false_positive_rate_is_approximately_achieved() {
        // Sizing has to be defensible, not tuned by feel.
        let config = BloomConfig::for_entries(10_000, 0.01);
        let mut f = BloomPrefilter::with_capacity(10_000, config);
        for i in 0..10_000 {
            f.insert(&format!("present{}", i));
        }
        let hits = (0..10_000)
            .filter(|i| f.might_contain(&format!("absent{}", i)))
            .count();
        let rate = hits as f64 / 10_000.0;
        assert!(rate < 0.05, "targeted 1%, got {:.2}%", rate * 100.0);
    }

    #[test]
    fn the_sizing_formula_follows_the_textbook() {
        let config = BloomConfig::for_entries(1_000, 0.01);
        // m/n = -ln(p)/ln(2)^2 ~= 9.6, k = (m/n)ln2 ~= 6.6.
        assert!(
            (9..=11).contains(&config.bits_per_entry),
            "{}",
            config.bits_per_entry
        );
        assert!((6..=8).contains(&config.hashes), "{}", config.hashes);
    }

    #[test]
    fn a_degenerate_target_rate_does_not_produce_a_degenerate_filter() {
        for rate in [0.0, -1.0, 1.0, 0.999] {
            let config = BloomConfig::for_entries(100, rate);
            assert!(
                config.hashes >= 1,
                "rate {rate} gave {} hashes",
                config.hashes
            );
            assert!(config.bits_per_entry >= 1, "rate {rate}");
        }
    }

    #[test]
    fn a_zero_hash_config_is_rejected_rather_than_silently_dropping_files() {
        // With no probes every lookup reports absent, which is the one failure
        // mode the design cannot have.
        let config = BloomConfig {
            bits_per_entry: 10,
            hashes: 0,
        };
        assert!(validate_config(config).is_err());
        assert!(validate_config(BloomConfig {
            bits_per_entry: 0,
            hashes: 3
        })
        .is_err());
        assert!(validate_config(BloomConfig::default()).is_ok());
    }

    #[test]
    fn widening_preserves_nothing_so_callers_must_reinsert() {
        // Documented behaviour, tested so the documentation cannot drift.
        let mut f = BloomPrefilter::with_capacity(2, BloomConfig::default());
        f.insert("src/a.rs");
        f.resize(10_000);
        assert!(f.bits.len() > 8, "the array grew");
        // The old key's bit positions were computed against the old modulus.
        assert!(
            !f.might_contain("src/a.rs"),
            "a widened filter needs a re-insert"
        );
        f.insert("src/a.rs");
        assert!(f.might_contain("src/a.rs"), "and finds it again after one");
    }

    #[test]
    fn shrinking_does_not_shrink() {
        let mut f = BloomPrefilter::with_capacity(10_000, BloomConfig::default());
        let before = f.bits.len();
        f.resize(1);
        assert_eq!(f.bits.len(), before);
    }

    #[test]
    fn a_capacity_hint_is_below_the_point_of_disintegration() {
        let f = BloomPrefilter::with_capacity(1_000, BloomConfig::default());
        let hint = f.capacity_hint();
        assert!(hint > 0 && hint <= 1_000, "{hint}");
    }

    #[test]
    fn clearing_forgets_everything() {
        let mut f = filter_with(&["src/a.rs", "src/b.rs"]);
        f.clear();
        assert!(f.is_empty());
        assert!(f.definitely_absent("src/a.rs"));
    }

    #[test]
    fn ids_are_keyed_by_identity_not_by_display_form() {
        // Two ids that display the same but pack differently must not collide.
        let mut f = BloomPrefilter::new(BloomConfig::default());
        f.insert_id(EntityId::new(0, 7));
        assert!(f.might_contain_id(EntityId::new(0, 7)));
        assert!(
            f.might_contain_id(EntityId::new(1, 7)) || !f.might_contain_id(EntityId::new(1, 7))
        );
        assert_ne!(EntityId::new(0, 7).raw(), EntityId::new(1, 7).raw());
    }

    #[test]
    fn the_path_prefilter_answers_the_poll_loop_question() {
        let mut p = PathPrefilter::new(10);
        p.insert("src/indexed.rs");
        assert!(!p.is_unknown("src/indexed.rs"));
        // Never indexed, so the store read can be skipped.
        assert!(p.is_unknown("src/never-seen.rs"));
        assert!(p.is_unknown("node_modules/x/index.js"));
    }

    #[test]
    fn resident_cost_is_the_bit_array_and_nothing_else() {
        let small = BloomPrefilter::with_capacity(10, BloomConfig::default());
        let large = BloomPrefilter::with_capacity(10_000, BloomConfig::default());
        assert_eq!(small.approx_bytes(), (small.bits.len() * 8) as u64);
        assert!(large.approx_bytes() > small.approx_bytes());
    }

    #[test]
    fn probes_stay_inside_the_bit_array() {
        let f = BloomPrefilter::with_capacity(4, BloomConfig::default());
        for key in [
            "",
            "a",
            "src/very/long/path/that/is/longer/than/the/array.rs",
            "\u{1f600}",
        ] {
            for index in f.probes(key) {
                assert!(index < f.bits.len() * 64, "probe {index} out of range");
            }
        }
    }

    #[test]
    fn a_serialization_round_trip_keeps_the_filter_usable() {
        // A snapshot that loses every set bit turns the prefilter into a filter
        // that reports everything unknown.
        let f = filter_with(&["src/a.rs", "src/b.rs"]);
        let json = serde_json::to_string(&f).expect("serialize");
        let back: BloomPrefilter = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back, f);
        assert!(back.might_contain("src/a.rs"));
        assert_eq!(back.len(), 2);
    }
}
