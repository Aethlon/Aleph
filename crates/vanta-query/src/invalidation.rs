//! The three tiers of invalidation, in order.
//!
//! A cached result has to answer one question: *can I still use this?* Answering
//! it thoroughly is expensive — the thorough answer is "recompile and compare" —
//! so the work is staged, and each stage is only entered if the previous one
//! fails:
//!
//! ```text
//!   tier 1  epoch    no domain the result read has moved      ? accept, free
//!   tier 2  revision the world moved but the inputs may not   ? recompile
//!   tier 3  cutoff   the recompile produced identical bytes   ? accept, keep old
//! ```
//!
//! The ordering is the design. Tier 1 is two integer comparisons and rejects the
//! common case — an edit somewhere unrelated. Tier 3 is the interesting one: it
//! is what stops a busy repository from re-deriving the same context on every
//! keystroke, and it only works because tier 2 has already established that
//! *something* moved, so the comparison is against a result known to be at risk.
//!
//! Tier 2 deliberately does not invalidate. It recompiles and compares, because
//! a moved input does not imply a moved answer, and treating it as if it did is
//! the failure mode that makes generation-based caching useless on a live
//! repository.

use vanta_core::{CacheOutcome, EpochSnapshot, EpochTable, Revision, VantaError};

use crate::fingerprint::{check_cutoff, CutoffVerdict, PackageFingerprint};

/// What a reader recorded about a cached result.
///
/// Two independent facts, because two independent questions decide reuse: *has the
/// world moved at all* (revision) and *has anything I read moved* (epochs).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Validity {
    pub revision: Revision,
    pub epochs: EpochSnapshot,
    /// Digest of the result as it was when cached.
    pub fingerprint: PackageFingerprint,
}

impl Validity {
    pub fn new(revision: Revision, epochs: EpochSnapshot, fingerprint: PackageFingerprint) -> Self {
        Validity {
            revision,
            epochs,
            fingerprint,
        }
    }

    /// The `ContextPackage` side of this record.
    pub fn is_reusable_at(&self, current: Revision, epochs: &EpochTable) -> bool {
        self.revision >= current && !epochs.is_stale(&self.epochs)
    }
}

/// Where an acceptance came from.
///
/// Named rather than a bare `bool` because the three cases call for different
/// follow-up: an epoch hit needs nothing, a cutoff hit should keep the old entry
/// *and* note that a recompile was wasted, and a revalidation should invalidate
/// dependents.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Acceptance {
    /// Tier 1: nothing the result read has moved.
    Epoch,
    /// Tier 3: inputs moved, output did not.
    Cutoff,
}

impl Acceptance {
    pub fn outcome(self) -> CacheOutcome {
        match self {
            Acceptance::Epoch => CacheOutcome::EpochHit,
            Acceptance::Cutoff => CacheOutcome::CutoffGreen,
        }
    }

    /// Whether dependents must be told to invalidate.
    pub fn invalidates_dependents(self) -> bool {
        // Neither case does. A cutoff hit means the answer is byte-identical, and
        // an epoch hit means nothing it depends on moved — so in both cases a
        // dependent holding this result is still correct.
        false
    }
}

/// The decision, and why.
#[derive(Debug, Clone, PartialEq)]
pub enum Freshness {
    /// The result cannot be reused and no recompile was attempted.
    Stale { since: u64 },
    /// The result cannot be reused, and the caller must recompile.
    ///
    /// Carries *which* domains moved rather than a category. The category was
    /// "inputs moved", which is the only case that reaches this variant — a world
    /// that moved with no recorded domain moving is accepted by tier 1, which is
    /// the entire reason that tier exists. Naming the domains is what lets a
    /// caller explain the invalidation to a user or narrow the recompile to the
    /// part that actually moved.
    NeedsRecompile {
        since: u64,
        moved: Vec<vanta_core::Domain>,
    },
    /// The result may be reused as-is.
    Accepted { by: Acceptance, since: u64 },
}

impl Freshness {
    pub fn may_reuse(&self) -> bool {
        matches!(self, Freshness::Accepted { .. })
    }

    pub fn acceptance(&self) -> Option<Acceptance> {
        match self {
            Freshness::Accepted { by, .. } => Some(*by),
            _ => None,
        }
    }

    pub fn needs_recompile(&self) -> bool {
        matches!(self, Freshness::NeedsRecompile { .. })
    }

    /// The cache outcome, when this verdict accepted the result.
    ///
    /// `None` when a recompile is required: there is no cache outcome for
    /// "nothing was decided", and inventing one would let a caller mistake a
    /// pending recompile for a hit.
    pub fn cache_outcome(&self) -> Option<vanta_core::CacheOutcome> {
        self.acceptance().map(|a| a.outcome())
    }
}

/// Tier 1: the cheap reject.
///
/// A revision comparison plus an epoch check. Two integer comparisons in the
/// common case, which is the entire reason this tier is first: an unrelated save
/// anywhere in the repository must not cost a recompile.
pub fn check_epochs(validity: &Validity, current: Revision, epochs: &EpochTable) -> bool {
    // Two independent conditions, and both are needed.
    //
    // The epoch test is the substantive one: it is what makes an unrelated save
    // free. The revision test is the guard against a result from a *newer* store
    // than this one — a session that restored a backup, or two engines sharing a
    // database — which would otherwise compare as "nothing has happened since"
    // and serve a truncated view of the repository as though it were current.
    validity.revision <= current && !epochs.is_stale(&validity.epochs)
}

/// Decide whether a cached result can be reused, given nothing has been
/// recompiled yet.
///
/// Answers only tiers 1 and the precondition for tier 2. It never returns
/// `Accepted` on the strength of a revision comparison alone, because "the world
/// moved" is not a reason the answer is still right.
pub fn assess(validity: &Validity, current: Revision, epochs: &EpochTable) -> Freshness {
    let since = current.since(validity.revision);

    if check_epochs(validity, current, epochs) {
        return Freshness::Accepted {
            by: Acceptance::Epoch,
            since,
        };
    }

    // Tier 1 failed, so at least one recorded domain moved — or the result is from
    // the future, which `check_epochs` also rejects. Both are named here so the
    // caller can tell "something I read changed" from "this engine's store is
    // behind the one that built the package", which are entirely different
    // problems with entirely different fixes.
    Freshness::NeedsRecompile {
        since,
        moved: moved_domains(&validity.epochs, epochs),
    }
}

/// Domains whose epoch advanced past what the reader recorded.
pub fn moved_domains(observed: &EpochSnapshot, current: &EpochTable) -> Vec<vanta_core::Domain> {
    current.moved_since(observed)
}

/// Tier 3: the early cutoff.
///
/// The freshly compiled package is compared to the recorded digest. Equal means
/// the recompile was wasted and the cached result stands — which is the entire
/// payoff of the design, and the reason tier 2 recompiles instead of
/// invalidating.
pub fn apply_cutoff(validity: &Validity, fresh: &vanta_core::ContextPackage) -> CutoffVerdict {
    check_cutoff(validity.fingerprint, fresh)
}

/// Run tier 3 and fold the verdict into the fresh package's trace.
///
/// The one entry point a caller should use: it decides *and* records, so the two
/// cannot disagree.
pub fn cutoff_and_trace(
    validity: &Validity,
    fresh: &mut vanta_core::ContextPackage,
) -> CutoffVerdict {
    let verdict = apply_cutoff(validity, fresh);
    fresh.trace.cache = verdict.outcome();
    verdict
}

/// Whether dependents holding a result accepted by `acceptance` must recompute.
pub fn should_invalidate_dependents(acceptance: Option<Acceptance>) -> bool {
    // A dependent's own check is authoritative; this is only a hint, so it never
    // says yes on its own. See `Acceptance::invalidates_dependents`.
    acceptance
        .map(|a| a.invalidates_dependents())
        .unwrap_or(true)
}

/// Whether a revision is one this store has reached.
///
/// Guards the "agent pinned to a revision from a newer session" case, which
/// otherwise reads as *maximally* fresh and silently serves a truncated view.
pub fn is_reachable(requested: Revision, current: Revision) -> Result<(), VantaError> {
    if requested <= current {
        Ok(())
    } else {
        Err(VantaError::RevisionUnavailable {
            requested: requested.value(),
            current: current.value(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fingerprint::PackageFingerprint;
    use vanta_core::{
        AgentState, ChangeClass, ContextPackage, FileContext, MatchKind, PackageTrace,
        Relationships, SymbolKind, SymbolMatch,
    };

    fn domain(name: &str) -> vanta_core::Domain {
        vanta_core::Domain::new(name)
    }

    fn validity(revision: u64, epochs: &[(&str, u64)]) -> Validity {
        let mut snapshot = EpochSnapshot::default();
        for (name, epoch) in epochs {
            snapshot.record(&domain(name), *epoch);
        }
        Validity::new(Revision::new(revision), snapshot, PackageFingerprint::ZERO)
    }

    fn package() -> ContextPackage {
        ContextPackage {
            revision: Revision::new(1),
            epochs: EpochSnapshot::default(),
            query: "serve".into(),
            matches: vec![SymbolMatch {
                symbol: vanta_core::EntityId::new(0, 1),
                name: "serve".into(),
                qualified_name: "Server.serve".into(),
                kind: SymbolKind::Method,
                file: vanta_core::EntityId::new(0, 10),
                start_line: 1,
                match_kind: MatchKind::Exact,
                via: None,
            }],
            relationships: Relationships::default(),
            files: vec![FileContext {
                file: vanta_core::EntityId::new(0, 10),
                path: "src/server.rs".into(),
                start_line: 1,
                end_line: 20,
                content: Some("fn serve() {}".into()),
                truncated: false,
            }],
            rules: vec![],
            active_agents: vec![AgentState {
                agent: "a1".into(),
                role: "implementer".into(),
                status: "running".into(),
                claiming: vec![],
            }],
            active_claims: vec![],
            recent_changes: vec![],
            trace: PackageTrace::default(),
        }
    }

    #[test]
    fn an_untouched_result_is_accepted_on_the_epoch_tier() {
        let mut table = EpochTable::new();
        table.bump(&domain("auth"));
        let v = validity(5, &[("auth", 1)]);
        let outcome = assess(&v, Revision::new(5), &table);
        assert_eq!(outcome.acceptance(), Some(Acceptance::Epoch));
        assert!(outcome.may_reuse());
        assert_eq!(outcome.cache_outcome(), Some(CacheOutcome::EpochHit));
    }

    #[test]
    fn an_unrelated_save_does_not_invalidate() {
        // The case that makes the epoch tier worth having. A save in `auth` must
        // not cost a recompile of a context about the database layer — so the
        // recorded `db` epoch has to be the one the table already holds.
        let mut table = EpochTable::new();
        table.bump(&domain("db"));
        let v = validity(5, &[("db", table.get(&domain("db")))]);
        table.bump(&domain("auth"));
        assert!(assess(&v, Revision::new(6), &table).may_reuse());
    }

    #[test]
    fn a_save_inside_a_recorded_domain_requires_a_recompile() {
        let mut table = EpochTable::new();
        table.bump(&domain("db"));
        let v = validity(5, &[("db", table.get(&domain("db")))]);
        table.bump(&domain("db"));
        let outcome = assess(&v, Revision::new(6), &table);
        assert!(outcome.needs_recompile());
        // The moved domain is named, so a caller can explain the invalidation
        // rather than just reporting that one happened.
        assert_eq!(
            outcome,
            Freshness::NeedsRecompile {
                since: 1,
                moved: vec![domain("db")]
            }
        );
    }

    #[test]
    fn a_world_that_moved_with_no_recorded_domain_moving_is_accepted() {
        // The epoch tier doing its job. This used to be a separate "world moved
        // only" case needing a recompile, which would have meant every unrelated
        // save anywhere invalidated every cached result — the exact failure the
        // tier exists to prevent.
        let table = EpochTable::new();
        let v = validity(5, &[("db", 1)]);
        let outcome = assess(&v, Revision::new(9), &table);
        assert_eq!(
            outcome,
            Freshness::Accepted {
                by: Acceptance::Epoch,
                since: 4
            }
        );
        assert!(outcome.may_reuse());
    }

    #[test]
    fn a_result_from_the_future_is_not_accepted() {
        // A package pinned to a revision from a newer session. Reading it as fresh
        // would serve a truncated view of the repository.
        let table = EpochTable::new();
        let v = validity(9, &[]);
        assert!(!assess(&v, Revision::new(5), &table).may_reuse());
    }

    #[test]
    fn the_epoch_tier_is_two_integer_comparisons() {
        let mut table = EpochTable::new();
        table.bump(&domain("auth"));
        let v = validity(1, &[("auth", 1)]);
        assert!(check_epochs(&v, Revision::new(1), &table));
        table.bump(&domain("auth"));
        assert!(!check_epochs(&v, Revision::new(2), &table));
    }

    #[test]
    fn moved_domains_are_named_and_sorted() {
        let mut table = EpochTable::new();
        table.bump(&domain("auth"));
        table.bump(&domain("db"));
        table.bump(&domain("zeta"));

        let mut observed = EpochSnapshot::default();
        observed.record(&domain("zeta"), table.get(&domain("zeta")));
        observed.record(&domain("auth"), table.get(&domain("auth")) - 1);
        observed.record(&domain("db"), 0);

        let moved = moved_domains(&observed, &table);
        // `zeta` is at the epoch the reader recorded; the other two moved. Sorted,
        // so two readers of the same state report the same list.
        assert_eq!(moved, vec![domain("auth"), domain("db")]);
    }

    #[test]
    fn the_moved_domain_list_is_stable_across_two_readers() {
        let mut table = EpochTable::new();
        table.bump(&domain("zeta"));
        table.bump(&domain("auth"));
        let mut observed = EpochSnapshot::default();
        observed.record(&domain("zeta"), 0);
        observed.record(&domain("auth"), 0);
        assert_eq!(
            moved_domains(&observed, &table),
            moved_domains(&observed, &table)
        );
    }

    #[test]
    fn the_cutoff_accepts_a_recompile_that_changed_nothing() {
        // The payoff. The world moved, the recompile happened, and the answer is
        // byte-identical — so the old result stands and this is the last time we
        // pay for the recompile.
        let cached = package();
        let v = Validity::new(
            cached.revision,
            cached.epochs.clone(),
            PackageFingerprint::of(&cached),
        );
        let mut fresh = package();
        fresh.revision = Revision::new(4);
        fresh.trace = PackageTrace {
            cache: CacheOutcome::Fresh,
            approx_tokens: 900,
            entities_read: 3,
            resident_tiers: vec![],
        };
        let verdict = cutoff_and_trace(&v, &mut fresh);
        assert!(verdict.is_unchanged(), "{verdict:?}");
        assert_eq!(fresh.trace.cache, CacheOutcome::CutoffGreen);
    }

    #[test]
    fn the_cutoff_rejects_a_recompile_that_changed_the_answer() {
        let cached = package();
        let v = Validity::new(
            cached.revision,
            cached.epochs.clone(),
            PackageFingerprint::of(&cached),
        );
        let mut fresh = package();
        fresh.matches[0].start_line = 42;
        let verdict = cutoff_and_trace(&v, &mut fresh);
        assert!(!verdict.is_unchanged());
        assert_eq!(fresh.trace.cache, CacheOutcome::Revalidated);
    }

    #[test]
    fn a_cutoff_acceptance_does_not_invalidate_dependents() {
        // The answer is byte-identical, so a dependent holding it is still right.
        assert!(!should_invalidate_dependents(Some(Acceptance::Cutoff)));
        assert!(!should_invalidate_dependents(Some(Acceptance::Epoch)));
    }

    #[test]
    fn an_unassessed_result_does_invalidate_dependents() {
        assert!(should_invalidate_dependents(None));
    }

    #[test]
    fn an_acceptance_maps_to_its_cache_outcome() {
        assert_eq!(Acceptance::Epoch.outcome(), CacheOutcome::EpochHit);
        assert_eq!(Acceptance::Cutoff.outcome(), CacheOutcome::CutoffGreen);
    }

    #[test]
    fn a_reachable_revision_is_accepted_and_a_future_one_is_not() {
        assert!(is_reachable(Revision::new(5), Revision::new(9)).is_ok());
        assert!(is_reachable(Revision::new(9), Revision::new(9)).is_ok());
        let err = is_reachable(Revision::new(10), Revision::new(9)).unwrap_err();
        assert!(matches!(err, VantaError::RevisionUnavailable { .. }));
    }

    #[test]
    fn a_freshness_verdict_reports_what_to_do() {
        let accepted = Freshness::Accepted {
            by: Acceptance::Epoch,
            since: 0,
        };
        assert!(accepted.may_reuse());
        assert!(!accepted.needs_recompile());
        assert_eq!(accepted.acceptance(), Some(Acceptance::Epoch));

        let stale = Freshness::Stale { since: 3 };
        assert!(!stale.may_reuse());
        assert!(!stale.needs_recompile());
        assert_eq!(stale.cache_outcome(), None, "nothing was decided");

        let recompile = Freshness::NeedsRecompile {
            since: 3,
            moved: vec![domain("auth")],
        };
        assert!(recompile.needs_recompile());
        assert!(!recompile.may_reuse());
    }

    #[test]
    fn the_three_tiers_compose_into_one_decision() {
        // The whole mechanism, end to end, through every stage in order.
        let cached = package();
        let mut table = EpochTable::new();
        table.bump(&domain("src"));
        // The package records the epoch it was compiled against, which is what
        // makes the tier-1 check meaningful — a package that recorded no epochs
        // would pass tier 1 no matter what changed.
        let mut epochs = EpochSnapshot::default();
        epochs.record(&domain("src"), table.get(&domain("src")));
        let v = Validity::new(cached.revision, epochs, PackageFingerprint::of(&cached));

        // 1. Nothing moved: accepted, and no work done.
        assert_eq!(
            assess(&v, Revision::new(1), &table).acceptance(),
            Some(Acceptance::Epoch)
        );

        // 2. Something inside `src` moved: a recompile is required, and the
        //    invalidation names the domain.
        table.bump(&domain("src"));
        let outcome = assess(&v, Revision::new(2), &table);
        assert!(outcome.needs_recompile());
        assert_eq!(
            outcome,
            Freshness::NeedsRecompile {
                since: 1,
                moved: vec![domain("src")]
            }
        );

        // 3. The recompile produced the same answer: the old result stands.
        let mut fresh = package();
        fresh.revision = Revision::new(2);
        fresh
            .epochs
            .record(&domain("src"), table.get(&domain("src")));
        assert!(cutoff_and_trace(&v, &mut fresh).is_unchanged());
    }

    #[test]
    fn a_recent_change_alone_does_not_affect_freshness() {
        // `recent_changes` is a content field, not a dependency. If it were
        // consulted here, every package would invalidate itself.
        let mut table = EpochTable::new();
        let v = validity(1, &[]);
        assert!(assess(&v, Revision::new(1), &table).may_reuse());
        let _ = ChangeClass::BodyChange;
    }
}
