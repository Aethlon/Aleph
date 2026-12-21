//! Near-duplicate entity merging: MinHash signatures, Jaro-Winkler, and the
//! pass that uses them.
//!
//! ## What this is for
//!
//! An incremental engine re-reads things. A file is parsed twice across a branch
//! switch, a declaration is extracted from a header *and* a body, a vendored copy
//! of a package lands beside the original. Each of those produces two entity ids
//! for what the repository contains once. Left alone they are not a slow index —
//! they are two answers, and an agent that cites one and an agent that cites the
//! other disagree about the code while both are quoted confidently.
//!
//! Merging them is a *grouping* problem, and the entire design of this module
//! follows from one fact about the similarity function: [`jaro_winkler`] is not a
//! metric.
//!
//! ## The fact that shapes everything else
//!
//! Write `a ~ b` for "Jaro-Winkler at or above the threshold". `~` is symmetric
//! and reflexive, and it is **not** transitive: there are names with `a ~ b` and
//! `b ~ c` and `a ? c`. `jaro_is_not_a_metric` exhibits exactly that triple,
//! because it is the case that makes the alternative wrong.
//!
//! So the tempting implementation — compare every entity to every other, keep the
//! pairs that clear the threshold, close transitively — has to be written
//! deliberately, and the greedy version of it gets *wrong* rather than merely
//! slow. "Merge into the first thing that matched" is order-dependent: `a` merges
//! into `b`, then `c` is compared only against the merged `b`, and which of the
//! three survives depends on the order the entities were supplied in. See
//! `a_transitive_chain_collapses_even_when_the_ends_dissimilar`.
//!
//! Hence union-find, and hence a representative rule that does not depend on
//! merge order at all: **the lowest id in the cluster wins**, decided after the
//! fact rather than during the walk.
//!
//! ## Why the input is names, and where they come from
//!
//! Jaro-Winkler and MinHash are defined over strings. An entity in VANTA is a
//! `u64` and nothing else, so the name has to be handed in.
//!
//! Where it comes from matters, and one thing in this crate is worth correcting
//! up front: [`crate::direct::NameHit`] — what [`crate::direct::DirectIndex::hit`]
//! returns — carries `symbol`, `file` and `kind`. It does **not** carry a name,
//! bare or qualified, and `DirectIndex` has no id ? name reverse map. So
//! `DirectIndex` cannot feed this pass directly; the names live on
//! [`vanta_core::SymbolEntity`] (`name`, `qualified_name`), which is what
//! [`symbol_candidates`] reads.
//!
//! Which of the two names matters, and the answer is not "whichever is longer":
//!
//! * A **qualified** name (`Server.serve`) is a resolution key and is
//!   distinguishing by construction. Two entities holding the same one are almost
//!   certainly the same declaration extracted twice.
//! * A **bare** name (`serve`) is not. `serve`, `get`, `new` and `run` appear
//!   hundreds of times in one repository, and a fuzzy similarity between two of
//!   them is a statement about English, not about the code. Merging them would
//!   delete most of the index.
//!
//! [`symbol_candidates`] therefore reads `qualified_name`. Passing bare names is
//! possible and is a caller error; the length floor below catches most of it
//! (`get`, `main`, `new` are all under five characters) but it is a filter, not a
//! guarantee, and [`DedupCandidate::name`] says so.
//!
//! ## Why both similarities are required
//!
//! Either alone is wrong in a way the other fixes:
//!
//! * Jaro-Winkler alone reads characters. `handler1` and `handler2` are one
//!   character apart and are not the same symbol — they are a version skew, and
//!   merging them repoints every edge that named `handler` at the wrong revision.
//!   Caught by [`numbers_differ`].
//! * MinHash alone is blind to word order and to boundaries, so it merges anything
//!   that shares characters and cannot tell `parseToken` from `TokenParse`.
//!   Jaro-Winkler's prefix term can, and the shingle set cannot.
//!
//! The pair is not a compromise: each is a *guard* against the other's failure
//! mode, and both must clear their bar. That is why the pass takes one threshold
//! from the caller and keeps the rest in [`DedupConfig`], rather than exposing
//! every knob at once.
//!
//! ## Why there is no LSH banding here
//!
//! MinHash exists so a large collection of sets can be compared sub-quadratically
//! — *at the cost of probabilistic recall*. That cost is not payable here.
//! Deduplication feeds an index, so a merge is durable; the failure banding
//! introduces is a pair that should have merged and did not, which is invisible at
//! the call site because the pass reports a partition, not a set of candidates.
//!
//! So the pass is a plain all-pairs comparison and the quadratic is bounded by
//! *the caller's candidate set*, which for an incremental engine is a batch and
//! its neighbourhood — not the repository. The gates run cheapest-first, and the
//! one doing the real pruning is [`length_ratio_floor`], which is a *provable*
//! consequence of the threshold rather than a tuned heuristic:
//! `length_ratio_rejects_nothing_jaro_winkler_would_have_merged` is that claim as a
//! test, checked against a corpus instead of trusted from the algebra.
//!
//! ## Determinism
//!
//! No `rand`, and no `HashMap` iteration anywhere a decision depends on it.
//! Signatures come from a fixed permutation family (`splitmix64(p + 1)` seeded over
//! FNV-1a shingle hashes); candidate order is a sort by `(id, name, kind)`;
//! union-find roots are the lowest member. Same input, same partition, always —
//! `the_result_does_not_depend_on_the_order_candidates_are_supplied_in` and
//! `running_the_pass_twice_changes_nothing` are the two halves of that.

use std::collections::{BTreeMap, BTreeSet};

use vanta_core::{EntityId, EntityKind, SymbolEntity};

// ---------------------------------------------------------------------------
// Tuning
// ---------------------------------------------------------------------------

/// Signature width. 128 permutations give a Jaccard estimate with a standard
/// error near 0.04, far tighter than the gap between any two candidate pairs
/// that reach the estimate.
pub const DEFAULT_PERMUTATIONS: usize = 128;

/// Default Jaro-Winkler floor for a merge.
pub const DEFAULT_JARO_WINKLER: f64 = 0.92;

/// Default MinHash floor, applied on top of a Jaro-Winkler match.
pub const DEFAULT_MINHASH: f64 = 0.5;

/// Default Shannon-entropy floor, in bits per character.
///
/// Recalibrated, and much lower than the reference's 2.5, because entropy
/// measures *repetition* and the names this crate actually sees are repetitive:
/// `serverserve` scores 1.92 and `parsetoken2` scores 3.59, so a prose-derived
/// 2.5 rejects the former and admits almost nothing useful. What the floor is
/// really for is pathological repetition — `abababab`, `aaaa` — and 1.5 catches
/// that without touching a real qualified name. Pair it with
/// [`DEFAULT_MIN_NAME_CHARS`], which does the other half of the job: a name has to
/// be long enough to be evidence in the first place.
pub const DEFAULT_MIN_ENTROPY: f64 = 1.5;

/// Default minimum characters in the shorter of two names.
///
/// The reference had only the entropy floor, which is the wrong instrument for
/// short names: `get` scores 1.58 and `main` scores 2.0, both comfortably over a
/// recalibrated 1.5, and both are names whose similarity to anything means
/// nothing. Length is the direct statement of the actual requirement — `get`,
/// `new`, `run` and `main` are all under five characters, and `Server.serve` is
/// not.
pub const DEFAULT_MIN_NAME_CHARS: usize = 5;

/// Longest common prefix that earns a Winkler boost.
///
/// Bounded because an unbounded boost makes the function worse, not better: any
/// two names sharing a long head would be pulled toward 1.0 however different
/// their tails are, which is precisely the conflation the prefix-extension guard
/// exists to catch.
pub const MAX_PREFIX: usize = 4;

/// Winkler's per-character prefix weight.
pub const PREFIX_SCALE: f64 = 0.1;

/// Characters per shingle.
///
/// Three is the smallest width at which character shingles stop being dominated by
/// "this is a word" and start being sensitive to which word. Two was tried; it made
/// `parse` and `pearse` too close.
const SHINGLE_SIZE: usize = 3;

/// Padded around a name so a short one still gets a position-sensitive signature.
///
/// A sentry character rather than the reference's `if len < 3 { hash the whole
/// string }` special case: that special case made a one- and a two-character name
/// each a *single* shingle, so `ab` and `cd` compared as one arbitrary hash against
/// another, and `parse` shared nothing at all with `parses`.
const BOUNDARY: char = '\u{0}';

const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

/// SplitMix64's finalizer, used as the fixed-seed mixer.
///
/// Chosen over SipHash-with-a-key and xxHash because it is a dozen lines of
/// arithmetic and needs no key material. Determinism here comes from the *seed
/// family* being fixed, not from a secret, so there is nothing a wrong hasher
/// state could silently corrupt.
fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

/// FNV-1a over a window of characters, avalanched through SplitMix64.
///
/// Characters rather than bytes, so a non-ASCII identifier contributes its whole
/// code point. FNV is not the bottleneck here — the Jaro-Winkler pass is — and one
/// mixing step suffices because the avalanche is applied at the end.
fn hash_window(window: &[char]) -> u64 {
    let mut h = FNV_OFFSET;
    for &c in window {
        h ^= c as u64;
        h = h.wrapping_mul(FNV_PRIME);
    }
    splitmix64(h)
}

// ---------------------------------------------------------------------------
// Normalisation
// ---------------------------------------------------------------------------

/// Canonical form of a name for comparison.
///
/// Lowercases, and maps every run of non-alphanumeric characters to a single
/// space, so `Server.Serve`, `server_serve` and `server serve` all become
/// `server serve`.
///
/// The lowercase is Unicode, not ASCII. The reference used `to_ascii_lowercase`,
/// which silently left `ÄRZTE` alone while claiming to lowercase — so the fold
/// depended on the script of the identifier. One line of correctness, and the
/// crate reads six grammars.
pub fn normalize(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut pending_space = false;
    for c in name.chars() {
        if c.is_alphanumeric() {
            if pending_space && !out.is_empty() {
                out.push(' ');
            }
            pending_space = false;
            for lower in c.to_lowercase() {
                out.push(lower);
            }
        } else {
            pending_space = true;
        }
    }
    out
}

/// Character shingles of a name, as a set of 64-bit hashes.
///
/// The name is [`normalize`]d first, so whitespace and case are gone: a
/// snake_case, a camelCase and a space-separated spelling of one name produce the
/// *same* set. That is deliberate, and it is the division of labour with
/// [`jaro_winkler`] — the shingle set answers "do these two names contain the same
/// characters" and should have no opinion about a spelling convention. Word order
/// and boundaries are Jaro-Winkler's job, and it is the only part of this module
/// that reads them.
///
/// A **set**, not a sequence. The MinHash reduce is `min`, and a `min` over a
/// sequence is still order-independent — but a caller that handed the shingles
/// over in a different order must get the same signature, and that is only
/// visibly true if the type admits unordered input.
pub fn shingles(name: &str) -> BTreeSet<u64> {
    shingles_of_normalized(&normalize(name))
}

/// As [`shingles`], for a name the caller has already normalized.
///
/// The pass normalizes once per candidate rather than once per *pair*, and a pair
/// loop is where an unnoticed re-allocation becomes quadratic.
fn shingles_of_normalized(normalized: &str) -> BTreeSet<u64> {
    let chars: Vec<char> = normalized.chars().filter(|c| !c.is_whitespace()).collect();
    shingle_hashes(&chars).into_iter().collect()
}

fn shingle_hashes(chars: &[char]) -> Vec<u64> {
    let mut padded = Vec::with_capacity(chars.len() + 2);
    padded.push(BOUNDARY);
    padded.extend_from_slice(chars);
    padded.push(BOUNDARY);
    if padded.len() < SHINGLE_SIZE {
        // Only reachable if `SHINGLE_SIZE` grows past the padding; kept so a future
        // width change degrades to one hash rather than an empty signature.
        return vec![hash_window(&padded)];
    }
    padded.windows(SHINGLE_SIZE).map(hash_window).collect()
}

/// Shannon entropy of a name, in bits per character.
///
/// ASCII alphanumerics only, lowercased. A name with none reports `0.0` and is
/// therefore never merged — the safe direction, but it does mean a wholly
/// non-ASCII identifier is invisible to the fuzzy pass. Accepted because the crate
/// reads six grammars whose identifiers are ASCII in practice, and because the
/// Unicode-correct version costs a `HashMap` allocation per comparison on the hot
/// path for no measured benefit.
///
/// A generic-name filter, not a distinctiveness measure: see
/// [`DEFAULT_MIN_ENTROPY`].
pub fn shannon_entropy(name: &str) -> f64 {
    let mut counts = [0usize; 128];
    let mut total = 0usize;
    for c in name.chars() {
        if !c.is_ascii_alphanumeric() {
            continue;
        }
        counts[c.to_ascii_lowercase() as usize] += 1;
        total += 1;
    }
    if total == 0 {
        return 0.0;
    }
    let n = total as f64;
    let mut h = 0.0;
    for &count in counts.iter() {
        if count > 0 {
            let p = count as f64 / n;
            h -= p * p.log2();
        }
    }
    h
}

// ---------------------------------------------------------------------------
// MinHash
// ---------------------------------------------------------------------------

/// A MinHash signature: one minimum per permutation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signature {
    values: Box<[u64]>,
}

impl Signature {
    /// Permutations in this signature.
    pub fn permutations(&self) -> usize {
        self.values.len()
    }

    /// Estimated Jaccard similarity against another signature of the same width.
    ///
    /// The fraction of positions where the two minimums coincide. That is the
    /// estimator. The reference port instead took a Jaccard over the two *sets of
    /// signature values*, which is a different quantity and not an estimate of
    /// anything: for two sets with Jaccard 0.5 it does not reliably return 0.5,
    /// and it returns 1.0 for sets with Jaccard 0.03 whose signatures happen to
    /// share two values.
    ///
    /// Widths that disagree compare as `0.0` rather than silently truncating. Two
    /// signatures of different widths are not comparable, and a caller that mixed
    /// them should not receive a number that looks like an answer.
    pub fn estimate(&self, other: &Signature) -> f64 {
        if self.values.len() != other.values.len() || self.values.is_empty() {
            return 0.0;
        }
        let agree = self
            .values
            .iter()
            .zip(other.values.iter())
            .filter(|(a, b)| a == b)
            .count();
        agree as f64 / self.values.len() as f64
    }
}

/// MinHash signature over a shingle collection.
///
/// Takes an iterator rather than a `BTreeSet` so that order-independence is
/// testable from outside the module: `signature(x.iter().copied())` and
/// `signature(x.iter().rev().copied())` must produce equal signatures, and that
/// cannot be asserted if the API forces one particular container.
///
/// `permutations == 0` means [`DEFAULT_PERMUTATIONS`]. A literal width of 0 is
/// almost certainly a bug at the call site, and returning an all-zero signature
/// would make every pair agree at every position — a silent, total false merge.
pub fn signature(shingles: impl IntoIterator<Item = u64>, permutations: usize) -> Signature {
    let permutations = if permutations == 0 {
        DEFAULT_PERMUTATIONS
    } else {
        permutations
    };
    // Deduped and ordered: the minimum is taken over a set, and taking it over a
    // sorted set is what makes the result independent of how the caller iterated.
    let shingles: BTreeSet<u64> = shingles.into_iter().collect();
    let values = (0..permutations)
        .map(|p| {
            let seed = splitmix64(p as u64 + 1);
            shingles
                .iter()
                .map(|s| splitmix64(s ^ seed))
                .min()
                .unwrap_or(0)
        })
        .collect::<Vec<u64>>();
    Signature {
        values: values.into_boxed_slice(),
    }
}

/// Signature of a name, at the default width.
pub fn signature_of(name: &str) -> Signature {
    signature(shingles(name), DEFAULT_PERMUTATIONS)
}

/// Exact Jaccard similarity of two shingle sets.
///
/// The ground truth [`Signature::estimate`] estimates. Exposed so the estimator
/// can be checked against it, which is
/// `the_estimate_tracks_exact_jaccard_on_small_sets`.
pub fn exact_jaccard(a: &BTreeSet<u64>, b: &BTreeSet<u64>) -> f64 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let intersection = a.intersection(b).count();
    let union = a.union(b).count();
    if union == 0 {
        0.0
    } else {
        intersection as f64 / union as f64
    }
}

// ---------------------------------------------------------------------------
// Jaro-Winkler
// ---------------------------------------------------------------------------

/// Jaro similarity. Exposed because the prefix term is meaningless without it.
pub fn jaro(a: &str, b: &str) -> f64 {
    // Equality first, before the empty check. Two empty strings are identical
    // strings, and the reference returned 0.0 for them while returning 1.0 for
    // every other identical pair — so `jw(x, x) == 1.0` held for all `x` except
    // `""`, which is not a defensible place for the identity to have a hole.
    if a == b {
        return 1.0;
    }
    let left: Vec<char> = a.chars().collect();
    let right: Vec<char> = b.chars().collect();
    if left.is_empty() || right.is_empty() {
        return 0.0;
    }
    // `max(len) / 2 - 1`, floored at zero. Written as a saturating subtraction
    // because `len == 1` makes the expression wrap.
    let window = (left.len().max(right.len()) / 2).saturating_sub(1);
    let mut left_matched = vec![false; left.len()];
    let mut right_matched = vec![false; right.len()];
    let mut matches = 0usize;
    for (i, &c) in left.iter().enumerate() {
        let lo = i.saturating_sub(window);
        let hi = (i + window + 1).min(right.len());
        for j in lo..hi {
            if !right_matched[j] && right[j] == c {
                left_matched[i] = true;
                right_matched[j] = true;
                matches += 1;
                break;
            }
        }
    }
    if matches == 0 {
        return 0.0;
    }
    // Transpositions: matched characters compared in order. Halved, because each
    // swapped pair is counted once from each side.
    let mut transpositions = 0usize;
    let mut cursor = 0usize;
    for i in 0..left.len() {
        if !left_matched[i] {
            continue;
        }
        // Safe without a bound: the two match vectors hold the same count and each
        // iteration consumes exactly one index from each.
        while !right_matched[cursor] {
            cursor += 1;
        }
        if left[i] != right[cursor] {
            transpositions += 1;
        }
        cursor += 1;
    }
    let m = matches as f64;
    let t = transpositions as f64 / 2.0;
    (m / left.len() as f64 + m / right.len() as f64 + (m - t) / m) / 3.0
}

/// Longest common prefix of two strings, unbounded.
pub fn common_prefix_len(a: &str, b: &str) -> usize {
    a.chars().zip(b.chars()).take_while(|(x, y)| x == y).count()
}

/// Jaro-Winkler similarity: Jaro, plus a bounded prefix bonus.
///
/// `1.0` for identical strings, `0.0` for strings with no character in common, and
/// strictly between otherwise.
///
/// The boost is applied unconditionally rather than only above a Jaro of 0.7, as
/// Winkler's paper describes. The two differ only for pairs whose common prefix is
/// long and whose Jaro is low, and there the boosted value is still dominated by
/// the low Jaro — the cap is what bounds it, and the cap is the part that matters.
/// What the threshold form would add is a discontinuity in the pass's own gate:
/// two pairs one edit apart could straddle 0.7 and be scored by two formulas.
///
/// The result cannot exceed `1.0`: with `p <= 4`, `j + p*s*(1-j) <= j + 0.4*(1-j) =
/// 0.4 + 0.6j < 1` for `j < 1`, and equals `1.0` at `j == 1`.
///
/// **Not a metric.** See `jaro_is_not_a_metric`, which is why the pass is a
/// clustering problem rather than a pairwise filter.
pub fn jaro_winkler(a: &str, b: &str) -> f64 {
    let j = jaro(a, b);
    let prefix = common_prefix_len(a, b).min(MAX_PREFIX) as f64;
    j + prefix * PREFIX_SCALE * (1.0 - j)
}

/// The tightest length ratio two names can have and still clear `threshold`.
///
/// A consequence of the formula, not a tuned constant, which is what makes it
/// usable as a *sound* pre-gate — a heuristic length filter would make the pass's
/// answer depend on how it pruned. The derivation, since soundness rests on it:
///
/// ```text
/// jw   = j + p*s*(1 - j),  p <= MAX_PREFIX = 4, s = 0.1
///      => jw <= j + 0.4*(1 - j)                      (maximised over p)
///      => jw >= t  =>  j >= (t - 0.4) / 0.6
///
/// jaro = (m/|a| + m/|b| + (m - trans)/m) / 3
///      <= (1 + m/max(|a|,|b|) + 1) / 3                (m <= min, so m/|a| <= 1)
///      => jaro >= t'  =>  min/max >= 3*t' - 2
/// ```
///
/// At the default threshold this returns `0.6`: names shorter than 60% of each
/// other cannot be merged whatever they contain. That is the gate doing most of
/// the pruning.
pub fn length_ratio_floor(threshold: f64) -> f64 {
    let lift = MAX_PREFIX as f64 * PREFIX_SCALE;
    let jaro_floor = ((threshold - lift) / (1.0 - lift)).clamp(0.0, 1.0);
    (3.0 * jaro_floor - 2.0).max(0.0)
}

// ---------------------------------------------------------------------------
// Merge guards
// ---------------------------------------------------------------------------

/// Whether one name strictly extends the other — `handler` against `handlerimpl`.
///
/// Blocks the merge, because a container and what it contains are different
/// symbols and the edit distance between them is one word.
///
/// The reference required the shorter name to be at least four characters, which
/// let `getter` / `getterx` through — and that pair has a Jaro-Winkler of 0.97. The
/// floor bought nothing: the relation is already false for two equal names, so no
/// case makes it fire spuriously on identicals. Dropped.
pub fn is_prefix_extension(a: &str, b: &str) -> bool {
    prefix_extension_normalized(&normalize(a), &normalize(b))
}

fn prefix_extension_normalized(a: &str, b: &str) -> bool {
    (a.len() < b.len() && b.starts_with(a)) || (a.len() > b.len() && a.starts_with(b))
}

/// Whether the two names carry different digit runs.
///
/// Blocks the merge, so `handler1` and `handler2` survive as two symbols.
///
/// Compared as sequences *including the empty one*. The reference required both
/// names to contain a digit and answered "same" otherwise, which left
/// `handler1` against `handler` unguarded — and that is the merge that matters
/// most, because the pair is a version skew and merging it repoints every edge
/// that named `handler` at the wrong revision.
pub fn numbers_differ(a: &str, b: &str) -> bool {
    numbers_differ_normalized(&normalize(a), &normalize(b))
}

fn numbers_differ_normalized(a: &str, b: &str) -> bool {
    digit_runs(a).into_iter().ne(digit_runs(b))
}

/// Contiguous runs of ASCII digits. Slices, not owned strings — and safe to slice
/// a `&str` at these offsets because a non-digit byte is never inside a multi-byte
/// character's encoding.
fn digit_runs(name: &str) -> Vec<&str> {
    let bytes = name.as_bytes();
    let mut runs = Vec::new();
    let mut start: Option<usize> = None;
    for (i, &b) in bytes.iter().enumerate() {
        if b.is_ascii_digit() {
            start.get_or_insert(i);
        } else if let Some(s) = start.take() {
            runs.push(&name[s..i]);
        }
    }
    if let Some(s) = start {
        runs.push(&name[s..]);
    }
    runs
}

// ---------------------------------------------------------------------------
// The pass
// ---------------------------------------------------------------------------

/// One entity offered for deduplication.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DedupCandidate<'a> {
    pub id: EntityId,
    /// Decides what may be merged with what. Two candidates of different kinds are
    /// never compared, so a `File` can never be absorbed into a `Symbol` however
    /// identical their names are.
    pub kind: EntityKind,
    /// The name to compare.
    ///
    /// The *qualified* name for a symbol, or a path for a file. Bare names are a
    /// caller error: see the module docs, and [`DEFAULT_MIN_NAME_CHARS`] for the
    /// filter that catches most of them.
    pub name: &'a str,
}

impl<'a> DedupCandidate<'a> {
    /// A candidate of an arbitrary kind.
    pub fn new(id: EntityId, kind: EntityKind, name: &'a str) -> Self {
        DedupCandidate { id, kind, name }
    }

    /// A symbol candidate.
    pub fn symbol(id: EntityId, name: &'a str) -> Self {
        DedupCandidate::new(id, EntityKind::Symbol, name)
    }

    /// A file candidate, named by its repository-relative path.
    pub fn file(id: EntityId, path: &'a str) -> Self {
        DedupCandidate::new(id, EntityKind::File, path)
    }
}

/// Candidates for a set of symbols, named by `qualified_name`.
///
/// The constructor that keeps the bare-name mistake from being easy to make, and
/// the reason this module reads [`SymbolEntity`] rather than
/// [`crate::direct::DirectIndex`]: the qualified name is on the entity, and
/// `DirectIndex::hit` does not carry it.
pub fn symbol_candidates(symbols: &[SymbolEntity]) -> Vec<DedupCandidate<'_>> {
    symbols
        .iter()
        .map(|s| DedupCandidate::symbol(s.id, &s.qualified_name))
        .collect()
}

/// Thresholds for a dedup pass.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DedupConfig {
    /// Jaro-Winkler floor for a merge.
    pub jaro_winkler: f64,
    /// MinHash floor, applied on top of a Jaro-Winkler match.
    pub minhash: f64,
    /// Shannon-entropy floor both names must clear.
    pub min_entropy: f64,
    /// Shortest shorter-name, in characters, that may merge at all.
    pub min_name_chars: usize,
    /// Signature width.
    pub permutations: usize,
}

impl DedupConfig {
    /// Every threshold at its default except the Jaro-Winkler floor.
    pub fn new(threshold: f64) -> Self {
        DedupConfig {
            jaro_winkler: threshold,
            ..DedupConfig::default()
        }
    }

    /// The smallest length ratio a pair may have and still be merged.
    pub fn length_floor(&self) -> f64 {
        length_ratio_floor(self.jaro_winkler)
    }
}

impl Default for DedupConfig {
    fn default() -> Self {
        DedupConfig {
            jaro_winkler: DEFAULT_JARO_WINKLER,
            minhash: DEFAULT_MINHASH,
            min_entropy: DEFAULT_MIN_ENTROPY,
            min_name_chars: DEFAULT_MIN_NAME_CHARS,
            permutations: DEFAULT_PERMUTATIONS,
        }
    }
}

/// One group of entities believed to be the same thing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DedupCluster {
    /// The surviving entity. Always the lowest id in `members`.
    pub representative: EntityId,
    /// Every member, in id order, representative first.
    pub members: Vec<EntityId>,
}

impl DedupCluster {
    /// Whether the cluster is a single entity, i.e. nothing was merged.
    pub fn is_singleton(&self) -> bool {
        self.members.len() == 1
    }
}

/// The outcome of a dedup pass: a partition, and the map to re-key edges with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DedupResult {
    clusters: Vec<DedupCluster>,
    representative_of: BTreeMap<EntityId, EntityId>,
    input_count: usize,
}

impl DedupResult {
    /// The partition, representatives in id order.
    ///
    /// Singletons included. A caller that passed `n` entities gets `n` rows back,
    /// because "nothing matched" and "the pass lost an entity" must not look the
    /// same.
    pub fn clusters(&self) -> &[DedupCluster] {
        &self.clusters
    }

    /// Whether there were no candidates at all.
    pub fn is_empty(&self) -> bool {
        self.clusters.is_empty()
    }

    /// The surviving id for `id`, or `None` if `id` was not a candidate.
    ///
    /// Total over the candidate set: an id that was not merged maps to itself, so
    /// this is also the safe call to make unconditionally while re-keying.
    pub fn representative_of(&self, id: EntityId) -> Option<EntityId> {
        self.representative_of.get(&id).copied()
    }

    /// Rewrite an id through the merge, leaving an unknown id alone.
    ///
    /// The right shape for edge re-keying, where a stale edge may name an entity
    /// that was never a candidate. Erroring there would force the caller to
    /// enumerate the exception set in order to do a bulk rewrite.
    pub fn rekey(&self, id: EntityId) -> EntityId {
        self.representative_of(id).unwrap_or(id)
    }

    /// Distinct ids offered. A repeated id is one entity, not two candidates.
    pub fn input_count(&self) -> usize {
        self.input_count
    }

    pub fn cluster_count(&self) -> usize {
        self.clusters.len()
    }

    /// How many ids were absorbed into a representative.
    pub fn merged_count(&self) -> usize {
        self.input_count - self.clusters.len()
    }

    /// The cluster `id` belongs to, if it was a candidate.
    ///
    /// A linear scan. A caller re-keying a large edge set wants
    /// [`DedupResult::representative_of`] per id and keeps its own map; this is
    /// for a human-facing summary.
    pub fn cluster_of(&self, id: EntityId) -> Option<&DedupCluster> {
        let representative = self.representative_of(id)?;
        self.clusters
            .iter()
            .find(|c| c.representative == representative)
    }
}

/// Cluster `candidates` by name, at the given Jaro-Winkler threshold.
///
/// This is the one knob a caller usually wants; [`dedup_with`] is the same pass
/// with the rest of the thresholds exposed.
pub fn dedup_by_name(candidates: &[DedupCandidate<'_>], threshold: f64) -> DedupResult {
    dedup_with(candidates, DedupConfig::new(threshold))
}

/// Cluster symbols named by their bare name.
///
/// Exactly [`dedup_by_name`] with every candidate marked [`EntityKind::Symbol`],
/// provided because `&[(EntityId, &str)]` is the convenient shape and because
/// reading it makes the bare-name hazard visible in the type. Prefer
/// [`symbol_candidates`] on [`SymbolEntity`]s.
pub fn dedup_symbols_by_name(items: &[(EntityId, &str)], threshold: f64) -> DedupResult {
    let candidates: Vec<DedupCandidate<'_>> = items
        .iter()
        .map(|(id, name)| DedupCandidate::symbol(*id, name))
        .collect();
    dedup_by_name(&candidates, threshold)
}

/// Cluster `candidates` under an explicit configuration.
///
/// The pass, in four steps:
///
/// 1. **Collapse repeated ids.** The same entity offered twice is one entity, not
///    a merge of two. Sorted by `(id, normalized name, kind)` first, so an id
///    offered under two spellings resolves to the same entry on every run.
/// 2. **Partition by kind.** Structural rather than a branch inside the pair loop,
///    so "a file is never merged with a symbol" is a property of the traversal and
///    not of a comparison someone might reorder.
/// 3. **Union every pair that clears every gate**, cheapest first: length ratio,
///    then the two lexical guards, then the two name-quality floors, then the
///    MinHash estimate, then Jaro-Winkler. All of them; the order is the *cost*
///    order and not the importance order, since a pair failing any one of them is
///    not merged whichever ran first.
/// 4. **Emit one cluster per set**, with the lowest id as representative.
pub fn dedup_with(candidates: &[DedupCandidate<'_>], config: DedupConfig) -> DedupResult {
    let entries = prepare(candidates, config);

    let mut sets = DisjointSets::new(entries.len());
    let length_floor = config.length_floor();

    // Step 2: one candidate list per kind. `EntityKind` is a small persisted enum,
    // so this is a handful of buckets and ordering them costs nothing.
    let mut by_kind: BTreeMap<u8, Vec<usize>> = BTreeMap::new();
    for (index, entry) in entries.iter().enumerate() {
        by_kind.entry(entry.kind as u8).or_default().push(index);
    }

    // Step 3.
    for group in by_kind.values() {
        for (offset, &i) in group.iter().enumerate() {
            for &j in &group[offset + 1..] {
                if should_merge(&entries[i], &entries[j], config, length_floor) {
                    sets.union(i, j);
                }
            }
        }
    }

    // Step 4. `members` is keyed by root and roots are the lowest member, so walking
    // the entries in index order yields members in id order and puts the
    // representative first without a per-cluster sort.
    let mut groups: BTreeMap<usize, Vec<EntityId>> = BTreeMap::new();
    for (index, entry) in entries.iter().enumerate() {
        groups.entry(sets.find(index)).or_default().push(entry.id);
    }

    let clusters: Vec<DedupCluster> = groups
        .into_iter()
        .map(|(root, members)| {
            // The root is the lowest index in its own set, and index order is id
            // order, so `members[0]` is the lowest id — which is the whole of the
            // representative rule.
            debug_assert_eq!(entries[root].id, members[0]);
            DedupCluster {
                representative: members[0],
                members,
            }
        })
        .collect();

    let mut representative_of = BTreeMap::new();
    for cluster in &clusters {
        for &member in &cluster.members {
            representative_of.insert(member, cluster.representative);
        }
    }

    DedupResult {
        clusters,
        representative_of,
        input_count: entries.len(),
    }
}

/// A candidate with everything the pair loop needs, computed once.
///
/// Field order is not the reason `normalized` comes before `signature`; the
/// reason is that the shingle set is derived from the normalized name and
/// normalizing twice would be a second allocation per candidate.
struct Entry {
    id: EntityId,
    kind: EntityKind,
    normalized: String,
    signature: Signature,
    entropy: f64,
    /// Character count of `normalized`, kept because the length ratio is the
    /// hottest gate and `chars().count()` is linear.
    len: usize,
}

/// One entry per distinct id, in id order.
fn prepare(candidates: &[DedupCandidate<'_>], config: DedupConfig) -> Vec<Entry> {
    // Normalize before sorting so the comparator does not allocate: a sort is
    // O(n log n) comparisons and a `String` per one is the difference between an
    // O(n log n) and an O(n²)-with-allocation pass.
    let mut staged: Vec<(EntityId, String, EntityKind)> = candidates
        .iter()
        .map(|c| (c.id, normalize(c.name), c.kind))
        .collect();
    staged.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| (a.2 as u8).cmp(&(b.2 as u8)))
    });

    let mut entries: Vec<Entry> = Vec::with_capacity(staged.len());
    for (id, normalized, kind) in staged {
        // A repeated id is the same entity. Collapsed here rather than unioned in
        // step 3, so `representative_of` cannot even be asked the question. Safe as
        // a check against the previous entry only because the list is id-sorted.
        if entries.last().map(|e: &Entry| e.id) == Some(id) {
            continue;
        }
        let signature = signature(
            shingles_of_normalized(&normalized).iter().copied(),
            config.permutations,
        );
        entries.push(Entry {
            id,
            kind,
            len: normalized.chars().count(),
            entropy: shannon_entropy(&normalized),
            signature,
            normalized,
        });
    }
    entries
}

/// Every gate a pair must clear, cheapest first.
fn should_merge(a: &Entry, b: &Entry, config: DedupConfig, length_floor: f64) -> bool {
    if a.id == b.id || a.kind != b.kind {
        return false;
    }
    // Lengths. Two integers, and this rejects most of the field.
    let longer = a.len.max(b.len);
    if longer == 0 {
        return false;
    }
    let shorter = a.len.min(b.len);
    if shorter < config.min_name_chars {
        return false;
    }
    if (shorter as f64) / (longer as f64) < length_floor {
        return false;
    }
    // The lexical guards. Both are O(len) with no allocation beyond the digit runs.
    if prefix_extension_normalized(&a.normalized, &b.normalized)
        || numbers_differ_normalized(&a.normalized, &b.normalized)
    {
        return false;
    }
    // Name quality, on the pair: a distinctive name next to a generic one still
    // does not merge, so both sides are checked.
    if a.entropy < config.min_entropy || b.entropy < config.min_entropy {
        return false;
    }
    // MinHash before Jaro-Winkler: 128 integer comparisons against a character
    // scan. Both are required, so the cheaper one rejects first.
    if a.signature.estimate(&b.signature) < config.minhash {
        return false;
    }
    jaro_winkler(&a.normalized, &b.normalized) >= config.jaro_winkler
}

/// Disjoint sets over indices, with the lowest index as every root.
///
/// Union by "smaller root becomes the parent" rather than by rank or size. That is
/// O(log n) amortised here because entries were sorted by id before the pairs were
/// generated, so the sets stay nearly flat — and it is the only union rule that
/// makes the representative *the lowest id* directly, instead of by a second pass
/// that has to search each set again.
struct DisjointSets {
    parent: Vec<usize>,
}

impl DisjointSets {
    fn new(len: usize) -> Self {
        DisjointSets {
            parent: (0..len).collect(),
        }
    }

    fn find(&mut self, index: usize) -> usize {
        let mut root = index;
        while self.parent[root] != root {
            root = self.parent[root];
        }
        let mut cursor = index;
        while self.parent[cursor] != cursor {
            let next = self.parent[cursor];
            self.parent[cursor] = root;
            cursor = next;
        }
        root
    }

    fn union(&mut self, a: usize, b: usize) {
        let (ra, rb) = (self.find(a), self.find(b));
        if ra == rb {
            return;
        }
        let (keep, drop) = if ra < rb { (ra, rb) } else { (rb, ra) };
        self.parent[drop] = keep;
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use vanta_core::SymbolKind;

    fn id(n: u32) -> EntityId {
        EntityId::new(0, n)
    }

    fn symbols<'a>(names: &[&'a str]) -> Vec<DedupCandidate<'a>> {
        names
            .iter()
            .enumerate()
            .map(|(i, name)| DedupCandidate::symbol(id(1 + i as u32), name))
            .collect()
    }

    fn cluster_of_run(names: &[&str]) -> DedupResult {
        dedup_by_name(&symbols(names), DEFAULT_JARO_WINKLER)
    }

    /// A spread: identical pairs, spelling-convention pairs, containment pairs,
    /// version skews, generic names, and unrelated names.
    const CORPUS: &[&str] = &[
        "",
        "a",
        "ab",
        "get",
        "gets",
        "getter",
        "getterx",
        "main",
        "login",
        "logins",
        "handler",
        "handler1",
        "handler2",
        "parsetoken2",
        "parse_token2",
        "parse_token3",
        "parseToken",
        "server_serve",
        "Server.Serve",
        "serverserve",
        "authenticationmanager",
        "authentication manager",
        "configurationloader",
        "configurationloaderimpl",
        "elephant",
        "kubernetes ingress controller",
    ];

    /// A five-link non-transitive chain, found by search rather than by hand.
    ///
    /// One base and four variants, each one character further from it than the
    /// last, all mutated in the same stretch so every *consecutive* pair shares a
    /// long prefix and clears `0.92` while the two *ends* — four characters apart —
    /// do not. The ends also clear the MinHash floor, which is the point: Jaro-
    /// Winkler alone is the non-transitive one, so the test cannot be dismissed as
    /// "the other gate would have caught it".
    const CHAIN: [&str; 5] = [
        "configurationloaderregistryprovider",
        "configurationlqaderregistryprovider",
        "configurationlqaqerregistryprovider",
        "configurationlqaqeqregistryprovider",
        "configurationlqaqeqrqgistryprovider",
    ];

    // -- normalisation ----------------------------------------------------

    #[test]
    fn normalize_collapses_spelling_conventions_to_one_form() {
        assert_eq!(normalize("Server.Serve"), "server serve");
        assert_eq!(normalize("server_serve"), "server serve");
        assert_eq!(normalize("server  serve!!"), "server serve");
        assert_eq!(normalize("  "), "");
        assert_eq!(normalize(""), "");
    }

    #[test]
    fn normalize_lowercases_beyond_ascii() {
        // The reference used `to_ascii_lowercase`, which left this untouched while
        // claiming to lowercase — so whether two names folded together depended on
        // the script of the identifier.
        assert_eq!(normalize("ÄRZTE"), "ärzte");
    }

    #[test]
    fn normalize_is_idempotent() {
        // The pass feeds already-normalized names back into the guards, so this is
        // load-bearing rather than cosmetic.
        for name in CORPUS {
            let once = normalize(name);
            assert_eq!(normalize(&once), once, "{name:?}");
        }
    }

    // -- shingling --------------------------------------------------------

    #[test]
    fn shingles_ignore_case_and_word_boundaries() {
        // The division of labour: content here, order and boundaries in
        // Jaro-Winkler. Three spellings of one name must be one content set.
        assert_eq!(shingles("parse_token"), shingles("parseToken"));
        assert_eq!(shingles("parse token"), shingles("parsetoken"));
        assert_eq!(shingles("Server.Serve"), shingles("server_serve"));
    }

    #[test]
    fn a_short_name_still_gets_a_position_sensitive_signature() {
        // The reference hashed the whole string below three characters, so `ab` and
        // `ba` became one arbitrary hash against another and `ab` shared nothing
        // with `abc`. The boundary padding removes the special case entirely.
        assert_ne!(shingles("ab"), shingles("ba"));
        assert!(exact_jaccard(&shingles("ab"), &shingles("abc")) < 1.0);
        assert!(
            !shingles("a").is_empty(),
            "a boundary pads even one character"
        );
        assert!(
            !shingles("").is_empty(),
            "a boundary pads the empty name too, so its signature is not degenerate"
        );
    }

    // -- MinHash ----------------------------------------------------------

    #[test]
    fn identical_names_have_identical_signatures() {
        let a = signature_of("Server.serve");
        let b = signature_of("server serve");
        assert_eq!(a, b);
        assert_eq!(a.estimate(&b), 1.0, "an exact 1.0, not a near miss");
        assert_eq!(a.permutations(), DEFAULT_PERMUTATIONS);
    }

    #[test]
    fn the_signature_does_not_depend_on_the_order_shingles_are_supplied_in() {
        // The property the reference could not have had. It shingled a *sequence*
        // and reduced with `min`, which is right, but exposed nothing that let a
        // caller hand the shingles over in a different order and check.
        let set = shingles("configurationloaderregistry");
        let forward: Vec<u64> = set.iter().copied().collect();
        let backward: Vec<u64> = set.iter().rev().copied().collect();
        assert_ne!(forward, backward, "the two orders really do differ");
        assert_eq!(
            signature(forward.iter().copied(), DEFAULT_PERMUTATIONS),
            signature(backward.iter().copied(), DEFAULT_PERMUTATIONS)
        );
    }

    #[test]
    fn the_signature_does_not_depend_on_repeated_shingles() {
        // Set semantics: a name with a repeated character is not a different name
        // with more evidence attached to it.
        let base = shingles("loginhandler");
        let with_dupes = base.iter().copied().chain(base.iter().copied());
        assert_eq!(
            signature(base.iter().copied(), DEFAULT_PERMUTATIONS),
            signature(with_dupes, DEFAULT_PERMUTATIONS)
        );
    }

    #[test]
    fn the_estimate_tracks_exact_jaccard_on_small_sets() {
        // The load-bearing claim about MinHash, and the one the reference's
        // set-of-values Jaccard could not make: the estimate is an estimator *of*
        // the exact Jaccard of the same two shingle sets.
        for a in CORPUS {
            for b in CORPUS {
                let exact = exact_jaccard(&shingles(a), &shingles(b));
                let estimate = signature_of(a).estimate(&signature_of(b));
                assert!(
                    (estimate - exact).abs() < 0.15,
                    "{a:?} vs {b:?}: estimate {estimate} against exact {exact}"
                );
            }
        }
    }

    #[test]
    fn a_disjoint_pair_estimates_zero_and_an_equal_pair_estimates_one() {
        // The ends of the estimator's range are exact, and they are the confident
        // decisions a pass actually leans on.
        let left = signature_of("elephant");
        let right = signature_of("kubernetes ingress controller");
        assert_eq!(left.estimate(&right), 0.0);
        assert_eq!(
            exact_jaccard(
                &shingles("elephant"),
                &shingles("kubernetes ingress controller")
            ),
            0.0
        );
        let same = signature_of("getter");
        assert_eq!(same.estimate(&same), 1.0);
    }

    #[test]
    fn signatures_of_different_widths_do_not_compare_as_a_number() {
        let narrow = signature(shingles("loginhandler"), 32);
        let wide = signature(shingles("loginhandler"), 128);
        assert_eq!(narrow.estimate(&wide), 0.0);
        assert_eq!(narrow.estimate(&narrow), 1.0);
    }

    #[test]
    fn a_zero_width_falls_back_to_the_default_rather_than_merging_everything() {
        // An all-zero signature agrees at every position, so a literal width of 0
        // would report 1.0 for every pair and merge the repository.
        let degenerate = signature(shingles("elephant"), 0);
        assert_eq!(degenerate.permutations(), DEFAULT_PERMUTATIONS);
        assert_eq!(
            degenerate.estimate(&signature_of("kubernetes ingress controller")),
            0.0
        );
    }

    // -- Jaro-Winkler -----------------------------------------------------

    #[test]
    fn jaro_winkler_is_one_for_identical_strings() {
        for name in CORPUS {
            assert_eq!(
                jaro_winkler(name, name),
                1.0,
                "the identity must hold for {name:?}"
            );
        }
    }

    #[test]
    fn jaro_winkler_is_zero_for_fully_disjoint_strings() {
        // No shared character, so no match is possible and the prefix term has
        // nothing to add to.
        assert_eq!(jaro_winkler("abc", "xyz"), 0.0);
        assert_eq!(jaro_winkler("elephant", "qmzjvk"), 0.0);
        assert_eq!(jaro_winkler("", "a"), 0.0);
    }

    #[test]
    fn jaro_winkler_stays_inside_the_unit_interval() {
        for a in CORPUS {
            for b in CORPUS {
                let score = jaro_winkler(a, b);
                assert!((0.0..=1.0).contains(&score), "{a:?} vs {b:?} gave {score}");
            }
        }
    }

    #[test]
    fn jaro_winkler_matches_the_published_reference_pairs() {
        // The two worked examples every implementation is checked against.
        let martha = jaro_winkler("MARTHA", "MARHTA");
        assert!((martha - 0.961).abs() < 0.01, "MARTHA/MARHTA gave {martha}");
        let duane = jaro_winkler("DWAYNE", "DUANE");
        assert!((duane - 0.84).abs() < 0.02, "DWAYNE/DUANE gave {duane}");
    }

    #[test]
    fn the_winkler_prefix_is_capped_at_four_characters() {
        // A six-character common prefix must receive exactly four characters' worth
        // of boost. Written against the literal 4 rather than against
        // `common_prefix_len(..).min(MAX_PREFIX)`, which would only restate the
        // implementation.
        let (a, b) = ("configurationloader", "configxurationloader");
        assert_eq!(common_prefix_len(a, b), 6);
        let j = jaro(a, b);
        assert!(
            (jaro_winkler(a, b) - j - 4.0 * PREFIX_SCALE * (1.0 - j)).abs() < 1e-12,
            "a six-character prefix is capped at four"
        );

        // And below the cap the boost is a genuine ramp, not a step.
        let j = jaro("pat", "pax");
        assert_eq!(common_prefix_len("pat", "pax"), 2);
        assert!((jaro_winkler("pat", "pax") - j - 2.0 * PREFIX_SCALE * (1.0 - j)).abs() < 1e-12);
    }

    #[test]
    fn the_prefix_term_never_pushes_a_score_above_one() {
        for a in CORPUS {
            for b in CORPUS {
                assert!(jaro_winkler(a, b) <= 1.0, "{a:?} vs {b:?}");
            }
        }
    }

    #[test]
    fn jaro_is_not_a_metric() {
        // The reason the pass is a clustering problem rather than a pairwise
        // filter. Measured, not asserted from the algebra: 0.9256 and 0.9347 clear
        // the threshold, 0.8994 does not, and the ends clear the MinHash floor too.
        let (a, b, c) = (CHAIN[0], CHAIN[2], CHAIN[4]);
        assert!(
            jaro_winkler(a, b) >= DEFAULT_JARO_WINKLER,
            "a ~ b: {}",
            jaro_winkler(a, b)
        );
        assert!(
            jaro_winkler(b, c) >= DEFAULT_JARO_WINKLER,
            "b ~ c: {}",
            jaro_winkler(b, c)
        );
        assert!(
            jaro_winkler(a, c) < DEFAULT_JARO_WINKLER,
            "but a ? c: {}",
            jaro_winkler(a, c)
        );
        // The MinHash floor does not rescue the relation, so the counterexample is
        // about Jaro-Winkler and not about the pair of gates together.
        assert!(signature_of(a).estimate(&signature_of(c)) >= DEFAULT_MINHASH);
    }

    // -- length gate ------------------------------------------------------

    #[test]
    fn the_length_floor_is_the_value_the_derivation_gives() {
        let lift = MAX_PREFIX as f64 * PREFIX_SCALE;
        let expected = (3.0 * ((DEFAULT_JARO_WINKLER - lift) / (1.0 - lift)) - 2.0).max(0.0);
        assert!((length_ratio_floor(DEFAULT_JARO_WINKLER) - expected).abs() < 1e-12);
        // A perfect threshold can only be cleared by equal lengths.
        assert!((length_ratio_floor(1.0) - 1.0).abs() < 1e-12);
        // A loose threshold needs no length relation at all.
        assert_eq!(length_ratio_floor(0.5), 0.0);
    }

    #[test]
    fn length_ratio_rejects_nothing_jaro_winkler_would_have_merged() {
        // The soundness claim, checked against a corpus rather than trusted from the
        // algebra. If this fails the gate is silently dropping merges, and the pass
        // would disagree with itself depending only on how it pruned.
        let t = DEFAULT_JARO_WINKLER;
        let floor = length_ratio_floor(t);
        for a in CORPUS {
            for b in CORPUS {
                if jaro_winkler(a, b) < t {
                    continue;
                }
                let (short, long) = (a.chars().count(), b.chars().count());
                let longer = long.max(short);
                if longer == 0 {
                    continue;
                }
                let ratio = short.min(long) as f64 / longer as f64;
                assert!(
                    ratio >= floor,
                    "{a:?} vs {b:?} scores {} but has length ratio {ratio}",
                    jaro_winkler(a, b)
                );
            }
        }
    }

    // -- guards -----------------------------------------------------------

    #[test]
    fn a_contained_name_is_a_prefix_extension_even_when_short() {
        // The reference required the shorter name to be at least four characters, so
        // `getter` / `getterx` cleared the guard and then merged on a one-character
        // edit distance. The floor bought nothing.
        assert!(is_prefix_extension("getter", "getterx"));
        assert!(is_prefix_extension("handler", "handlerimpl"));
        assert!(is_prefix_extension("get", "gets"));
        assert!(
            !is_prefix_extension("logins", "login2"),
            "a shared prefix is not a containment"
        );
        assert!(
            !is_prefix_extension("same", "same"),
            "a name does not extend itself"
        );
    }

    #[test]
    fn a_version_skew_is_caught_by_the_digit_guard() {
        // The reference only fired when *both* names had a digit, so `handler1`
        // against `handler` was unguarded — and that is the merge that repoints every
        // edge at the wrong revision.
        assert!(numbers_differ("handler1", "handler"));
        assert!(numbers_differ("handler2", "handler1"));
        assert!(numbers_differ("parse_token2", "parse_token3"));
        assert!(!numbers_differ("parse_token2", "parse_token2"));
        assert!(!numbers_differ("handler", "handler"));
    }

    #[test]
    fn the_digit_guard_compares_sequences_and_not_characters() {
        // It is a version guard, so what it must ignore is *where* the digits sit and
        // what it must catch is a *different* number. `v1` and `1v` are the same
        // version and must not be separated; `v1_2` and `v1_3` must be.
        assert!(!numbers_differ("v1", "1v"));
        assert!(
            !numbers_differ("a1b2", "a1c2"),
            "same digits, different letters"
        );
        assert!(numbers_differ("v1_2", "v1_3"));
        assert!(
            numbers_differ("a12", "a1"),
            "a different grouping is a different number"
        );
        assert!(numbers_differ("x1y2", "x1y3"));
    }

    #[test]
    fn the_name_quality_floors_admit_a_qualified_name_and_reject_a_generic_one() {
        // Entropy measures repetition, so the reference's prose threshold of 2.5
        // rejected `serverserve` (1.92) while admitting far more generic names than it
        // looks like it does. Length is the right instrument for the short ones.
        assert!(shannon_entropy("server serve") >= DEFAULT_MIN_ENTROPY);
        assert!(shannon_entropy("login") >= DEFAULT_MIN_ENTROPY);
        assert!("server serve".len() >= DEFAULT_MIN_NAME_CHARS);

        // The generic names: entropy alone would admit all of them.
        for generic in ["get", "gets", "new", "run", "main"] {
            assert!(
                generic.len() < DEFAULT_MIN_NAME_CHARS,
                "{generic} must be caught by the length floor"
            );
        }
        // Pathological repetition, which is what the entropy floor is actually for.
        assert!(shannon_entropy("abababab") < DEFAULT_MIN_ENTROPY);
        assert!(
            "abababab".len() >= DEFAULT_MIN_NAME_CHARS,
            "length alone admits it"
        );
        assert!(shannon_entropy("") == 0.0);
        assert!(shannon_entropy("---") == 0.0);
    }

    // -- the pass ---------------------------------------------------------

    #[test]
    fn a_near_duplicate_pair_collapses() {
        let result = cluster_of_run(&["Server.serve", "server_serve"]);
        assert_eq!(result.cluster_count(), 1);
        assert_eq!(result.merged_count(), 1);
        assert_eq!(result.representative_of(id(1)), Some(id(1)));
        assert_eq!(result.representative_of(id(2)), Some(id(1)));
        assert_eq!(result.rekey(id(2)), id(1));
    }

    #[test]
    fn a_spelling_convention_difference_is_not_a_difference() {
        let result = cluster_of_run(&["parseToken", "parse_token", "parsetoken"]);
        assert_eq!(result.cluster_count(), 1, "one name, three spellings");
        assert_eq!(result.representative_of(id(3)), Some(id(1)));
    }

    #[test]
    fn unrelated_names_stay_apart() {
        let result = cluster_of_run(&["elephant", "kubernetes ingress controller", "login"]);
        assert_eq!(result.cluster_count(), 3);
        assert_eq!(result.merged_count(), 0);
        for n in 1..=3 {
            assert_eq!(
                result.representative_of(id(n)),
                Some(id(n)),
                "maps to itself"
            );
        }
        assert!(result.clusters().iter().all(DedupCluster::is_singleton));
    }

    #[test]
    fn the_generic_names_the_length_floor_exists_for_stay_apart() {
        // Every pair here is short, so the floor is the only gate that fires — which
        // is the point of having it separately from entropy.
        let result = cluster_of_run(&["get", "gets", "getter", "getterx", "main"]);
        assert_eq!(result.cluster_count(), 5, "{:?}", result.clusters());
        assert_eq!(result.merged_count(), 0);
    }

    #[test]
    fn a_repetitive_name_is_caught_by_the_entropy_floor_alone() {
        // This pair clears both similarity gates and every lexical guard; only the
        // floor stops it, which is the floor's whole job. Length is not enough —
        // eleven characters — so the two knobs are not redundant.
        assert!(jaro_winkler("aabaabaabaa", "aabaabaabaz") >= DEFAULT_JARO_WINKLER);
        assert!(
            signature_of("aabaabaabaa").estimate(&signature_of("aabaabaabaz")) >= DEFAULT_MINHASH
        );
        assert!("aabaabaabaa".len() >= DEFAULT_MIN_NAME_CHARS);
        assert!(shannon_entropy("aabaabaabaa") < DEFAULT_MIN_ENTROPY);
        assert!(shannon_entropy("aabaabaabaz") < DEFAULT_MIN_ENTROPY);
        let result = cluster_of_run(&["aabaabaabaa", "aabaabaabaz"]);
        assert_eq!(result.cluster_count(), 2);
    }

    #[test]
    fn a_version_skew_is_not_merged() {
        // One character apart, and both similarity gates clear it. Only the digit
        // guard stands between this pair and a silent re-key of every edge.
        assert!(
            jaro_winkler("authentication handler1", "authentication handler2")
                >= DEFAULT_JARO_WINKLER
        );
        assert!(numbers_differ(
            "authentication handler1",
            "authentication handler2"
        ));
        let result = cluster_of_run(&["authentication handler1", "authentication handler2"]);
        assert_eq!(result.cluster_count(), 2);
    }

    #[test]
    fn a_container_is_not_merged_with_what_it_contains() {
        let result = cluster_of_run(&["configurationloader", "configurationloaderimpl"]);
        assert_eq!(result.cluster_count(), 2);
    }

    #[test]
    fn a_symbol_is_never_merged_with_a_file() {
        // Identical names, so every similarity gate passes and only the kind can stop
        // it. The reference expressed this as a string comparison on `node.kind`
        // behind a helper it called `has_code_guard` — a name that says "guard
        // against code entities" and that, applied to the pair filter, also switched
        // fuzzy merging off for every symbol and every file in the graph.
        let candidates = [
            DedupCandidate::symbol(id(1), "configurationloader"),
            DedupCandidate::file(id(2), "configurationloader"),
            DedupCandidate::new(id(3), EntityKind::Domain, "configurationloader"),
            DedupCandidate::new(id(4), EntityKind::Directory, "configurationloader"),
        ];
        let result = dedup_by_name(&candidates, DEFAULT_JARO_WINKLER);
        assert_eq!(result.cluster_count(), 4, "{:?}", result.clusters());
        for n in 1..=4 {
            assert_eq!(result.representative_of(id(n)), Some(id(n)));
        }
    }

    #[test]
    fn files_with_the_same_path_merge_with_each_other() {
        // The kind guard must not be so broad that it refuses the merge the pass
        // exists for: a file parsed twice under one path is one file.
        let candidates = [
            DedupCandidate::file(id(1), "src/auth/login.rs"),
            DedupCandidate::file(id(2), "src/auth/login.rs"),
        ];
        assert_eq!(
            dedup_by_name(&candidates, DEFAULT_JARO_WINKLER).merged_count(),
            1
        );
    }

    #[test]
    fn a_transitive_chain_collapses_even_when_the_ends_dissimilar() {
        // The load-bearing test. `a ~ b` and `b ~ c` and `a ? c`: a pairwise filter
        // emits two clusters, and a greedy first-match merge loop additionally makes
        // the answer depend on the order the entities arrived in.
        let (a, b, c) = (CHAIN[0], CHAIN[2], CHAIN[4]);
        assert!(
            jaro_winkler(a, c) < DEFAULT_JARO_WINKLER,
            "the ends must really be below the threshold"
        );

        let candidates = [
            DedupCandidate::symbol(id(7), a),
            DedupCandidate::symbol(id(3), b),
            DedupCandidate::symbol(id(9), c),
        ];
        let result = dedup_by_name(&candidates, DEFAULT_JARO_WINKLER);
        assert_eq!(result.cluster_count(), 1, "the chain must close");
        assert_eq!(result.merged_count(), 2);
        // Lowest id, and the answer did not depend on where the chain was entered.
        for entry in [7, 3, 9] {
            assert_eq!(result.representative_of(id(entry)), Some(id(3)));
        }
        assert_eq!(
            result.clusters()[0].members,
            vec![id(3), id(7), id(9)],
            "members in id order"
        );
    }

    #[test]
    fn a_five_link_chain_collapses_to_one_cluster() {
        // Every consecutive link clears both similarity gates and no link spans more
        // than one character, so a pass without a closure step would emit five
        // clusters — and a greedy one would emit a different five depending on order.
        let candidates: Vec<DedupCandidate<'_>> = CHAIN
            .iter()
            .enumerate()
            .map(|(i, name)| DedupCandidate::symbol(id(1 + i as u32 * 7), name))
            .collect();
        for pair in CHAIN.windows(2) {
            assert!(jaro_winkler(pair[0], pair[1]) >= DEFAULT_JARO_WINKLER);
        }
        let result = dedup_by_name(&candidates, DEFAULT_JARO_WINKLER);
        assert_eq!(result.cluster_count(), 1, "{:?}", result.clusters());
        assert_eq!(result.merged_count(), CHAIN.len() - 1);
        assert_eq!(result.clusters()[0].representative, id(1));
        assert_eq!(result.clusters()[0].members.len(), CHAIN.len());
    }

    #[test]
    fn the_representative_is_the_lowest_id_and_nothing_else() {
        // Determinism has to come from somewhere, and "lowest id" is a rule a reader
        // can check without running the pass.
        let candidates = [
            DedupCandidate::symbol(id(40), "server serve"),
            DedupCandidate::symbol(id(11), "Server.Serve"),
            DedupCandidate::symbol(id(23), "serverserve"),
        ];
        let result = dedup_by_name(&candidates, DEFAULT_JARO_WINKLER);
        assert_eq!(result.cluster_count(), 1);
        assert_eq!(result.representative_of(id(11)), Some(id(11)));
        let cluster = result.cluster_of(id(40)).expect("the cluster");
        assert_eq!(cluster.representative, id(11));
        assert_eq!(cluster.members, vec![id(11), id(23), id(40)], "in id order");
    }

    #[test]
    fn the_result_does_not_depend_on_the_order_candidates_are_supplied_in() {
        let names = [
            "configurationloader",
            "configurationloaderimpl",
            "Server.serve",
            "server_serve",
            "get",
            "gets",
            "elephant",
            "authentication handler1",
            "authentication handler2",
        ];
        let forward = symbols(&names);
        let backward: Vec<DedupCandidate<'_>> = names
            .iter()
            .enumerate()
            .rev()
            .map(|(i, name)| DedupCandidate::symbol(id(1 + i as u32), name))
            .collect();

        let a = dedup_by_name(&forward, DEFAULT_JARO_WINKLER);
        let b = dedup_by_name(&backward, DEFAULT_JARO_WINKLER);
        assert_eq!(a, b);
        assert!(
            a.merged_count() > 0,
            "the fixture must actually merge something, or it proves nothing"
        );
    }

    #[test]
    fn running_the_pass_twice_changes_nothing() {
        // Idempotence, in the two forms that mean something for a re-key map.
        //
        // First: the map is idempotent as a *function*. A merge map that needed two
        // applications would mean a caller's bulk re-key had to be iterated to a
        // fixed point, and a caller that applied it once would have silently written
        // edges against an id that no longer exists.
        //
        // Second: feeding the survivors back in — carrying the same names, since the
        // representative is a member — finds nothing left to merge and elects the
        // same representatives. A pass that could still merge its own output has
        // reported a partition it did not actually compute.
        let names = [
            "configurationloader",
            "configurationloaderimpl",
            "Server.serve",
            "server_serve",
            "serverserve",
            "get",
            "gets",
            "elephant",
            "authentication handler1",
            "authentication handler2",
            "parseToken",
            "parse_token",
        ];
        let first = cluster_of_run(&names);
        assert!(first.merged_count() > 0, "the fixture must merge something");

        for i in 0..names.len() {
            let entity = id(1 + i as u32);
            let once = first.rekey(entity);
            assert_eq!(first.rekey(once), once, "{entity} is not a fixed point");
            assert_eq!(first.representative_of(entity), Some(once));
        }

        let name_of = |entity: EntityId| -> Option<&str> {
            (0..names.len())
                .find(|i| id(1 + *i as u32) == entity)
                .map(|i| names[i])
        };
        let survivors: Vec<DedupCandidate<'_>> = first
            .clusters()
            .iter()
            .map(|cluster| {
                DedupCandidate::symbol(
                    cluster.representative,
                    name_of(cluster.representative).expect("a representative was a candidate"),
                )
            })
            .collect();

        let second = dedup_by_name(&survivors, DEFAULT_JARO_WINKLER);
        assert_eq!(second.merged_count(), 0, "nothing left to merge");
        assert_eq!(
            second
                .clusters()
                .iter()
                .map(|c| c.representative)
                .collect::<Vec<_>>(),
            first
                .clusters()
                .iter()
                .map(|c| c.representative)
                .collect::<Vec<_>>(),
            "the same entities are elected"
        );
        assert!(second.clusters().iter().all(DedupCluster::is_singleton));
    }

    #[test]
    fn a_repeated_id_is_one_entity_and_is_never_merged_with_itself() {
        // The same id offered twice, once under each spelling. It must collapse before
        // clustering rather than becoming a merge, and `representative_of` must stay
        // a function.
        let candidates = [
            DedupCandidate::symbol(id(5), "Server.serve"),
            DedupCandidate::symbol(id(5), "server serve"),
        ];
        let result = dedup_by_name(&candidates, DEFAULT_JARO_WINKLER);
        assert_eq!(result.input_count(), 1, "one entity, not two candidates");
        assert_eq!(result.cluster_count(), 1);
        assert_eq!(result.merged_count(), 0, "a duplicate is not a merge");
        assert_eq!(result.representative_of(id(5)), Some(id(5)));
    }

    #[test]
    fn every_candidate_comes_back_in_exactly_one_cluster() {
        // The invariant that makes the result usable without reconciliation:
        // "nothing matched" and "the pass lost an entity" must not look the same.
        let names = [
            "elephant",
            "Server.serve",
            "server_serve",
            "get",
            "kubernetes ingress controller",
            "authentication manager",
            "authentication manager",
        ];
        let result = cluster_of_run(&names);
        assert_eq!(result.input_count(), names.len());

        let mut seen: Vec<EntityId> = result
            .clusters()
            .iter()
            .flat_map(|c| c.members.iter().copied())
            .collect();
        let count = seen.len();
        seen.sort();
        seen.dedup();
        assert_eq!(seen.len(), count, "no id appears twice");
        assert_eq!(seen.len(), names.len(), "no id lost");
        for cluster in result.clusters() {
            assert_eq!(cluster.representative, cluster.members[0]);
            assert!(
                cluster.members.windows(2).all(|w| w[0] < w[1]),
                "{:?} is not in id order",
                cluster.members
            );
            for &member in &cluster.members {
                assert_eq!(
                    result.representative_of(member),
                    Some(cluster.representative),
                    "every member maps to the representative"
                );
            }
        }
    }

    #[test]
    fn an_empty_candidate_set_yields_an_empty_result() {
        let result = dedup_by_name(&[], DEFAULT_JARO_WINKLER);
        assert!(result.is_empty());
        assert_eq!(result.cluster_count(), 0);
        assert_eq!(result.merged_count(), 0);
        assert_eq!(result.input_count(), 0);
        assert_eq!(result.representative_of(id(1)), None);
        assert_eq!(result.cluster_of(id(1)), None);
    }

    #[test]
    fn rekeying_an_id_the_pass_never_saw_leaves_it_alone() {
        // A stale edge may name an entity that was not a candidate; a bulk rewrite
        // should not have to enumerate the exceptions.
        let result = cluster_of_run(&["Server.serve", "server_serve"]);
        let stranger = id(999);
        assert_eq!(result.representative_of(stranger), None);
        assert_eq!(result.rekey(stranger), stranger);
    }

    #[test]
    fn a_lower_threshold_merges_a_pair_the_default_refuses() {
        // The threshold is the caller's one knob and it must actually move the
        // answer. This pair sits in the 0.90–0.92 band and clears every other gate,
        // so the threshold is the only thing separating the two outcomes.
        let names = ["configurationloaderregistry", "corfigurationloaderregistry"];
        assert!(
            jaro_winkler(names[0], names[1]) < DEFAULT_JARO_WINKLER
                && jaro_winkler(names[0], names[1]) >= 0.90
        );
        let strict = cluster_of_run(&names);
        assert_eq!(strict.cluster_count(), 2);
        let loose = dedup_by_name(&symbols(&names), 0.90);
        assert_eq!(loose.cluster_count(), 1);
        assert_eq!(loose.representative_of(id(2)), Some(id(1)));
    }

    #[test]
    fn a_loose_threshold_still_cannot_cross_a_kind_or_a_containment() {
        // The non-similarity guards are independent of the threshold. Dropping to zero
        // makes every similarity gate trivially pass and must still not merge a file
        // with a symbol, or a container with what it contains.
        let candidates = [
            DedupCandidate::symbol(id(1), "configurationloader"),
            DedupCandidate::file(id(2), "configurationloader"),
            DedupCandidate::symbol(id(3), "configurationloaderimpl"),
            DedupCandidate::symbol(id(4), "server serve"),
            DedupCandidate::symbol(id(5), "serverserve"),
        ];
        let result = dedup_by_name(&candidates, 0.0);
        assert_eq!(result.cluster_count(), 4, "{:?}", result.clusters());
        assert_eq!(
            result.representative_of(id(5)),
            Some(id(4)),
            "a real merge still happens"
        );
        assert_eq!(
            result.representative_of(id(2)),
            Some(id(2)),
            "a file never joins a symbol"
        );
        assert_eq!(
            result.representative_of(id(3)),
            Some(id(3)),
            "a container stays whole"
        );
    }

    #[test]
    fn the_bare_name_helper_is_the_same_pass() {
        let items = [
            (id(4), "Server.serve"),
            (id(2), "server serve"),
            (id(9), "elephant"),
        ];
        let result = dedup_symbols_by_name(&items, DEFAULT_JARO_WINKLER);
        assert_eq!(result.cluster_count(), 2);
        assert_eq!(result.representative_of(id(4)), Some(id(2)));
        assert_eq!(result.representative_of(id(9)), Some(id(9)));
    }

    #[test]
    fn symbols_are_named_by_their_qualified_name() {
        // The mistake this constructor exists to prevent: the same bare name in two
        // containers is two declarations, and the qualified name is what says so.
        let mut server = SymbolEntity::new(id(1), id(90), "serve", SymbolKind::Method, 1, 9);
        server.qualified_name = "Server.serve".into();
        let mut client = SymbolEntity::new(id(2), id(91), "serve", SymbolKind::Method, 1, 9);
        client.qualified_name = "Client.serve".into();

        let symbols = vec![server, client];
        let result = dedup_by_name(&symbol_candidates(&symbols), DEFAULT_JARO_WINKLER);
        assert_eq!(result.cluster_count(), 2, "two containers, two methods");

        // And the same two symbols under one qualified name are one entity.
        let twins = vec![
            SymbolEntity {
                qualified_name: "Server.serve".into(),
                ..SymbolEntity::new(id(1), id(90), "serve", SymbolKind::Method, 1, 9)
            },
            SymbolEntity {
                qualified_name: "Server.serve".into(),
                ..SymbolEntity::new(id(2), id(91), "serve", SymbolKind::Method, 1, 9)
            },
        ];
        assert_eq!(
            dedup_by_name(&symbol_candidates(&twins), DEFAULT_JARO_WINKLER).merged_count(),
            1
        );
    }

    #[test]
    fn the_config_length_floor_matches_the_free_function() {
        let config = DedupConfig::new(0.95);
        assert!((config.length_floor() - length_ratio_floor(0.95)).abs() < 1e-12);
        assert_eq!(config.min_entropy, DEFAULT_MIN_ENTROPY);
        assert_eq!(config.minhash, DEFAULT_MINHASH);
        assert_eq!(config.permutations, DEFAULT_PERMUTATIONS);
        assert_eq!(config.min_name_chars, DEFAULT_MIN_NAME_CHARS);
    }

    #[test]
    fn a_wider_signature_does_not_change_the_partition() {
        // The width is an accuracy knob, not a behaviour switch — unless a caller
        // sets it so low that every pair agrees, which is what this checks for.
        let names = [
            "elephant",
            "kubernetes ingress controller",
            "Server.serve",
            "server_serve",
        ];
        let default = cluster_of_run(&names);
        let wide = dedup_with(
            &symbols(&names),
            DedupConfig {
                permutations: 512,
                ..Default::default()
            },
        );
        assert_eq!(default.clusters(), wide.clusters());
        let silly = dedup_with(
            &symbols(&names),
            DedupConfig {
                minhash: 0.0,
                ..Default::default()
            },
        );
        assert_eq!(
            silly.clusters(),
            wide.clusters(),
            "removing a gate changes nothing here"
        );
    }

    #[test]
    fn the_signature_is_stable_across_repeated_calls() {
        // Determinism at the primitive level. Weak on its own — nothing here is
        // stateful — but it is the failure a non-deterministic hash would show up in
        // first, and the pair-order tests above are the ones that would then fail
        // flakily.
        for name in CORPUS {
            let first = signature_of(name);
            for _ in 0..4 {
                assert_eq!(signature_of(name), first, "{name:?}");
            }
        }
    }
}
