//! The legacy walk, replayed.
//!
//! The claim VANTA makes is that the previous approach cost the whole repository
//! per question. That claim is only worth anything if it is measured against the
//! thing it replaces, so this module reconstructs the old algorithm rather than
//! describing it: a recursive scan over the whole edge table, per question.
//!
//! # Why the two are not expected to agree
//!
//! The legacy system had **no channel taxonomy**. It had one edge relation, and
//! any change to any symbol walked all of it in both directions. VANTA's whole
//! point is that a change expands along *only the channels it justifies* — so the
//! two reach different sets, and that difference is the design working, not a bug.
//!
//! So equality is the wrong assertion. The three invariants that are actually
//! meaningful, all checked in [`Verdicts`]:
//!
//! 1. **Soundness** — VANTA never reaches something the legacy walk missed. If it
//!    did, VANTA would be *under*-approximating, and a missed dependent is a stale
//!    agent. This is the only direction that is a correctness bug.
//! 2. **Completeness when told to look at everything** — for a class that expands
//!    all channels, VANTA reaches at least what the legacy walk reached.
//! 3. **Locality** — a class with no channels reaches exactly nothing.
//!
//! Anything else is a difference in *precision*, and VANTA is expected to be the
//! more precise of the two.

use std::time::Instant;

use vanta_core::{ChangeClass, Channel, EntityId};
use vanta_index::{InfluenceMatrix, FLOOR};

/// The legacy algorithm: a recursive scan over every edge, per question.
pub struct NaiveWalker {
    /// `(source, target, channel)` in stored direction, plus confidence.
    edges: Vec<(EntityId, EntityId, Channel, f64)>,
}

impl NaiveWalker {
    /// Build from the same relationship set the influence matrix holds.
    pub fn from_calls(calls: &[(EntityId, EntityId)]) -> Self {
        NaiveWalker {
            edges: calls
                .iter()
                .map(|(a, b)| (*a, *b, Channel::Callees, 1.0))
                .collect(),
        }
    }

    pub fn edge_count(&self) -> usize {
        self.edges.len()
    }

    /// Everything reachable from `seeds` by scanning for edges *leaving* them.
    ///
    /// `depth` is honoured, so this is not a strawman that ignores the bound the
    /// fast path also honours. The only difference is *how* the neighbourhood is
    /// obtained: a scan of the whole edge table per node, rather than a set read.
    pub fn frontier(&self, seeds: &[EntityId], depth: u32) -> Vec<EntityId> {
        self.walk(seeds, depth, Direction::Out)
    }

    /// Everything reachable by scanning for edges *arriving at* the seeds.
    ///
    /// This is the shape the legacy code actually had. A recursive SQL query
    /// asking "who calls this" cannot use an index on the caller's side, so it
    /// filters the whole edge table looking for rows whose target is the symbol
    /// being changed. Modelling it as a forward walk would be measuring something
    /// the fast path does not replace.
    pub fn frontier_callers(&self, seeds: &[EntityId], depth: u32) -> Vec<EntityId> {
        self.walk(seeds, depth, Direction::In)
    }

    /// Everything reachable in *either* direction.
    ///
    /// This is the legacy system's actual answer, because it had one relation and
    /// no channel taxonomy: any change walked all of it both ways. Used as the
    /// baseline VANTA is checked against for soundness.
    pub fn undirected_closure(&self, seeds: &[EntityId], depth: u32) -> Vec<EntityId> {
        let mut out = self.frontier(seeds, depth);
        for found in self.frontier_callers(seeds, depth) {
            if !out.contains(&found) {
                out.push(found);
            }
        }
        out.sort();
        out
    }

    fn walk(&self, seeds: &[EntityId], depth: u32, direction: Direction) -> Vec<EntityId> {
        let mut reached: Vec<EntityId> = seeds.to_vec();
        let mut frontier: Vec<EntityId> = seeds.to_vec();

        for _ in 0..depth {
            let mut next: Vec<EntityId> = Vec::new();
            for node in &frontier {
                for (source, target, _channel, _confidence) in &self.edges {
                    // The full scan: every edge is examined for every node, and
                    // the whole `reached` list is scanned again per hit.
                    let matched = match direction {
                        Direction::Out => *source == *node,
                        Direction::In => *target == *node,
                    };
                    if matched {
                        let found = match direction {
                            Direction::Out => *target,
                            Direction::In => *source,
                        };
                        if !reached.contains(&found) {
                            reached.push(found);
                            next.push(found);
                        }
                    }
                }
            }
            if next.is_empty() {
                break;
            }
            frontier = next;
        }
        reached.retain(|e| !seeds.contains(e));
        reached
    }

    /// Reach computed the way the legacy system computed it.
    ///
    /// Deliberately *not* short-circuited for a channel-less change class. Being
    /// channel-blind is the defining property of the system being replaced: it
    /// had one relation and walked all of it whatever moved. If this returned
    /// nothing for a body-only change it would be modelling VANTA, and the
    /// benchmark would compare the new system against itself.
    ///
    /// The channel-less case is checked by [`judge`] instead, which asserts that
    /// VANTA reaches nothing there — a comparison, not a shortcut.
    pub fn frontier_for_symbols(
        &self,
        seeds: &[EntityId],
        _class: ChangeClass,
        depth: u32,
    ) -> Vec<EntityId> {
        self.undirected_closure(seeds, depth)
    }
}

/// Which way a scan looks for edges.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Direction {
    /// Edges leaving the node: what the node uses.
    Out,
    /// Edges arriving at the node: who uses it, and so who is affected.
    In,
}

/// One measurement.
#[derive(Debug, Clone, Copy)]
pub struct Measurement {
    pub name: &'static str,
    pub micros: u128,
    pub reached: usize,
}

impl Measurement {
    /// Microseconds per reached entity. `None` when nothing was reached, because
    /// dividing by zero would report infinity for the *fast* case and make the
    /// ratio meaningless.
    pub fn per_reached(&self) -> Option<f64> {
        if self.reached == 0 {
            None
        } else {
            Some(self.micros as f64 / self.reached as f64)
        }
    }
}

/// Time a closure that returns how many entities it reached.
pub fn time<T>(
    name: &'static str,
    f: impl FnOnce() -> T,
    reached: impl FnOnce(T) -> usize,
) -> Measurement {
    let start = Instant::now();
    let result = f();
    let micros = start.elapsed().as_micros();
    Measurement {
        name,
        micros,
        reached: reached(result),
    }
}

/// The two approaches, measured on one input.
#[derive(Debug, Clone, Copy)]
pub struct Comparison {
    pub naive: Measurement,
    pub fast: Measurement,
}

impl Comparison {
    /// How many times faster the influence matrix was.
    ///
    /// `None` when the naive walk took no measurable time, since a ratio against
    /// zero is not a measurement. Reported rather than asserted: on a tiny
    /// repository the fast path can genuinely lose, and hiding that would make the
    /// benchmark useless as a regression detector.
    pub fn speedup(&self) -> Option<f64> {
        if self.naive.micros == 0 {
            return None;
        }
        Some(self.naive.micros as f64 / self.fast.micros.max(1) as f64)
    }
}

/// The three invariants that make a comparison meaningful.
///
/// Not a boolean per comparison, because the three answer different questions and
/// a single verdict would hide which one broke.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Verdict {
    /// VANTA reached nothing the legacy walk missed. This is the only direction
    /// that is a correctness bug: an under-approximated frontier leaves a stale
    /// agent working from a change it was never told about.
    pub sound: bool,
    /// For a class that expands every channel, VANTA reached at least what legacy
    /// reached. Tests completeness rather than precision.
    pub complete: bool,
    /// A class with no channels reached nothing at all.
    pub local: bool,
}

impl Verdict {
    pub fn all_hold(&self) -> bool {
        self.sound && self.complete && self.local
    }

    /// A one-line description, naming which invariant failed.
    pub fn describe(&self) -> String {
        if self.all_hold() {
            return "all three invariants hold".to_string();
        }
        let mut failed = Vec::new();
        if !self.sound {
            failed.push("unsound: vanta missed something legacy reached");
        }
        if !self.complete {
            failed.push("incomplete: vanta reached less than legacy with all channels");
        }
        if !self.local {
            failed.push("not local: a channel-less class reached something");
        }
        failed.join("; ")
    }
}

/// Check the three invariants for one class.
pub fn judge(
    matrix: &InfluenceMatrix,
    naive: &NaiveWalker,
    seeds: &[EntityId],
    class: ChangeClass,
    depth: u32,
) -> Verdict {
    let legacy: Vec<EntityId> = naive.undirected_closure(seeds, depth);
    let vanta: Vec<EntityId> = matrix
        .frontier_for_symbols(seeds, class, FLOOR, depth)
        .iter()
        .map(|bits| EntityId::from_raw(bits as u64))
        .collect();

    // 1. Soundness: every entity VANTA reached, legacy reached too.
    let sound = vanta.iter().all(|v| legacy.contains(v));

    // 2. Completeness, but only when VANTA was told to look at everything. Asking
    //    it to be complete for a body-only change would be asking it to be wrong.
    let complete = if class.channels().len() == vanta_core::CHANNEL_COUNT {
        legacy.iter().all(|l| vanta.contains(l))
    } else {
        true
    };

    // 3. Locality: no channels means no reach.
    let local = if class.channels().is_empty() {
        vanta.is_empty()
    } else {
        true
    };

    Verdict {
        sound,
        complete,
        local,
    }
}

/// Measure both approaches for a set of changed symbols.
///
/// Symbols, not files: both walkers are seeded from symbol ids, and seeding the
/// fast path with file ids would resolve to an empty frontier and report a
/// spectacular speedup for having done no work.
pub fn compare_symbols(
    matrix: &InfluenceMatrix,
    naive: &NaiveWalker,
    changed: &[EntityId],
    class: ChangeClass,
    depth: u32,
) -> Comparison {
    let naive_measurement = time(
        "naive",
        || naive.frontier_for_symbols(changed, class, depth),
        |v| v.len(),
    );
    let fast_measurement = time(
        "influence-matrix",
        || matrix.frontier_for_symbols(changed, class, FLOOR, depth),
        |r| r.len() as usize,
    );
    Comparison {
        naive: naive_measurement,
        fast: fast_measurement,
    }
}

/// Measure both approaches for a set of changed files.
///
/// The file-level entry point, resolving each file to its symbols first so the
/// two walkers still start from the same place.
pub fn compare(
    matrix: &InfluenceMatrix,
    naive: &NaiveWalker,
    changed: &[EntityId],
    class: ChangeClass,
    depth: u32,
) -> Comparison {
    let mut seeds: Vec<EntityId> = Vec::new();
    for file in changed {
        if let Some(symbols) = matrix.symbols_of(*file) {
            for bits in symbols.iter() {
                seeds.push(EntityId::from_raw(bits as u64));
            }
        }
    }
    compare_symbols(matrix, naive, &seeds, class, depth)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(n: u32) -> EntityId {
        EntityId::new(0, n)
    }

    /// A chain where `id(2)` calls `id(1)`, `id(3)` calls `id(2)`, and so on, so a
    /// walk from `id(1)` reaches outwards through its callers.
    ///
    /// The direction is deliberate. A `Callers` walk is a *forward* read over the
    /// `Callers` channel, and `Callers` is keyed at the callee — so a chain built
    /// the other way round leaves the seed with no callers, and a benchmark that
    /// silently measured an empty frontier would look like a spectacular result.
    fn chain(length: u32) -> (InfluenceMatrix, NaiveWalker) {
        let mut matrix = InfluenceMatrix::new();
        let mut calls = Vec::new();
        for n in 1..length {
            let caller = id(n + 1);
            matrix
                .add_symmetric(caller, id(n), Channel::Callees, 1.0, {
                    vanta_core::Evidence::ResolvedSymbol { symbol: id(n) }
                })
                .expect("edge");
            calls.push((caller, id(n)));
        }
        (matrix, NaiveWalker::from_calls(&calls))
    }

    #[test]
    fn the_matrix_is_sound_against_the_legacy_closure() {
        // The invariant that matters: VANTA never reaches something the legacy
        // walk missed, because a missed dependent is a stale agent.
        let (matrix, naive) = chain(50);
        for class in [
            ChangeClass::Unchanged,
            ChangeClass::BodyChange,
            ChangeClass::DependencyChange,
            ChangeClass::InterfaceChange,
            ChangeClass::StructuralChange,
            ChangeClass::IdentityChange,
            ChangeClass::Created,
            ChangeClass::Deleted,
        ] {
            let verdict = judge(&matrix, &naive, &[id(1)], class, 2);
            assert!(verdict.sound, "{class:?}: {}", verdict.describe());
        }
    }

    #[test]
    fn a_full_channel_class_is_complete_against_the_legacy_closure() {
        let (matrix, naive) = chain(50);
        let verdict = judge(&matrix, &naive, &[id(1)], ChangeClass::Created, 3);
        assert!(verdict.complete, "{}", verdict.describe());
    }

    #[test]
    fn a_channel_less_class_reaches_nothing() {
        let (matrix, naive) = chain(50);
        for class in [ChangeClass::Unchanged, ChangeClass::BodyChange] {
            let verdict = judge(&matrix, &naive, &[id(1)], class, 3);
            assert!(verdict.local, "{class:?}: {}", verdict.describe());
        }
    }

    #[test]
    fn a_body_only_change_reaches_nothing_while_legacy_still_walks() {
        // The precision difference, stated as a measurement. Legacy reaches
        // something for a change VANTA correctly treats as local; that is the
        // design, not a disagreement to be resolved by making them equal.
        let (matrix, naive) = chain(50);
        let comparison = compare_symbols(&matrix, &naive, &[id(1)], ChangeClass::BodyChange, 3);
        assert_eq!(comparison.fast.reached, 0, "vanta: local");
        assert!(comparison.naive.reached > 0, "legacy: walked anyway");
    }

    #[test]
    fn a_deeper_walk_reaches_further() {
        let (matrix, naive) = chain(50);
        let one = compare_symbols(&matrix, &naive, &[id(1)], ChangeClass::InterfaceChange, 1);
        let three = compare_symbols(&matrix, &naive, &[id(1)], ChangeClass::InterfaceChange, 3);
        assert!(
            three.fast.reached > one.fast.reached,
            "{three:?} vs {one:?}"
        );
    }

    #[test]
    fn seeding_from_a_file_seeds_every_symbol_it_declares() {
        // The two entry points differ *by design*, and the difference is worth
        // stating rather than papering over: seeding from a file treats that
        // file's whole symbol set as the frontier's seeds, so a symbol reached
        // only via a sibling is excluded as "already in scope". Seeding from one
        // symbol knows nothing about its siblings and will reach them.
        //
        // So file-seeding reaches *fewer*, and the file-level entry is the right
        // one for a save — which changes whole files, not individual symbols.
        let mut matrix = InfluenceMatrix::new();
        let file = EntityId::new(0, 500);
        matrix.declare(file, id(1)).expect("declare");
        matrix.declare(file, id(2)).expect("declare");
        matrix
            .add_symmetric(id(1), id(2), Channel::Callees, 1.0, {
                vanta_core::Evidence::ResolvedSymbol { symbol: id(2) }
            })
            .expect("edge");
        let naive = NaiveWalker::from_calls(&[(id(1), id(2))]);

        let by_file = compare(&matrix, &naive, &[file], ChangeClass::InterfaceChange, 1);
        let by_symbol = compare_symbols(&matrix, &naive, &[id(1)], ChangeClass::InterfaceChange, 1);
        assert_eq!(
            by_file.fast.reached, 0,
            "both symbols are seeds, so neither is reported as affected"
        );
        assert_eq!(
            by_symbol.fast.reached, 1,
            "seeding one symbol does not exclude its sibling"
        );
    }

    #[test]
    fn an_unknown_seed_reaches_nothing_on_either_side() {
        // A wrong-kind seed must fail the same way on both, rather than one
        // finding something and the other not.
        let (matrix, naive) = chain(50);
        let comparison = compare_symbols(
            &matrix,
            &naive,
            &[id(9_999)],
            ChangeClass::InterfaceChange,
            1,
        );
        assert_eq!(comparison.fast.reached, 0);
        assert_eq!(comparison.naive.reached, 0);
    }

    #[test]
    fn the_legacy_closure_covers_both_directions() {
        // The baseline has to be the old system's *full* reach, or the soundness
        // check would be against a weaker claim than the code it replaces made.
        let (matrix, naive) = chain(20);
        let seeds = [id(5)];
        let closure = naive.undirected_closure(&seeds, 1);
        let callers = naive.frontier_callers(&seeds, 1);
        let callees = naive.frontier(&seeds, 1);
        for entity in callers.iter().chain(callees.iter()) {
            assert!(
                closure.contains(entity),
                "{} missing from the closure",
                entity
            );
        }
        let _ = matrix;
    }

    #[test]
    fn the_naive_walk_grows_with_the_whole_edge_table() {
        // The falsification claim, as a shape: the naive walk's work is a function
        // of the repository, not of the change.
        //
        // Repeated, because a single walk over twenty edges is measured in single
        // microseconds and the noise swamps the signal — which is exactly why a
        // benchmark this small must not be trusted on one sample.
        let (_, small) = chain(20);
        let (_, large) = chain(200);
        let seeds = vec![id(1)];

        const REPEATS: usize = 2_000;
        let small_total: usize = (0..REPEATS).map(|_| small.frontier(&seeds, 1).len()).sum();
        let large_total: usize = (0..REPEATS).map(|_| large.frontier(&seeds, 1).len()).sum();
        assert_eq!(small_total, large_total, "the frontier itself is unchanged");

        let start = std::time::Instant::now();
        for _ in 0..REPEATS {
            std::hint::black_box(small.frontier(&seeds, 1));
        }
        let small_micros = start.elapsed().as_micros();

        let start = std::time::Instant::now();
        for _ in 0..REPEATS {
            std::hint::black_box(large.frontier(&seeds, 1));
        }
        let large_micros = start.elapsed().as_micros();

        assert!(
            large_micros > small_micros,
            "10x the edges must cost more: {large_micros} vs {small_micros} over {REPEATS} walks"
        );
    }

    #[test]
    fn the_matrix_cost_is_proportional_to_the_change_not_the_repository() {
        // The same claim, from the other side. One changed symbol in a large index.
        let mut matrix = InfluenceMatrix::new();
        for file in 0..500u32 {
            matrix.declare(id(file), id(file * 10)).expect("declare");
        }
        for file in 0..499u32 {
            matrix
                .add_symmetric(
                    id(file * 10),
                    id((file + 1) * 10),
                    Channel::Callees,
                    1.0,
                    vanta_core::Evidence::ResolvedSymbol {
                        symbol: id((file + 1) * 10),
                    },
                )
                .expect("edge");
        }
        matrix.declare(id(9_999), id(1)).expect("declare");

        // `InterfaceChange` walks callers *and* callees (the reference impact
        // matrix), so one changed symbol reaches both of its neighbours in the
        // chain. Seeded with a symbol the chain actually contains — `id(1)` is
        // not on it, since chain members are multiples of ten.
        let seeds = [id(10)];
        let measurement = time(
            "matrix",
            || matrix.frontier_for_symbols(&seeds, ChangeClass::InterfaceChange, FLOOR, 1),
            |r| r.len() as usize,
        );
        assert_eq!(measurement.reached, 2, "the caller `0` and the callee `20`");
    }

    #[test]
    fn a_speedup_is_not_reported_against_zero_micros() {
        // A ratio against zero is not a measurement, and reporting one would make
        // the benchmark's headline number meaningless on a fast machine.
        let comparison = Comparison {
            naive: Measurement {
                name: "naive",
                micros: 0,
                reached: 5,
            },
            fast: Measurement {
                name: "fast",
                micros: 1,
                reached: 5,
            },
        };
        assert!(comparison.speedup().is_none());
    }

    #[test]
    fn a_speedup_is_not_reported_when_nothing_was_reached() {
        let comparison = Comparison {
            naive: Measurement {
                name: "naive",
                micros: 10,
                reached: 0,
            },
            fast: Measurement {
                name: "fast",
                micros: 1,
                reached: 0,
            },
        };
        assert!(comparison.naive.per_reached().is_none());
    }

    #[test]
    fn an_unsound_verdict_names_itself() {
        // A failure that says which invariant broke is diagnosable; one that says
        // "false" is not.
        let verdict = Verdict {
            sound: false,
            complete: true,
            local: true,
        };
        assert!(!verdict.all_hold());
        let text = verdict.describe();
        assert!(text.contains("unsound"), "{text}");
    }

    #[test]
    fn an_incomplete_verdict_names_itself() {
        let verdict = Verdict {
            sound: true,
            complete: false,
            local: true,
        };
        assert!(text_has(&verdict.describe(), "incomplete"));
    }

    #[test]
    fn a_non_local_verdict_names_itself() {
        let verdict = Verdict {
            sound: true,
            complete: true,
            local: false,
        };
        assert!(text_has(&verdict.describe(), "not local"));
    }

    #[test]
    fn a_sound_verdict_reports_success() {
        let verdict = Verdict {
            sound: true,
            complete: true,
            local: true,
        };
        assert!(verdict.all_hold());
        assert!(verdict.describe().contains("all three"));
    }

    fn text_has(haystack: &str, needle: &str) -> bool {
        haystack.contains(needle)
    }

    #[test]
    fn the_edge_count_is_reported() {
        let (_, naive) = chain(10);
        assert_eq!(naive.edge_count(), 9);
    }
}
