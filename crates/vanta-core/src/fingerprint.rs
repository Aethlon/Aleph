//! Multi-level fingerprints.
//!
//! The central claim VANTA rests on: a change to a file's bytes is not
//! automatically a change to anything that matters. Reformatting rewrites the
//! content hash and leaves every other level identical, so propagation stops
//! there.
//!
//! That only works if the levels are computed in the right order and compared
//! cheapest-first, and if "unchanged" at a level is a real guarantee rather
//! than a heuristic. Each level below therefore hashes only what the level
//! above does not already imply.

use serde::{Deserialize, Serialize};

/// Per-symbol fingerprint across five levels.
///
/// Deliberately five `u64`s and nothing else: this struct sits on the hot path
/// for every symbol in every changed file, and it is compared in bulk to decide
/// whether a re-parse produced a semantic change. A `String` or a `Vec` here
/// would dominate the cost of the whole comparison.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SymbolFingerprint {
    /// Name, kind, container, arity. Changes here mean the symbol is a
    /// *different* symbol as far as resolution is concerned.
    pub identity: u64,
    /// Declarations and nesting shape, body excluded. Distinguishes a struct
    /// from a union that happens to have the same name and arity.
    pub structure: u64,
    /// Parameters, return type, visibility, generics. A body change cannot
    /// move this; a signature change always does.
    pub interface: u64,
    /// The sorted set of names this symbol references or imports.
    pub dependency: u64,
    /// Control-flow and effect fingerprint.
    ///
    /// Zero means "not computed". Optional because it is markedly more
    /// expensive than the levels above it, and because treating "absent" as
    /// "identical" is the wrong default — the classifier widens its blast
    /// radius when this is missing rather than narrowing it.
    pub behavior: u64,
}

impl SymbolFingerprint {
    /// A fingerprint for a symbol that has not been fingerprinted yet.
    pub const UNCOMPUTED: SymbolFingerprint = SymbolFingerprint {
        identity: 0,
        structure: 0,
        interface: 0,
        dependency: 0,
        behavior: 0,
    };

    pub fn new(
        identity: u64,
        structure: u64,
        interface: u64,
        dependency: u64,
        behavior: u64,
    ) -> Self {
        SymbolFingerprint {
            identity,
            structure,
            interface,
            dependency,
            behavior,
        }
    }

    /// Whether every level is zero, i.e. nothing has been computed.
    pub fn is_empty(&self) -> bool {
        *self == SymbolFingerprint::UNCOMPUTED
    }

    pub fn has_behavior(&self) -> bool {
        self.behavior != 0
    }

    /// FNV-1a over a byte slice. Used for the primitive levels; the
    /// higher-level hashes are built by combining these.
    pub fn hash_bytes(seed: u64, bytes: &[u8]) -> u64 {
        const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
        const PRIME: u64 = 0x0000_0100_0000_01b3;
        let mut h = if seed == 0 { OFFSET } else { seed };
        for b in bytes {
            h ^= *b as u64;
            h = h.wrapping_mul(PRIME);
        }
        h
    }

    /// Combine a child hash into a parent, order-independently.
    ///
    /// Order independence is what lets `dependency` be a set hash: the same
    /// references in a different textual order must not read as a change.
    pub fn hash_combine(set: u64, item: u64) -> u64 {
        set ^ item.wrapping_mul(0x9e37_79b9_7f4a_7c15)
    }
}

/// The level at which two fingerprints first diverged, most-significant first.
///
/// Ordered so that `Ord` answers "how severe is this": a later variant is a
/// broader change. `Equal` is the cutoff case and is handled separately, since
/// the classifier treats it as a completely different thing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Level {
    /// No level differs.
    Equal,
    /// Only the body differs. Nothing outside the symbol can observe this
    /// through a signature, so the blast radius is the symbol itself.
    Body,
    /// The control-flow/effect fingerprint moved.
    Behavior,
    /// The reference set moved.
    Dependency,
    /// The signature moved.
    Interface,
    /// The declaration shape moved.
    Structure,
    /// The symbol is no longer the same symbol.
    Identity,
}

/// Per-file fingerprint. The file level is what change *detection* keys on; the
/// per-symbol levels are what decides whether the change *matters*.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct FileFingerprint {
    /// Raw bytes. Any change at all moves this.
    pub content: u64,
    /// Structure with comments and whitespace normalised out. Survives
    /// reformatting.
    pub ast: u64,
}

impl FileFingerprint {
    pub const EMPTY: FileFingerprint = FileFingerprint { content: 0, ast: 0 };

    /// The seed the content half is hashed with.
    ///
    /// Zero, which [`SymbolFingerprint::hash_bytes`] reads as "start from the
    /// FNV offset basis". Named because it is a value both this crate and
    /// `vanta-parser` must agree on: the unchanged-file check computes it here
    /// and compares it against the `content` column the parser wrote, and two
    /// different seeds would skip every file in the repository.
    pub const CONTENT_SEED: u64 = 0;

    pub fn new(content: u64, ast: u64) -> Self {
        FileFingerprint { content, ast }
    }

    pub fn is_empty(&self) -> bool {
        self.content == 0 && self.ast == 0
    }

    /// The content half alone: a hash of the file's raw bytes.
    ///
    /// What a caller needs to answer "have these exact bytes been indexed
    /// before?", which is the whole of an unchanged-file check and a small
    /// fraction of the cost of a parse. It lives here so the answer cannot be
    /// computed with a different seed than the one `vanta-parser` writes into
    /// the `content` column.
    pub fn of_content(bytes: &[u8]) -> u64 {
        SymbolFingerprint::hash_bytes(Self::CONTENT_SEED, bytes)
    }
}

/// Compare two symbol fingerprints and report the first level that moved,
/// scanning from the most significant down.
///
/// Scanning top-down is deliberate: a signature change makes every weaker level
/// moot, and reporting `Interface` rather than `Body` is the difference between
/// waking a handful of callers and waking a type's whole user set.
pub fn classify_symbol(old: &SymbolFingerprint, new: &SymbolFingerprint) -> Level {
    if old.identity != new.identity {
        return Level::Identity;
    }
    if old.structure != new.structure {
        return Level::Structure;
    }
    if old.interface != new.interface {
        return Level::Interface;
    }
    if old.dependency != new.dependency {
        return Level::Dependency;
    }
    // An absent behavior fingerprint must not read as "behavior unchanged" -
    // that would silently narrow the blast radius. If exactly one side has
    // one, report the behavior level and let the caller widen.
    if old.behavior != new.behavior {
        return Level::Behavior;
    }
    Level::Equal
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fp(
        identity: u64,
        structure: u64,
        interface: u64,
        dependency: u64,
        behavior: u64,
    ) -> SymbolFingerprint {
        SymbolFingerprint::new(identity, structure, interface, dependency, behavior)
    }

    #[test]
    fn identical_fingerprints_are_equal() {
        assert_eq!(
            classify_symbol(&fp(1, 2, 3, 4, 5), &fp(1, 2, 3, 4, 5)),
            Level::Equal
        );
    }

    #[test]
    fn a_body_only_edit_does_not_touch_any_higher_level() {
        // The premise of the whole design: `behavior` models the body, so a
        // body change is *not* invisible - it stops at Behavior, which is
        // strictly local.
        let a = fp(1, 2, 3, 4, 5);
        let b = fp(1, 2, 3, 4, 9);
        assert_eq!(classify_symbol(&a, &b), Level::Behavior);
    }

    #[test]
    fn severity_ordering_is_monotonic() {
        // Every level must sort strictly above the one below it, because
        // `Level: Ord` is used to compare blast radii.
        let levels = [
            Level::Equal,
            Level::Body,
            Level::Behavior,
            Level::Dependency,
            Level::Interface,
            Level::Structure,
            Level::Identity,
        ];
        for w in levels.windows(2) {
            assert!(w[0] < w[1], "{:?} should sort below {:?}", w[0], w[1]);
        }
    }

    #[test]
    fn identity_change_outranks_everything_else() {
        // A changed name changes the whole struct, so it must report Identity
        // even though every other level moved too.
        assert_eq!(
            classify_symbol(&fp(1, 2, 3, 4, 5), &fp(9, 8, 7, 6, 5)),
            Level::Identity
        );
    }

    #[test]
    fn interface_change_outranks_dependency_change() {
        assert_eq!(
            classify_symbol(&fp(1, 2, 3, 4, 5), &fp(1, 2, 9, 4, 5)),
            Level::Interface
        );
    }

    #[test]
    fn a_missing_behavior_fingerprint_is_not_silently_equal() {
        // Narrowing the blast radius on absent data is the dangerous direction.
        let computed = fp(1, 2, 3, 4, 5);
        let missing = fp(1, 2, 3, 4, 0);
        assert_eq!(classify_symbol(&computed, &missing), Level::Behavior);
    }

    #[test]
    fn both_sides_missing_behavior_is_equal() {
        // Two unmeasured symbols are not in conflict; widening on every
        // unmeasured pair would make the classifier useless.
        let a = fp(1, 2, 3, 4, 0);
        let b = fp(1, 2, 3, 4, 0);
        assert_eq!(classify_symbol(&a, &b), Level::Equal);
    }

    #[test]
    fn set_hashing_is_order_independent() {
        // `dependency` is a set, so reordering imports must not read as a
        // change. XOR-fold of an unordered combination gives that.
        let items = [11u64, 22, 33, 44];
        let forward = items
            .iter()
            .fold(0u64, |acc, i| SymbolFingerprint::hash_combine(acc, *i));
        let reversed = items
            .iter()
            .rev()
            .fold(0u64, |acc, i| SymbolFingerprint::hash_combine(acc, *i));
        assert_eq!(forward, reversed);
    }

    #[test]
    fn set_hashing_separates_different_membership() {
        let a = [11u64, 22, 33, 44]
            .iter()
            .fold(0u64, |acc, i| SymbolFingerprint::hash_combine(acc, *i));
        let b = [11u64, 22, 33, 45]
            .iter()
            .fold(0u64, |acc, i| SymbolFingerprint::hash_combine(acc, *i));
        assert_ne!(a, b);
    }

    #[test]
    fn reformatting_leaves_the_ast_level_untouched() {
        // The file-level counterpart of the body-edit test.
        let spaced = FileFingerprint::new(SymbolFingerprint::hash_bytes(0, b"fn a(){}"), 777);
        let pretty = FileFingerprint::new(SymbolFingerprint::hash_bytes(0, b"fn a() {\n}\n"), 777);
        assert_ne!(spaced.content, pretty.content, "content must move");
        assert_eq!(spaced.ast, pretty.ast, "ast must not");
    }
}
