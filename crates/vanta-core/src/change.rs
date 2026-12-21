//! Change classes: the decision of how far a change propagates.

use serde::{Deserialize, Serialize};

use crate::channel::Channel;
use crate::fingerprint::Level;

/// What happened to a symbol, and therefore who has to be told.
///
/// A `Create` and a `Delete` are kept distinct from the severity ordering below
/// because they are not a point on a scale - they are index mutations, and they
/// invalidate in both directions.
/// Discriminants are persisted in `vanta_changes` and in snapshot files, so
/// they must never be reordered or reused. Append only.
///
/// The declaration order is *not* a severity scale - the ordering callers want is
/// [`ChangeClass::severity`], which is explicit. `Ord` is derived anyway because
/// a histogram keyed by class needs a total order to live in a `BTreeMap`, and the
/// declaration order is as good a total order as any for that use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum ChangeClass {
    /// A new symbol. Its own dependents are unknown until the edges are
    /// resolved, so this is an index delta plus a direct-dependent lookup.
    Created,
    /// A symbol went away. Same shape as `Created`, mirrored.
    Deleted,
    /// The symbol is no longer the same symbol. The name and kind indexes must
    /// be re-keyed and every reference re-resolved.
    IdentityChange,
    /// The declaration shape moved.
    StructuralChange,
    /// The signature moved. Everything that calls, type-uses or tests it is
    /// potentially wrong.
    InterfaceChange,
    /// The reference set moved. Its importers and dependents are affected, but
    /// its callers are not - the signature they bind to is unchanged.
    DependencyChange,
    /// Only the body moved, or only the behaviour fingerprint. Nothing outside
    /// the symbol can observe this through a signature.
    BodyChange,
    /// Re-parsed and nothing semantically moved. Propagation stops here. This
    /// is the common case for a reformat, and the reason the whole design
    /// exists.
    Unchanged,
}

impl ChangeClass {
    /// Whether this change requires the index to be rewritten.
    pub fn is_index_mutation(&self) -> bool {
        matches!(
            self,
            ChangeClass::Created | ChangeClass::Deleted | ChangeClass::IdentityChange
        )
    }

    /// Whether the symbol's own edges must be re-resolved.
    pub fn requires_edge_resolution(&self) -> bool {
        matches!(
            self,
            ChangeClass::Created
                | ChangeClass::Deleted
                | ChangeClass::IdentityChange
                | ChangeClass::StructuralChange
        )
    }

    /// Whether dependents must be woken.
    pub fn affects_dependents(&self) -> bool {
        !matches!(self, ChangeClass::Unchanged | ChangeClass::BodyChange)
    }

    /// The channels a change of this class expands along.
    ///
    /// This is the change-impact matrix, and it is transcribed from the VANTA
    /// reference rather than derived. The reference's table is:
    ///
    /// ```text
    ///               Body  Interface  Dependency  Identity  AST
    ///   Callers        -       v           v          v      v
    ///   Callees        -       v           v          v      -
    ///   Importers      -       v           v          v      v
    ///   TypeUsers      -       v           v          v      -
    ///   Tests          -       v           v          v      v
    ///   LocalContext   v       v           v          v      -
    /// ```
    ///
    /// Three things in it are worth stating, because each was a way to get this
    /// wrong:
    ///
    /// * **`Interface`, `Dependency` and `Identity` expand identically.** That
    ///   looks over-cautious and is not. Once a signature moves, or a reference
    ///   set changes, *nothing* about the symbol's relationship to the rest of
    ///   the repository can be assumed, so the honest expansion is the full set.
    ///   An earlier version of this code narrowed `DependencyChange` to importers
    ///   and dependents, on the reasoning that a body-unchanged symbol only
    ///   affects what names it. That reasoning is wrong: the symbol's *outgoing*
    ///   edges are unknown after the change too, so its callees must be
    ///   re-resolved, and narrowing here silently under-reports impact.
    /// * **`AST` (structural) is the narrow non-local case** — callers, importers
    ///   and tests, but not callees. A shape change cannot change what the symbol
    ///   calls, only how it is shaped.
    /// * **`Body` is local.** This is the load-bearing row: a reformat must reach
    ///   nothing, which is what makes a 1,200-symbol formatting pass free.
    ///
    /// `Dependents` is a VANTA extension, not a row in the reference: it is the
    /// channel-agnostic form of "what depends on this", and it is added wherever
    /// the reference marks `Callers`. Omitting it would under-approximate, and
    /// under-approximation is the direction that leaves a stale agent working.
    pub fn channels(&self) -> &'static [Channel] {
        match self {
            // Local. An empty slice is what makes a body-only batch cost nothing
            // beyond the comparison itself.
            ChangeClass::Unchanged | ChangeClass::BodyChange => &[],

            // The full relationship set, plus the VANTA `Dependents` extension.
            ChangeClass::DependencyChange
            | ChangeClass::InterfaceChange
            | ChangeClass::IdentityChange => &[
                Channel::Callers,
                Channel::Callees,
                Channel::Importers,
                Channel::TypeUsers,
                Channel::Tests,
                Channel::Dependents,
            ],

            // A shape change cannot change what the symbol calls.
            ChangeClass::StructuralChange => &[
                Channel::Callers,
                Channel::Importers,
                Channel::Tests,
                Channel::Dependents,
            ],

            // A symbol appearing or vanishing has no known dependents yet, so the
            // only safe expansion is the whole taxonomy.
            ChangeClass::Created | ChangeClass::Deleted => &Channel::ALL[..],
        }
    }

    /// Whether re-reading the changed symbols is required at all.
    pub fn needs_revalidation(&self) -> bool {
        !matches!(self, ChangeClass::Unchanged | ChangeClass::BodyChange)
    }

    /// Map a fingerprint-level divergence onto a change class.
    ///
    /// `behavior_available` says whether both sides actually had a behavior
    /// fingerprint computed. When they did not, a `Body` divergence is
    /// reported as `Dependency` instead: with no behaviour data there is no
    /// evidence the change is local, and the safe direction is to over-reach
    /// rather than to silently narrow the blast radius.
    pub fn from_level(level: Level, behavior_available: bool) -> ChangeClass {
        match level {
            Level::Equal => ChangeClass::Unchanged,
            Level::Body | Level::Behavior => {
                if behavior_available {
                    ChangeClass::BodyChange
                } else {
                    ChangeClass::DependencyChange
                }
            }
            Level::Dependency => ChangeClass::DependencyChange,
            Level::Interface => ChangeClass::InterfaceChange,
            Level::Structure => ChangeClass::StructuralChange,
            Level::Identity => ChangeClass::IdentityChange,
        }
    }

    /// How far this class reaches, 0 (nothing) to 6 (everything).
    ///
    /// Explicit rather than derived: the declaration order is a create-then-delete
    /// listing, not a severity scale, so `#[derive(Ord)]` would impose one by
    /// accident and every later reordering would silently change the meaning.
    /// A caller asking "what is the worst thing in this batch" wants this, not
    /// the variant order.
    pub const fn severity(self) -> u8 {
        match self {
            ChangeClass::Unchanged => 0,
            ChangeClass::BodyChange => 1,
            ChangeClass::DependencyChange => 2,
            ChangeClass::InterfaceChange => 3,
            ChangeClass::StructuralChange => 4,
            ChangeClass::IdentityChange => 5,
            ChangeClass::Created | ChangeClass::Deleted => 6,
        }
    }

    /// The more severe of two classes.
    pub fn max_severity(self, other: ChangeClass) -> ChangeClass {
        if other.severity() > self.severity() {
            other
        } else {
            self
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn severity_ordering_is_monotonic() {
        // Every class must sort strictly above the one below it, because
        // `ChangeClass::severity` is compared directly to size a batch.
        let classes = [
            ChangeClass::Unchanged,
            ChangeClass::BodyChange,
            ChangeClass::DependencyChange,
            ChangeClass::InterfaceChange,
            ChangeClass::StructuralChange,
            ChangeClass::IdentityChange,
            ChangeClass::Created,
        ];
        for w in classes.windows(2) {
            assert!(
                w[0].severity() < w[1].severity(),
                "{:?} should sort below {:?}",
                w[0],
                w[1]
            );
        }
    }

    #[test]
    fn the_impact_matrix_matches_the_vanta_reference_table() {
        // The reference table, transcribed. Written out as an explicit grid rather
        // than derived from `channels()`, because the point is to detect drift:
        // if `channels()` changes and this does not, the implementation has
        // diverged from the specification it claims to follow.
        //
        // `D` marks the VANTA-only `Dependents` extension, which accompanies the
        // reference's `Callers` row and is explained on `channels()`.
        const CALLERS: &[Channel] = &[Channel::Callers, Channel::Dependents];
        const WIDE: &[Channel] = &[
            Channel::Callers,
            Channel::Callees,
            Channel::Importers,
            Channel::TypeUsers,
            Channel::Tests,
            Channel::Dependents,
        ];
        const NARROW: &[Channel] = &[
            Channel::Callers,
            Channel::Importers,
            Channel::Tests,
            Channel::Dependents,
        ];

        // Body: local only.
        assert_eq!(ChangeClass::BodyChange.channels(), &[] as &[Channel]);
        // Interface, Dependency and Identity: the full relationship set.
        for class in [
            ChangeClass::InterfaceChange,
            ChangeClass::DependencyChange,
            ChangeClass::IdentityChange,
        ] {
            assert_eq!(class.channels(), WIDE, "{class:?}");
            // The reference's five rows must all be present.
            for channel in [
                Channel::Callers,
                Channel::Callees,
                Channel::Importers,
                Channel::TypeUsers,
                Channel::Tests,
            ] {
                assert!(
                    class.channels().contains(&channel),
                    "{class:?} is missing {}",
                    channel.as_str()
                );
            }
        }
        // AST / structural: callers, importers, tests. Not callees.
        assert_eq!(ChangeClass::StructuralChange.channels(), NARROW);
        assert!(!ChangeClass::StructuralChange
            .channels()
            .contains(&Channel::Callees));
        assert!(CALLERS
            .iter()
            .all(|c| ChangeClass::StructuralChange.channels().contains(c)));
    }

    #[test]
    fn every_class_the_reference_lists_expands_to_at_least_callers() {
        // One property that must hold for every non-local class: whatever moved,
        // the things that call it are in scope. A class that expanded without
        // `Callers` would leave every caller stale.
        for class in [
            ChangeClass::BodyChange,
            ChangeClass::Unchanged,
            ChangeClass::DependencyChange,
            ChangeClass::InterfaceChange,
            ChangeClass::StructuralChange,
            ChangeClass::IdentityChange,
            ChangeClass::Created,
            ChangeClass::Deleted,
        ] {
            let local = matches!(class, ChangeClass::BodyChange | ChangeClass::Unchanged);
            assert_eq!(
                class.channels().contains(&Channel::Callers),
                !local,
                "{class:?} should {} expand to callers",
                if local { "not" } else { "" }
            );
        }
    }

    #[test]
    fn a_creation_and_a_deletion_are_the_worst() {
        // Nothing is known about a symbol's dependents until its edges resolve,
        // so both reach every channel.
        assert_eq!(
            ChangeClass::Created.severity(),
            ChangeClass::Deleted.severity()
        );
        assert!(ChangeClass::Created.severity() > ChangeClass::IdentityChange.severity());
    }

    #[test]
    fn max_severity_picks_the_worse_of_two() {
        assert_eq!(
            ChangeClass::BodyChange.max_severity(ChangeClass::InterfaceChange),
            ChangeClass::InterfaceChange
        );
        assert_eq!(
            ChangeClass::InterfaceChange.max_severity(ChangeClass::BodyChange),
            ChangeClass::InterfaceChange
        );
        assert_eq!(
            ChangeClass::Unchanged.max_severity(ChangeClass::Unchanged),
            ChangeClass::Unchanged
        );
    }

    #[test]
    fn an_unchanged_change_touches_nothing() {
        // The property the ten-file example depends on: the bulk of a refactor
        // is body-only or no-op, and must cost nothing.
        assert!(ChangeClass::Unchanged.channels().is_empty());
        assert!(!ChangeClass::Unchanged.needs_revalidation());
        assert!(!ChangeClass::Unchanged.affects_dependents());
    }

    #[test]
    fn a_body_change_is_local() {
        assert!(ChangeClass::BodyChange.channels().is_empty());
        assert!(!ChangeClass::BodyChange.affects_dependents());
    }

    #[test]
    fn interface_dependency_and_identity_expand_to_the_same_set() {
        // The reference's least obvious property, and the one an earlier version of
        // this code got wrong. Once a signature moves or a reference set changes,
        // nothing about the symbol's relationship to the repository can be
        // assumed — including its outgoing edges. Narrowing here under-reports
        // impact, which is the one direction that leaves a stale agent.
        let interface = ChangeClass::InterfaceChange.channels();
        assert_eq!(ChangeClass::DependencyChange.channels(), interface);
        assert_eq!(ChangeClass::IdentityChange.channels(), interface);
    }

    #[test]
    fn create_and_delete_are_index_mutations() {
        assert!(ChangeClass::Created.is_index_mutation());
        assert!(ChangeClass::Deleted.is_index_mutation());
        assert!(ChangeClass::IdentityChange.is_index_mutation());
        assert!(!ChangeClass::InterfaceChange.is_index_mutation());
    }

    #[test]
    fn create_and_delete_reach_every_channel() {
        // A symbol appearing or vanishing has no known dependents yet, so the
        // only safe expansion is the whole taxonomy.
        for c in [ChangeClass::Created, ChangeClass::Deleted] {
            assert_eq!(c.channels().len(), Channel::ALL.len(), "{:?}", c);
            assert!(c.requires_edge_resolution());
        }
    }

    #[test]
    fn absent_behavior_data_widens_rather_than_narrows() {
        // With no behaviour fingerprint, a `Body` divergence carries no
        // evidence that the change is local, so it must not be reported as one.
        assert_eq!(
            ChangeClass::from_level(Level::Body, true),
            ChangeClass::BodyChange
        );
        assert_eq!(
            ChangeClass::from_level(Level::Body, false),
            ChangeClass::DependencyChange
        );
    }

    #[test]
    fn level_maps_one_to_one_when_behavior_is_available() {
        assert_eq!(
            ChangeClass::from_level(Level::Equal, true),
            ChangeClass::Unchanged
        );
        assert_eq!(
            ChangeClass::from_level(Level::Identity, true),
            ChangeClass::IdentityChange
        );
        assert_eq!(
            ChangeClass::from_level(Level::Structure, true),
            ChangeClass::StructuralChange
        );
        assert_eq!(
            ChangeClass::from_level(Level::Interface, true),
            ChangeClass::InterfaceChange
        );
        assert_eq!(
            ChangeClass::from_level(Level::Dependency, true),
            ChangeClass::DependencyChange
        );
        assert_eq!(
            ChangeClass::from_level(Level::Behavior, true),
            ChangeClass::BodyChange
        );
    }

    #[test]
    fn a_half_measured_behavior_pair_widens() {
        // `Level::Behavior` with only one side measured is the same situation as
        // `Level::Body` with neither measured: there is no evidence the change is
        // local, so it must not be reported as a body change.
        assert_eq!(
            ChangeClass::from_level(Level::Behavior, false),
            ChangeClass::DependencyChange
        );
        assert_eq!(
            ChangeClass::from_level(Level::Body, false),
            ChangeClass::DependencyChange
        );
    }
}
