//! The typed influence channels.
//!
//! Relationships are not one undifferentiated edge set. Knowing *which kind*
//! of relationship a symbol participates in is what lets a change to one
//! function body avoid waking the other 30,000 symbols, so the channel is part
//! of the edge rather than an attribute looked up later.

use serde::{Deserialize, Serialize};

/// One relationship class, stored as a stable ordinal.
///
/// The discriminants are persisted in `vanta_channels` and in snapshot files,
/// so they must never be reordered or reused. Append only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum Channel {
    /// Symbols whose body calls this one.
    Callers = 0,
    /// Symbols this one calls.
    Callees = 1,
    /// Symbols that reference this one in a type position.
    TypeUsers = 2,
    /// Files that import the defining file.
    Importers = 3,
    /// Symbols this one depends on.
    Dependencies = 4,
    /// Symbols that depend on this one.
    Dependents = 5,
    /// Tests that exercise this one.
    Tests = 6,
}

pub const CHANNEL_COUNT: usize = 7;

impl Channel {
    pub const ALL: [Channel; CHANNEL_COUNT] = [
        Channel::Callers,
        Channel::Callees,
        Channel::TypeUsers,
        Channel::Importers,
        Channel::Dependencies,
        Channel::Dependents,
        Channel::Tests,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Channel::Callers => "callers",
            Channel::Callees => "callees",
            Channel::TypeUsers => "type_users",
            Channel::Importers => "importers",
            Channel::Dependencies => "dependencies",
            Channel::Dependents => "dependents",
            Channel::Tests => "tests",
        }
    }

    /// Parse the persisted spelling. `None` for an unknown name, so a store
    /// written by a future version is rejected rather than silently mapped onto
    /// the wrong channel.
    pub fn parse(s: &str) -> Option<Channel> {
        Channel::ALL.into_iter().find(|c| c.as_str() == s)
    }

    pub const fn index(self) -> usize {
        self as usize
    }

    /// Whether an edge on this channel propagates *backwards* — i.e. points
    /// from the changed symbol toward whatever is affected by it.
    ///
    /// `Callers` is the inverted one: an edge records caller ? callee, so
    /// walking it forwards reaches what the callee uses, and what is *affected*
    /// by the callee is its callers, one hop back.
    pub const fn propagates_reverse(self) -> bool {
        matches!(
            self,
            Channel::Callers | Channel::TypeUsers | Channel::Importers | Channel::Tests
        )
    }

    /// The channel that traverses the same relationship the other way.
    pub const fn inverse(self) -> Channel {
        match self {
            Channel::Callers => Channel::Callees,
            Channel::Callees => Channel::Callers,
            // Type usage is a property of the *using* symbol, not a pairing, so
            // it is its own inverse.
            Channel::TypeUsers => Channel::TypeUsers,
            Channel::Importers => Channel::Importers,
            Channel::Dependencies => Channel::Dependents,
            Channel::Dependents => Channel::Dependencies,
            Channel::Tests => Channel::Tests,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordinals_are_unique_and_match_the_persisted_order() {
        let mut seen = [false; CHANNEL_COUNT];
        for (i, c) in Channel::ALL.into_iter().enumerate() {
            assert_eq!(c as u8 as usize, i, "{} must keep its ordinal", c.as_str());
            assert!(!seen[i], "duplicate ordinal for {}", c.as_str());
            seen[i] = true;
        }
    }

    #[test]
    fn names_round_trip() {
        for c in Channel::ALL {
            assert_eq!(Channel::parse(c.as_str()), Some(c));
        }
        assert_eq!(Channel::parse("nonsense"), None);
    }

    #[test]
    fn inverse_is_an_involution() {
        for c in Channel::ALL {
            assert_eq!(c.inverse().inverse(), c, "{}", c.as_str());
        }
    }

    #[test]
    fn inverse_pairs_the_expected_ways() {
        assert_eq!(Channel::Callers.inverse(), Channel::Callees);
        assert_eq!(Channel::Dependencies.inverse(), Channel::Dependents);
        // Usage and import are set-like: there is no paired forward channel.
        assert_eq!(Channel::TypeUsers.inverse(), Channel::TypeUsers);
        assert_eq!(Channel::Importers.inverse(), Channel::Importers);
    }

    #[test]
    fn only_inverted_channels_propagate_backwards() {
        assert!(Channel::Callers.propagates_reverse());
        assert!(Channel::TypeUsers.propagates_reverse());
        assert!(!Channel::Callees.propagates_reverse());
        assert!(!Channel::Dependents.propagates_reverse());
    }
}
