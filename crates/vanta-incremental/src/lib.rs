//! Change batching, Merkle state and the delta engine.
//!
//! Everything here answers one question: *given that some files changed, what
//! else could be stale?* The answer has to be proportional to the change rather
//! than to the repository, which is why the pieces are separate:
//!
//! - [`merkle`] names the files that moved, in time proportional to the change.
//! - [`changeset`] turns a burst of filesystem events into one batch.
//! - [`classifier`] decides how far each symbol's change reaches.
//! - [`delta`] assembles the whole batch into a transaction and commits it whole.
//!
//! Nothing in this crate touches storage or I/O. The store is authoritative and
//! lives in `vanta-index`; the engine's job is to decide what should be written.

pub mod changeset;
pub mod classifier;
pub mod delta;
pub mod merkle;

pub use changeset::{ChangeBatcher, ChangeSet, FileChange, FileEvent};
pub use classifier::{
    classify_batch, classify_file, classify_symbol_fingerprints, BatchClassification,
    FileClassification, SymbolClassification,
};
pub use delta::{
    ChangeRecord, DeltaEngine, DeltaTransaction, EdgeChange, ImpactFrontier, SymbolChange,
};
pub use merkle::{MerkleKind, MerkleNode, MerkleTree, PathChange};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::classifier::classify_batch;
    use crate::delta::DeltaEngine;
    use std::collections::BTreeMap;
    use vanta_core::fingerprint::FileFingerprint;
    use vanta_core::{ChangeClass, EntityId, Revision, SymbolFingerprint};

    fn fp(behavior: u64) -> SymbolFingerprint {
        SymbolFingerprint::new(1, 2, 3, 4, behavior)
    }

    fn change(
        path: &str,
        before: &[(&str, SymbolFingerprint)],
        after: &[(&str, SymbolFingerprint)],
    ) -> FileChange {
        let to_map = |pairs: &[(&str, SymbolFingerprint)]| {
            pairs
                .iter()
                .map(|(n, f)| (n.to_string(), *f))
                .collect::<BTreeMap<String, SymbolFingerprint>>()
        };
        FileChange::new(path, FileEvent::Modified)
            .with_fingerprints(
                Some(FileFingerprint::new(1, 1)),
                Some(FileFingerprint::new(2, 2)),
            )
            .with_symbols(to_map(before), to_map(after))
    }

    /// The whole pipeline: Merkle detects the change, the batcher batches it, the
    /// classifier sizes it, and the delta engine commits one revision.
    #[test]
    fn the_pipeline_turns_thirty_file_events_into_one_revision() {
        // The end-to-end property. A thirty-file refactor costs one revision and
        // one frontier, not thirty of each.
        let mut batcher = ChangeBatcher::new(300);
        for i in 0..30 {
            batcher.ingest(
                change(&format!("src/f{}.rs", i), &[("f", fp(5))], &[("f", fp(6))]),
                1_000 + i,
            );
        }
        assert!(batcher.is_due(1_300));
        let changeset = batcher.flush(None).expect("a batch");
        assert_eq!(changeset.len(), 30);

        let classification = classify_batch(&changeset);
        // Every symbol is body-only, so the batch costs nothing to propagate.
        assert!(
            classification.channels.is_empty(),
            "{:?}",
            classification.channels
        );
        assert_eq!(classification.channel_cost, 0);

        let mut engine = DeltaEngine::new();
        let ids: BTreeMap<String, EntityId> = changeset
            .files
            .iter()
            .map(|f| (f.path.clone(), EntityId::new(0, 1)))
            .collect();
        let transaction = engine.build(&changeset, &classification, &ids);
        assert_eq!(
            engine.commit(&transaction).expect("commit"),
            Revision::new(1)
        );
    }

    #[test]
    fn merkle_and_the_batcher_agree_on_which_files_moved() {
        // The two halves have to name the same paths, or the delta engine
        // classifies files the index never re-parsed.
        let before: BTreeMap<&str, u64> = [("src/a.rs", 1), ("src/b.rs", 2), ("src/c.rs", 3)]
            .into_iter()
            .collect();
        let after: BTreeMap<&str, u64> = [("src/a.rs", 1), ("src/b.rs", 9), ("src/c.rs", 3)]
            .into_iter()
            .collect();

        let old_tree = MerkleTree::build(before.iter().map(|(p, h)| (*p, *h)));
        let new_tree = MerkleTree::build(after.iter().map(|(p, h)| (*p, *h)));
        let modified = old_tree.modified(&new_tree);
        assert_eq!(modified, vec!["src/b.rs".to_string()]);

        let mut batcher = ChangeBatcher::new(300);
        for path in &modified {
            batcher.ingest(change(path, &[("f", fp(5))], &[("f", fp(6))]), 0);
        }
        let changeset = batcher.flush(None).expect("a batch");
        let names: Vec<&str> = changeset.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(names, vec!["src/b.rs"]);
    }

    #[test]
    fn a_reformat_produces_a_revision_but_no_escape() {
        // The most common save in a real editor: bytes move, nothing semantic
        // does. It still commits - the batch happened - but nothing outside the
        // file can be stale.
        let changeset = ChangeSet {
            batch_id: 1,
            base_revision: Revision::ZERO,
            files: vec![change("src/a.rs", &[("f", fp(5))], &[("f", fp(5))])],
        };
        let classification = classify_batch(&changeset);
        assert!(classification.is_empty());

        let mut engine = DeltaEngine::new();
        let transaction = engine.build(&changeset, &classification, &BTreeMap::new());
        assert!(transaction.symbol_changes.is_empty());
        assert!(!transaction.impact.escapes());
        assert_eq!(
            engine.commit(&transaction).expect("commit"),
            Revision::new(1)
        );
    }

    #[test]
    fn a_signature_change_is_the_one_that_escapes() {
        // The mirror case: a parameter type is observable by every caller, so
        // the frontier reaches outside the file.
        let before = SymbolFingerprint::new(1, 2, 3, 4, 5);
        let after = SymbolFingerprint::new(1, 2, 9, 4, 5);
        let changeset = ChangeSet {
            batch_id: 1,
            base_revision: Revision::ZERO,
            files: vec![change(
                "src/auth.rs",
                &[("verify", before)],
                &[("verify", after)],
            )],
        };
        let classification = classify_batch(&changeset);
        assert_eq!(classification.histogram()[&ChangeClass::InterfaceChange], 1);

        let mut engine = DeltaEngine::new();
        let transaction = engine.build(&changeset, &classification, &BTreeMap::new());
        assert!(transaction.impact.escapes());
        assert!(!transaction.is_noop());
    }
}
