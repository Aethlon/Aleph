//! Adaptive indexing: keeping hot what the user actually works on.
//!
//! A repository's most-edited directory is not its most important one, and
//! neither is necessarily the one an agent is about to touch. All three are
//! signals, and they decay, because a directory that was busy last month and is
//! quiet now should stop holding memory.

use serde::{Deserialize, Serialize};

/// Weighted, decaying activity counters for one directory.
///
/// Persisted per project in `vanta_activity`, never in `config.toml` - that file
/// is app-global and has previously grown to 160 MB, which is not a place for
/// counters that change on every keystroke.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ActivityScore {
    pub opens: u32,
    pub edits: u32,
    pub queries: u32,
    /// Times an agent's context actually read something in this directory.
    pub agent_reads: u32,
    /// How many entities elsewhere in the graph depend on this directory.
    pub dependents: u32,
    /// Unix milliseconds of the last recorded event.
    pub last_seen_ms: u64,
}

impl ActivityScore {
    /// Relative weights. `edits` dominates because it is the least ambiguous
    /// signal, but `agent_reads` is weighted highly because it reflects work
    /// that has not happened yet - a directory an agent keeps querying is about
    /// to be edited.
    const W_OPEN: f64 = 1.0;
    const W_EDIT: f64 = 3.0;
    const W_QUERY: f64 = 1.5;
    const W_AGENT: f64 = 2.5;
    const W_DEPENDENTS: f64 = 0.4;

    /// Half-life for the decay, in days. Two weeks is long enough that a normal
    /// working rhythm does not lose its hot set, and short enough that an
    /// abandoned feature stops being indexed first.
    pub const HALF_LIFE_DAYS: f64 = 14.0;

    pub fn record_open(&mut self, now_ms: u64) {
        self.opens = self.opens.saturating_add(1);
        self.last_seen_ms = now_ms;
    }

    pub fn record_edit(&mut self, now_ms: u64) {
        self.edits = self.edits.saturating_add(1);
        self.last_seen_ms = now_ms;
    }

    pub fn record_query(&mut self, now_ms: u64) {
        self.queries = self.queries.saturating_add(1);
        self.last_seen_ms = now_ms;
    }

    pub fn record_agent_read(&mut self, now_ms: u64) {
        self.agent_reads = self.agent_reads.saturating_add(1);
        self.last_seen_ms = now_ms;
    }

    /// Raw weighted total, before decay.
    pub fn raw(&self) -> f64 {
        self.opens as f64 * Self::W_OPEN
            + self.edits as f64 * Self::W_EDIT
            + self.queries as f64 * Self::W_QUERY
            + self.agent_reads as f64 * Self::W_AGENT
            + self.dependents as f64 * Self::W_DEPENDENTS
    }

    /// Activity as of `now_ms`, with an untouched directory decaying towards
    /// zero.
    ///
    /// Exponentially rather than linearly: linear decay would keep a
    /// long-dead directory at a constant offset forever, whereas exponential
    /// decay means an old directory is eventually indistinguishable from a new
    /// one, which is the behaviour a hot/warm/cold policy needs.
    pub fn decayed(&self, now_ms: u64) -> f64 {
        if self.last_seen_ms == 0 || now_ms <= self.last_seen_ms {
            return self.raw();
        }
        let age_days = (now_ms - self.last_seen_ms) as f64 / 86_400_000.0;
        self.raw() * 0.5f64.powf(age_days / Self::HALF_LIFE_DAYS)
    }

    /// Tiering thresholds. `hot` is deliberately reachable by a single busy
    /// afternoon, because the cost of a false hot is only memory, whereas the
    /// cost of a false cold is a re-parse.
    pub fn tier(&self, now_ms: u64) -> Tier {
        match self.decayed(now_ms) {
            s if s >= 200.0 => Tier::Hot,
            s if s >= 40.0 => Tier::Warm,
            _ => Tier::Cold,
        }
    }
}

/// Residency tier. Declaration order is the ordering: `Cold` is least
/// resident, `Hot` most. The order is load-bearing (`Tier: Ord` is compared
/// directly against a budget's `min_resident_tier`) and is persisted, so append
/// only and never reorder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Tier {
    /// On disk, only re-read if explicitly asked for.
    Cold = 0,
    /// On disk, loaded on access.
    Warm = 1,
    /// Fully resident in the sparse indexes.
    Hot = 2,
}

impl Tier {
    /// Higher tier numbers are more resident.
    pub const fn is_resident(self) -> bool {
        matches!(self, Tier::Hot)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: u64 = 86_400_000;
    const NOW: u64 = 1_800_000_000_000;

    #[test]
    fn edits_outweigh_opens() {
        let mut opens = ActivityScore::default();
        let mut edits = ActivityScore::default();
        for _ in 0..10 {
            opens.record_open(NOW);
            edits.record_edit(NOW);
        }
        assert!(edits.raw() > opens.raw());
    }

    #[test]
    fn a_never_touched_directory_scores_nothing() {
        let fresh = ActivityScore::default();
        assert_eq!(fresh.decayed(NOW), 0.0);
        assert_eq!(fresh.tier(NOW), Tier::Cold);
    }

    #[test]
    fn activity_decays_to_roughly_half_after_one_half_life() {
        let mut s = ActivityScore::default();
        for _ in 0..100 {
            s.record_edit(NOW);
        }
        let fresh = s.decayed(NOW);
        let later = s.decayed(NOW + (ActivityScore::HALF_LIFE_DAYS as u64) * DAY);
        assert!(
            (later / fresh - 0.5).abs() < 0.01,
            "expected ~half, got {}",
            later / fresh
        );
    }

    #[test]
    fn a_stale_hot_directory_demotes() {
        // The behaviour that stops an abandoned feature holding memory forever.
        let mut s = ActivityScore::default();
        for _ in 0..200 {
            s.record_edit(NOW);
        }
        assert_eq!(s.tier(NOW), Tier::Hot);
        assert!(s.tier(NOW + 60 * DAY) < Tier::Hot);
    }

    #[test]
    fn agent_reads_promote_a_directory() {
        let mut edited = ActivityScore::default();
        for _ in 0..10 {
            edited.record_edit(NOW);
        }
        let mut agent_touched = edited.clone();
        for _ in 0..10 {
            agent_touched.record_agent_read(NOW);
        }
        assert!(agent_touched.raw() > edited.raw());
    }

    #[test]
    fn a_clock_that_goes_backwards_does_not_panic_or_inflate() {
        // NTP corrections and DST-shuffled mtimes both produce `now < last_seen`.
        let mut s = ActivityScore::default();
        s.record_edit(NOW);
        let raw = s.raw();
        assert_eq!(s.decayed(NOW - DAY), raw);
    }

    #[test]
    fn counters_saturate_rather_than_overflowing() {
        let mut s = ActivityScore::default();
        s.edits = u32::MAX;
        s.record_edit(NOW);
        assert_eq!(s.edits, u32::MAX);
    }

    #[test]
    fn hot_tiers_are_resident_and_cold_ones_are_not() {
        assert!(Tier::Hot.is_resident());
        assert!(!Tier::Warm.is_resident());
        assert!(!Tier::Cold.is_resident());
    }
}
