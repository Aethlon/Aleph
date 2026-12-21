//! Resource budgets and the hot/warm/cold response to pressure.
//!
//! VANTA's index size is bounded by the repository, which is not something the
//! user controls. Left alone, opening a monorepo indexes until the machine
//! swaps. A budget turns that into a policy question: given a memory ceiling,
//! which indexes stay resident, and what gets demoted first.

use serde::{Deserialize, Serialize};

use crate::activity::Tier;

/// Static limits. These are user-facing and live in `config.toml`, because they
/// are the same for every project the user opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Budget {
    /// Resident ceiling for the sparse indexes, in mebibytes.
    pub max_index_memory_mb: u64,
    /// Ceiling on parse workers. Each holds a tree, so this is the single
    /// biggest lever on peak memory.
    pub max_parallel_parsers: usize,
    /// Ceiling on queued paths. Past this the queue drops the lowest-priority
    /// entries rather than growing without bound.
    pub max_index_queue: usize,
    /// Directory tier below which entities are not held resident.
    pub min_resident_tier: Tier,
}

impl Default for Budget {
    fn default() -> Self {
        // 2 GiB of index on a developer machine is generous but survivable;
        // the deserializer default-fills every field so a partial `[vanta]`
        // block in config.toml can never zero these out and make VANTA refuse
        // to index anything.
        Budget {
            max_index_memory_mb: 2048,
            max_parallel_parsers: 8,
            max_index_queue: 10_000,
            min_resident_tier: Tier::Warm,
        }
    }
}

impl Budget {
    /// Whether a tier is allowed to stay resident under this budget.
    pub fn allows_resident(&self, tier: Tier) -> bool {
        tier >= self.min_resident_tier
    }

    /// How many parse workers to run for a queue of `pending` paths.
    ///
    /// Returns fewer workers for a short queue rather than parking idle ones:
    /// a thread per core on a three-file change costs more than it saves.
    pub fn parser_workers(&self, pending: usize) -> usize {
        pending.min(self.max_parallel_parsers).max(1)
    }

    /// Whether the queue should shed entries.
    pub fn queue_is_over_budget(&self, queued: usize) -> bool {
        queued > self.max_index_queue
    }
}

/// Current pressure, as observed rather than configured.
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd)]
pub struct Pressure {
    /// Resident index bytes.
    pub resident_bytes: u64,
}

impl Pressure {
    /// Fraction of the budget in use, `0.0..=1.0`, saturating.
    pub fn utilisation(&self, budget: &Budget) -> f64 {
        let ceiling = budget.max_index_memory_mb.saturating_mul(1024 * 1024);
        if ceiling == 0 {
            return 1.0;
        }
        (self.resident_bytes as f64 / ceiling as f64).clamp(0.0, 1.0)
    }

    /// Whether demotion is warranted.
    ///
    /// Hysteresis: demote at 85% but resume only below 65%. Without the gap, a
    /// working set hovering near the ceiling would thrash - demote, free a
    /// little, immediately reload, demote again - and burn more I/O than the
    /// budget was ever meant to save.
    pub const DEMOTE_AT: f64 = 0.85;
    pub const RESUME_BELOW: f64 = 0.65;

    pub fn should_demote(&self, budget: &Budget) -> bool {
        self.utilisation(budget) >= Self::DEMOTE_AT
    }

    /// Whether previously demoted data may come back.
    pub fn may_resume(&self, budget: &Budget) -> bool {
        self.utilisation(budget) <= Self::RESUME_BELOW
    }
}

/// What the index should do about a tier given current pressure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Residency {
    /// Hold in the sparse indexes.
    Resident,
    /// Evict from the indexes; the store still has it.
    Evict,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Resolver {
    budget: Budget,
    demoted: bool,
}

impl Resolver {
    pub fn new(budget: Budget) -> Self {
        Resolver {
            budget,
            demoted: false,
        }
    }

    /// Where a tier should live right now.
    ///
    /// Cold is evicted regardless of pressure: its whole purpose is to not be
    /// resident, and letting pressure promote it would defeat the tiering.
    pub fn residency(&self, tier: Tier) -> Residency {
        if tier == Tier::Cold || !self.budget.allows_resident(tier) {
            return Residency::Evict;
        }
        if self.demoted && tier == Tier::Warm {
            return Residency::Evict;
        }
        Residency::Resident
    }

    /// Fold in freshly observed pressure, updating the demotion latch.
    pub fn observe(&mut self, pressure: Pressure) {
        if self.demoted {
            if pressure.may_resume(&self.budget) {
                self.demoted = false;
            }
        } else if pressure.should_demote(&self.budget) {
            self.demoted = true;
        }
    }

    pub fn is_demoted(&self) -> bool {
        self.demoted
    }

    pub fn budget(&self) -> &Budget {
        &self.budget
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_usable_without_configuration() {
        let b = Budget::default();
        assert_eq!(b.max_index_memory_mb, 2048);
        assert_eq!(b.max_parallel_parsers, 8);
    }

    #[test]
    fn a_zero_memory_budget_reads_as_fully_over_budget() {
        // A degenerate config must not silently allow unbounded residency.
        let b = Budget {
            max_index_memory_mb: 0,
            ..Budget::default()
        };
        assert_eq!(Pressure { resident_bytes: 1 }.utilisation(&b), 1.0);
    }

    #[test]
    fn utilisation_saturates_at_one() {
        let b = Budget {
            max_index_memory_mb: 1,
            ..Budget::default()
        };
        let p = Pressure {
            resident_bytes: 1024 * 1024 * 99,
        };
        assert_eq!(p.utilisation(&b), 1.0);
    }

    #[test]
    fn a_short_queue_uses_fewer_workers() {
        let b = Budget {
            max_parallel_parsers: 8,
            ..Budget::default()
        };
        assert_eq!(b.parser_workers(3), 3);
        assert_eq!(b.parser_workers(50), 8);
        assert_eq!(b.parser_workers(0), 1, "never return zero workers");
    }

    #[test]
    fn hot_survives_normal_pressure_but_warm_is_evicted_under_it() {
        let budget = Budget {
            max_index_memory_mb: 1,
            ..Budget::default()
        };
        let mut r = Resolver::new(budget.clone());
        r.observe(Pressure {
            resident_bytes: 900 * 1024,
        });
        assert!(r.is_demoted());
        assert_eq!(r.residency(Tier::Hot), Residency::Resident);
        assert_eq!(r.residency(Tier::Warm), Residency::Evict);
    }

    #[test]
    fn demotion_and_resume_are_hysteretic() {
        // Without hysteresis a working set near the ceiling thrashes.
        let budget = Budget {
            max_index_memory_mb: 100,
            ..Budget::default()
        };
        let mut r = Resolver::new(budget);
        r.observe(Pressure {
            resident_bytes: 90 * 1024 * 1024,
        });
        assert!(r.is_demoted());
        // 80% is above RESUME_BELOW but below DEMOTE_AT: must not flip back.
        r.observe(Pressure {
            resident_bytes: 80 * 1024 * 1024,
        });
        assert!(r.is_demoted(), "must not resume above the resume threshold");
        r.observe(Pressure {
            resident_bytes: 60 * 1024 * 1024,
        });
        assert!(!r.is_demoted());
    }

    #[test]
    fn cold_is_never_resident_even_under_no_pressure() {
        let budget = Budget {
            max_index_memory_mb: 4096,
            ..Budget::default()
        };
        let r = Resolver::new(budget);
        assert_eq!(r.residency(Tier::Cold), Residency::Evict);
    }

    #[test]
    fn the_queue_sheds_only_past_its_ceiling() {
        let b = Budget {
            max_index_queue: 100,
            ..Budget::default()
        };
        assert!(!b.queue_is_over_budget(100));
        assert!(b.queue_is_over_budget(101));
    }

    #[test]
    fn tier_ordering_is_cold_below_warm_below_hot() {
        assert!(Tier::Cold < Tier::Warm);
        assert!(Tier::Warm < Tier::Hot);
    }
}
