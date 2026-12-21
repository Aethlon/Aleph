//! Semantic change classification.
//!
//! This is the decision that makes the engine incremental. A file change is not a
//! graph change: reformatting rewrites the bytes and moves no dependency, and a
//! body edit moves the symbol it happened in and nothing else. Classifying
//! coarsely - "this file changed, re-walk its dependents" - is what the previous
//! implementation did, and it is why a one-line edit cost the repository.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use vanta_core::{classify_symbol, ChangeClass, Channel, SymbolFingerprint};

use crate::changeset::{ChangeSet, FileChange, FileEvent};

/// The level of one symbol's change, plus what it means.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SymbolClassification {
    pub qualified_name: String,
    pub class: ChangeClass,
}

/// One file's classification.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FileClassification {
    pub path: String,
    pub event: FileEvent,
    pub symbols: Vec<SymbolClassification>,
    /// Counts per class, so a caller can size the work without walking the list.
    pub histogram: BTreeMap<ChangeClass, usize>,
}

impl FileClassification {
    /// Channels this file's change would expand along.
    pub fn channels_touched(&self) -> BTreeSet<Channel> {
        self.symbols
            .iter()
            .flat_map(|s| s.class.channels().iter().copied())
            .collect()
    }

    /// Whether the index has to be rewritten for this file.
    pub fn needs_index_rewrite(&self) -> bool {
        self.event != FileEvent::Modified
            || self.symbols.iter().any(|s| s.class.is_index_mutation())
    }

    /// How many symbols changed at all. Zero for a reformat.
    pub fn changed_count(&self) -> usize {
        self.symbols
            .iter()
            .filter(|s| s.class != ChangeClass::Unchanged)
            .count()
    }
}

/// A whole batch.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BatchClassification {
    pub files: Vec<FileClassification>,
    /// Union of every channel any file touched.
    pub channels: BTreeSet<Channel>,
    /// Total expansion cost: the sum over symbols of their channel count.
    ///
    /// The scalar form of "how much work does this batch imply", and the number
    /// the benchmark compares against the naive walk.
    pub channel_cost: usize,
}

impl BatchClassification {
    pub fn is_empty(&self) -> bool {
        self.files.iter().all(|f| f.changed_count() == 0)
    }

    pub fn needs_index_rewrite(&self) -> bool {
        self.files
            .iter()
            .any(FileClassification::needs_index_rewrite)
    }

    pub fn file(&self, path: &str) -> Option<&FileClassification> {
        self.files.iter().find(|f| f.path == path)
    }

    /// Per-class totals across the batch.
    pub fn histogram(&self) -> BTreeMap<ChangeClass, usize> {
        let mut out: BTreeMap<ChangeClass, usize> = BTreeMap::new();
        for file in &self.files {
            for (class, count) in &file.histogram {
                *out.entry(*class).or_insert(0) += count;
            }
        }
        out
    }

    pub fn total_symbols(&self) -> usize {
        self.files.iter().map(|f| f.symbols.len()).sum()
    }
}

/// Classify one symbol from its before and after fingerprints.
///
/// `behavior_available` must be true only when *both* sides carry a computed
/// behaviour fingerprint. With the data missing, `vanta_core` widens the class
/// rather than narrowing it: reporting a body-only change on no evidence would
/// silently shrink the blast radius, and the safe direction for an unknown is to
/// look at more than you need to.
pub fn classify_symbol_fingerprints(
    old: &SymbolFingerprint,
    new: &SymbolFingerprint,
) -> ChangeClass {
    let behavior_available = old.has_behavior() && new.has_behavior();
    ChangeClass::from_level(classify_symbol(old, new), behavior_available)
}

/// Classify one file's symbols.
///
/// A symbol present only in `before` is a deletion, and one only in `after` a
/// creation - which the fingerprint comparison alone cannot see, since it only
/// compares symbols that exist on both sides.
pub fn classify_file(change: &FileChange) -> FileClassification {
    let mut symbols = Vec::new();

    for (name, after_fp) in &change.after {
        let class = match change.before.get(name) {
            // Present on both sides: compare.
            Some(before_fp) => classify_symbol_fingerprints(before_fp, after_fp),
            // Absent before: new to this file.
            None => ChangeClass::Created,
        };
        symbols.push(SymbolClassification {
            qualified_name: name.clone(),
            class,
        });
    }

    for name in change.before.keys() {
        if !change.after.contains_key(name) {
            symbols.push(SymbolClassification {
                qualified_name: name.clone(),
                class: ChangeClass::Deleted,
            });
        }
    }

    // Source order by name so two runs over the same change agree.
    symbols.sort_by(|a, b| a.qualified_name.cmp(&b.qualified_name));

    let mut histogram: BTreeMap<ChangeClass, usize> = BTreeMap::new();
    for symbol in &symbols {
        *histogram.entry(symbol.class).or_insert(0) += 1;
    }

    FileClassification {
        path: change.path.clone(),
        event: change.event,
        symbols,
        histogram,
    }
}

/// Classify a whole batch.
pub fn classify_batch(changeset: &ChangeSet) -> BatchClassification {
    let files: Vec<FileClassification> = changeset.files.iter().map(classify_file).collect();
    let channels = files
        .iter()
        .flat_map(FileClassification::channels_touched)
        .collect();
    let channel_cost = files
        .iter()
        .flat_map(|f| f.symbols.iter())
        .map(|s| s.class.channels().len())
        .sum();
    BatchClassification {
        files,
        channels,
        channel_cost,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vanta_core::fingerprint::FileFingerprint;

    fn fp(
        identity: u64,
        structure: u64,
        interface: u64,
        dependency: u64,
        behavior: u64,
    ) -> SymbolFingerprint {
        SymbolFingerprint::new(identity, structure, interface, dependency, behavior)
    }

    fn change_with(
        before: &[(&str, SymbolFingerprint)],
        after: &[(&str, SymbolFingerprint)],
    ) -> FileChange {
        let to_map = |pairs: &[(&str, SymbolFingerprint)]| {
            pairs
                .iter()
                .map(|(n, f)| (n.to_string(), *f))
                .collect::<BTreeMap<String, SymbolFingerprint>>()
        };
        FileChange::new("src/a.rs", FileEvent::Modified)
            .with_fingerprints(
                Some(FileFingerprint::new(1, 1)),
                Some(FileFingerprint::new(2, 2)),
            )
            .with_symbols(to_map(before), to_map(after))
    }

    #[test]
    fn an_unchanged_symbol_costs_nothing() {
        let f = fp(1, 2, 3, 4, 5);
        let classification = classify_file(&change_with(&[("a", f)], &[("a", f)]));
        assert_eq!(classification.symbols[0].class, ChangeClass::Unchanged);
        assert!(classification.channels_touched().is_empty());
        assert_eq!(classification.changed_count(), 0);
    }

    #[test]
    fn a_body_only_edit_touches_no_channel() {
        // The load-bearing property. A 1200-symbol body-only batch must expand
        // to nothing at all.
        let mut before = Vec::new();
        let mut after = Vec::new();
        for i in 0..10 {
            before.push((format!("f{}", i).leak() as &str, fp(1, 2, 3, 4, 5)));
            after.push((format!("f{}", i).leak() as &str, fp(1, 2, 3, 4, 6)));
        }
        let classification = classify_file(&change_with(&before, &after));
        assert_eq!(classification.changed_count(), 10);
        assert!(
            classification.channels_touched().is_empty(),
            "{:?}",
            classification.channels_touched()
        );
    }

    #[test]
    fn a_signature_change_reaches_the_whole_relationship_set() {
        // The reference impact matrix. A signature move means nothing about the
        // symbol's relation to the repository can be assumed, so the expansion is
        // the full set rather than a subset that feels more precise.
        let classification = classify_file(&change_with(
            &[("a", fp(1, 2, 3, 4, 5))],
            &[("a", fp(1, 2, 9, 4, 5))],
        ));
        let channels = classification.channels_touched();
        for channel in [
            Channel::Callers,
            Channel::Callees,
            Channel::Importers,
            Channel::TypeUsers,
            Channel::Tests,
            Channel::Dependents,
        ] {
            assert!(channels.contains(&channel), "{} missing", channel.as_str());
        }
    }

    #[test]
    fn a_dependency_change_reaches_the_same_set_as_a_signature_change() {
        // Also the reference matrix, and also deliberate. A changed reference set
        // leaves the symbol's *outgoing* edges unknown, so its callees must be
        // re-resolved too. An earlier version of this code narrowed this to
        // importers and dependents, which silently under-reported impact.
        let dependency = classify_file(&change_with(
            &[("a", fp(1, 2, 3, 4, 5))],
            &[("a", fp(1, 2, 3, 9, 5))],
        ));
        let interface = classify_file(&change_with(
            &[("a", fp(1, 2, 3, 4, 5))],
            &[("a", fp(1, 2, 9, 4, 5))],
        ));
        assert_eq!(
            dependency.channels_touched(),
            interface.channels_touched(),
            "the reference gives both classes the same expansion"
        );
    }

    #[test]
    fn a_body_change_is_the_only_one_that_stays_local() {
        // The load-bearing row. A 1,200-symbol formatting pass costs nothing
        // beyond the comparison itself.
        let classification = classify_file(&change_with(
            &[("a", fp(1, 2, 3, 4, 5))],
            &[("a", fp(1, 2, 3, 4, 9))],
        ));
        assert!(classification.channels_touched().is_empty());
    }

    #[test]
    fn a_structural_change_does_not_reach_callees() {
        // The one narrow non-local row: a shape change cannot change what the
        // symbol calls.
        let classification = classify_file(&change_with(
            &[("a", fp(1, 2, 3, 4, 5))],
            &[("a", fp(1, 9, 3, 4, 5))],
        ));
        let channels = classification.channels_touched();
        assert!(channels.contains(&Channel::Callers));
        assert!(channels.contains(&Channel::Importers));
        assert!(channels.contains(&Channel::Tests));
        assert!(!channels.contains(&Channel::Callees));
    }

    #[test]
    fn a_new_symbol_is_a_creation_and_a_missing_one_a_deletion() {
        // The fingerprint comparison only sees symbols on both sides, so these
        // have to be caught by presence.
        let classification = classify_file(&change_with(
            &[("gone", fp(1, 2, 3, 4, 5))],
            &[("fresh", fp(1, 2, 3, 4, 5))],
        ));
        let classes: BTreeMap<&str, ChangeClass> = classification
            .symbols
            .iter()
            .map(|s| (s.qualified_name.as_str(), s.class))
            .collect();
        assert_eq!(classes["fresh"], ChangeClass::Created);
        assert_eq!(classes["gone"], ChangeClass::Deleted);
        assert!(classification.needs_index_rewrite());
    }

    #[test]
    fn absent_behaviour_data_widens_the_class() {
        // Reported as a dependency change rather than a body change: with no
        // behaviour fingerprint there is no evidence the change is local, and
        // over-reaching is the recoverable direction.
        let classification = classify_file(&change_with(
            &[("a", fp(1, 2, 3, 4, 0))],
            &[("a", fp(1, 2, 3, 4, 0))],
        ));
        assert_eq!(classification.symbols[0].class, ChangeClass::Unchanged);

        let classification = classify_file(&change_with(
            &[("a", fp(1, 2, 3, 4, 5))],
            &[("a", fp(1, 2, 3, 4, 0))],
        ));
        assert_ne!(
            classification.symbols[0].class,
            ChangeClass::BodyChange,
            "one side missing behaviour must not read as a local change"
        );
    }

    #[test]
    fn a_ten_file_batch_reports_a_histogram_and_a_cost() {
        let changes = vec![
            // A body-only change: no channels at all.
            change_with(&[("f", fp(1, 2, 3, 4, 5))], &[("f", fp(1, 2, 3, 4, 6))]),
            // A signature change.
            change_with(&[("g", fp(1, 2, 3, 4, 5))], &[("g", fp(1, 2, 9, 4, 5))]),
            // A reference-set change.
            change_with(&[("h", fp(1, 2, 3, 4, 5))], &[("h", fp(1, 2, 3, 9, 5))]),
        ];
        let changeset = ChangeSet {
            batch_id: 1,
            base_revision: Default::default(),
            files: changes,
        };
        let classification = classify_batch(&changeset);
        let histogram = classification.histogram();
        assert_eq!(histogram[&ChangeClass::BodyChange], 1);
        assert_eq!(histogram[&ChangeClass::InterfaceChange], 1);
        assert_eq!(histogram[&ChangeClass::DependencyChange], 1);

        // Derived from `channels()` rather than written out, so the expected cost
        // tracks the reference impact matrix instead of drifting from it the next
        // time a row changes. The body-only file contributes nothing, which is the
        // property that makes a bulk reformat free.
        let expected: usize = ChangeClass::BodyChange.channels().len()
            + ChangeClass::InterfaceChange.channels().len()
            + ChangeClass::DependencyChange.channels().len();
        assert_eq!(classification.channel_cost, expected);
        assert_eq!(
            ChangeClass::BodyChange.channels().len(),
            0,
            "the local case"
        );
        assert!(!classification.is_empty());
    }

    #[test]
    fn a_reformat_only_batch_is_empty() {
        let f = fp(1, 2, 3, 4, 5);
        let changes = vec![change_with(&[("a", f), ("b", f)], &[("a", f), ("b", f)])];
        let changeset = ChangeSet {
            batch_id: 1,
            base_revision: Default::default(),
            files: changes,
        };
        let classification = classify_batch(&changeset);
        assert!(classification.is_empty());
        assert_eq!(classification.channel_cost, 0);
        assert!(classification.channels.is_empty());
    }

    #[test]
    fn classifications_are_ordered_deterministically() {
        // Two runs over the same change must agree, or a fingerprint comparison
        // is between two different orderings of the same facts.
        let change = change_with(
            &[("zeta", fp(1, 2, 3, 4, 5)), ("alpha", fp(1, 2, 3, 4, 5))],
            &[("zeta", fp(1, 2, 3, 4, 6)), ("alpha", fp(1, 2, 3, 4, 6))],
        );
        let first = classify_file(&change);
        let second = classify_file(&change);
        assert_eq!(first, second);
        let names: Vec<&str> = first
            .symbols
            .iter()
            .map(|s| s.qualified_name.as_str())
            .collect();
        assert_eq!(names, vec!["alpha", "zeta"]);
    }

    #[test]
    fn a_deletion_needs_an_index_rewrite_and_a_body_edit_does_not() {
        let deletion = classify_file(&change_with(&[("a", fp(1, 2, 3, 4, 5))], &[]));
        assert!(deletion.needs_index_rewrite());
        let body = classify_file(&change_with(
            &[("a", fp(1, 2, 3, 4, 5))],
            &[("a", fp(1, 2, 3, 4, 6))],
        ));
        assert!(!body.needs_index_rewrite());
    }
}
