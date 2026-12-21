//! The delta engine: one transaction per revision.
//!
//! A batch of changes is turned into a [`DeltaTransaction`] and committed
//! whole. Nothing observes a half-applied batch - which is what would make the
//! early-cutoff comparison meaningless, because it would be comparing a result
//! against a state that never existed.
//!
//! Two properties are load-bearing and tested directly:
//!
//! * **All or nothing.** A transaction that fails validation leaves the engine
//!   byte-identical, including its epochs. A partially-applied batch would
//!   corrupt the frontier for every later query.
//! * **Basing is checked.** A transaction built against an old revision is
//!   rejected rather than applied. Applying it would silently discard whatever
//!   was committed in between, and there is no way for the caller to notice.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use vanta_core::{
    ChangeClass, Channel, Domain, Edge, EntityAllocator, EntityId, EpochTable, Evidence, Revision,
    SymbolFingerprint, VantaError,
};

use crate::changeset::{ChangeSet, FileChange};
use crate::classifier::{BatchClassification, FileClassification, SymbolClassification};

/// One symbol's change, resolved to an id.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SymbolChange {
    pub symbol: EntityId,
    pub qualified_name: String,
    pub file: EntityId,
    pub class: ChangeClass,
    pub before: Option<SymbolFingerprint>,
    pub after: Option<SymbolFingerprint>,
}

impl SymbolChange {
    /// Whether this symbol's edges must be re-resolved.
    pub fn needs_edge_resolution(&self) -> bool {
        self.class.requires_edge_resolution()
    }

    pub fn is_removal(&self) -> bool {
        self.class == ChangeClass::Deleted
    }
}

/// One edge's change.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EdgeChange {
    pub edge: Edge,
    pub removed: bool,
}

impl EdgeChange {
    pub fn added(edge: Edge) -> Self {
        EdgeChange {
            edge,
            removed: false,
        }
    }
    pub fn removed(edge: Edge) -> Self {
        EdgeChange {
            edge,
            removed: true,
        }
    }
}

/// Everything a change did that could invalidate a derived result.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ImpactFrontier {
    pub files: BTreeSet<EntityId>,
    pub symbols: BTreeSet<EntityId>,
    /// The channels expanded to *reach* the frontier. Empty means nothing
    /// outside the changed files can be affected.
    pub channels_touched: BTreeSet<Channel>,
    /// Widest expansion reached. Zero means the frontier is the changed symbols
    /// themselves.
    pub depth: u32,
}

impl ImpactFrontier {
    pub fn is_empty(&self) -> bool {
        self.symbols.is_empty() && self.files.is_empty()
    }

    /// Whether anything outside the changed files may be stale.
    pub fn escapes(&self) -> bool {
        !self.channels_touched.is_empty()
    }

    pub fn merge(&mut self, other: &ImpactFrontier) {
        self.files.extend(other.files.iter().copied());
        self.symbols.extend(other.symbols.iter().copied());
        self.channels_touched
            .extend(other.channels_touched.iter().copied());
        self.depth = self.depth.max(other.depth);
    }
}

/// A batch staged for commit.
///
/// Building one mutates nothing. The engine validates the whole thing and then
/// applies it, which is what makes "all or nothing" a property of the type
/// rather than of the code path.
#[derive(Debug, Clone, PartialEq)]
pub struct DeltaTransaction {
    /// The revision the caller believes it is building against.
    pub base_revision: Revision,
    /// The revision this transaction will become.
    pub target_revision: Revision,
    pub batch_id: u64,
    pub file_changes: Vec<FileChange>,
    /// The file ids this transaction resolved, keyed by path.
    ///
    /// Carried rather than reconstructed. A symbol can only be attributed to a
    /// file by id, and the only ids that are correct are the ones the caller
    /// supplied plus the ones minted for genuinely new paths - anything derived
    /// from a vector position would alias the moment two paths hashed alike.
    pub file_ids: BTreeMap<String, EntityId>,
    pub symbol_changes: Vec<SymbolChange>,
    pub edge_changes: Vec<EdgeChange>,
    pub impact: ImpactFrontier,
    /// Domains whose epoch moves with this transaction.
    pub epoch_bumps: BTreeSet<Domain>,
}

impl DeltaTransaction {
    /// Whether the transaction does nothing.
    pub fn is_noop(&self) -> bool {
        self.file_changes.is_empty()
            && self.symbol_changes.is_empty()
            && self.edge_changes.is_empty()
    }

    /// Everything that needs to be notified, as domain names.
    pub fn affected_domains(&self) -> BTreeSet<Domain> {
        self.epoch_bumps.clone()
    }

    /// Symbols that need their edges re-resolved.
    pub fn symbols_needing_edges(&self) -> Vec<&SymbolChange> {
        self.symbol_changes
            .iter()
            .filter(|s| s.needs_edge_resolution())
            .collect()
    }
}

/// A committed change, kept so [`DeltaEngine::diff_since`] can answer "what
/// moved while you were working?".
///
/// This is deliberately *not* full history. Retaining every revision's edges
/// would mean an agent pinned to an old revision could still read that revision,
/// which is the MVCC the design defers. Keeping the log instead costs one row per
/// commit and answers the question the agent actually has.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChangeRecord {
    pub revision: Revision,
    pub path: String,
    pub file: Option<EntityId>,
    pub class: ChangeClass,
    pub symbols: Vec<String>,
}

impl ChangeRecord {
    pub fn affects_symbol(&self, qualified_name: &str) -> bool {
        self.symbols.iter().any(|s| s == qualified_name)
    }
}

/// Builds, validates and commits delta transactions.
#[derive(Debug, Clone)]
pub struct DeltaEngine {
    revision: Revision,
    epochs: EpochTable,
    history: Vec<ChangeRecord>,
    allocator: EntityAllocator,
    /// How many commits to keep in `history`. Bounded because it is the only
    /// unbounded thing in the engine.
    history_limit: usize,
}

impl Default for DeltaEngine {
    fn default() -> Self {
        DeltaEngine::new()
    }
}

impl DeltaEngine {
    pub fn new() -> Self {
        DeltaEngine {
            revision: Revision::ZERO,
            epochs: EpochTable::new(),
            history: Vec::new(),
            allocator: EntityAllocator::new(0),
            history_limit: 4096,
        }
    }

    pub fn revision(&self) -> Revision {
        self.revision
    }

    pub fn epochs(&self) -> &EpochTable {
        &self.epochs
    }

    pub fn history_len(&self) -> usize {
        self.history.len()
    }

    pub fn history(&self) -> &[ChangeRecord] {
        &self.history
    }

    /// Stage a transaction from a change set and its classification.
    ///
    /// Reads the engine for nothing but id allocation, so it can be called
    /// speculatively: a caller that decides not to commit has changed nothing
    /// observable. (A committed transaction names *candidate* symbol ids - the
    /// index is the authority on whether a qualified name keeps the id it had or
    /// adopts a new one, which is the only layer that can know.)
    ///
    /// A path with no id in `file_ids` is a new file, and gets a fresh one here.
    /// The id lands in `transaction.file_ids` so the caller can persist it.
    pub fn build(
        &mut self,
        changeset: &ChangeSet,
        classification: &BatchClassification,
        file_ids: &BTreeMap<String, EntityId>,
    ) -> DeltaTransaction {
        let mut transaction = DeltaTransaction {
            base_revision: changeset.base_revision,
            target_revision: changeset.base_revision.next(),
            batch_id: changeset.batch_id,
            file_changes: changeset.files.clone(),
            file_ids: BTreeMap::new(),
            symbol_changes: Vec::new(),
            edge_changes: Vec::new(),
            impact: ImpactFrontier::default(),
            epoch_bumps: BTreeSet::new(),
        };

        for file in &changeset.files {
            let file_id = match file_ids.get(&file.path) {
                Some(id) => *id,
                None => self.allocator.allocate(),
            };
            transaction.file_ids.insert(file.path.clone(), file_id);
            transaction.impact.files.insert(file_id);
            if let Some(file_class) = classification.file(&file.path) {
                for symbol in &file_class.symbols {
                    if symbol.class == ChangeClass::Unchanged {
                        continue;
                    }
                    let symbol_id = self.allocator.allocate();
                    transaction.symbol_changes.push(SymbolChange {
                        symbol: symbol_id,
                        qualified_name: symbol.qualified_name.clone(),
                        file: file_id,
                        class: symbol.class,
                        before: file.before.get(&symbol.qualified_name).copied(),
                        after: file.after.get(&symbol.qualified_name).copied(),
                    });
                    transaction.impact.symbols.insert(symbol_id);
                }
                transaction
                    .impact
                    .channels_touched
                    .extend(file_class.channels_touched());
                // An escape is at most one hop: a symbol's immediate dependents.
                if !file_class.channels_touched().is_empty() {
                    transaction.impact.depth = 1;
                }
            }
            // The domain a file belongs to is the one whose epoch moves with it.
            transaction
                .epoch_bumps
                .insert(Domain::new(domain_of(&file.path)));
        }

        transaction
    }

    /// Check a transaction without applying it.
    pub fn validate(&self, transaction: &DeltaTransaction) -> Result<(), VantaError> {
        // Basing. A transaction built against a revision other than the engine's
        // current one would silently overwrite whatever landed since.
        if transaction.base_revision != self.revision {
            return Err(VantaError::RevisionUnavailable {
                requested: transaction.base_revision.value(),
                current: self.revision.value(),
            });
        }
        if transaction.target_revision != self.revision.next() {
            return Err(VantaError::RevisionUnavailable {
                requested: transaction.target_revision.value(),
                current: self.revision.next().value(),
            });
        }

        // One entry per path. A duplicate would mean the same file changed twice
        // in one batch, so the second write would be computed against stale state.
        let mut seen = BTreeSet::new();
        for file in &transaction.file_changes {
            if !seen.insert(&file.path) {
                return Err(VantaError::internal(format!(
                    "transaction touches {} twice",
                    file.path
                )));
            }
        }

        // Every symbol must belong to a file this transaction carries. A symbol
        // attributed to a file nobody is changing means the caller resolved a
        // stale id, and applying it would retire or re-key a symbol that did not
        // actually change.
        let files: BTreeSet<EntityId> = transaction.file_ids.values().copied().collect();
        for symbol in &transaction.symbol_changes {
            if !files.contains(&symbol.file) {
                return Err(VantaError::internal(format!(
                    "symbol {} is attributed to file {} which the transaction does not carry",
                    symbol.qualified_name, symbol.file
                )));
            }
        }

        // A deletion must not carry an `after`, and a creation must not carry a
        // `before`. Either way the two disagree about which side exists.
        for symbol in &transaction.symbol_changes {
            match symbol.class {
                ChangeClass::Deleted if symbol.after.is_some() => {
                    return Err(VantaError::internal(format!(
                        "deleted symbol {} carries an after fingerprint",
                        symbol.qualified_name
                    )));
                }
                ChangeClass::Created if symbol.before.is_some() => {
                    return Err(VantaError::internal(format!(
                        "created symbol {} carries a before fingerprint",
                        symbol.qualified_name
                    )));
                }
                _ => {}
            }
        }

        Ok(())
    }

    /// Apply a transaction, or nothing at all.
    ///
    /// Validation runs to completion before any state is touched, so a failure
    /// leaves the engine exactly as it was.
    pub fn commit(&mut self, transaction: &DeltaTransaction) -> Result<Revision, VantaError> {
        self.validate(transaction)?;

        if transaction.is_noop() {
            // A no-op still advances the revision: the batch *was* observed, and
            // leaving the revision behind would make a later transaction appear
            // to be based on a state that never existed.
            self.revision = transaction.target_revision;
            return Ok(self.revision);
        }

        // Everything below this line must not fail.
        self.epochs
            .bump_all(transaction.epoch_bumps.iter().cloned());

        let revision = transaction.target_revision;
        for file in &transaction.file_changes {
            let file_id = transaction.file_ids.get(&file.path).copied();
            let symbols: Vec<String> = transaction
                .symbol_changes
                .iter()
                .filter(|s| Some(s.file) == file_id)
                .map(|s| s.qualified_name.clone())
                .collect();
            self.history.push(ChangeRecord {
                revision,
                path: file.path.clone(),
                file: file_id,
                class: file_class_of(&transaction.symbol_changes, &file.path),
                symbols,
            });
        }

        if self.history.len() > self.history_limit {
            let excess = self.history.len() - self.history_limit;
            self.history.drain(0..excess);
        }

        self.revision = revision;
        Ok(self.revision)
    }

    /// Commits strictly after `pinned`.
    ///
    /// This is what replaces full MVCC. An agent that planned against revision R
    /// asks what has moved since, and gets an answer that is both cheaper than
    /// retaining history and more useful than a frozen snapshot: it names the
    /// files and symbols that actually changed.
    pub fn diff_since(&self, pinned: Revision) -> &[ChangeRecord] {
        let cutoff = pinned.value();
        let start = self
            .history
            .partition_point(|record| record.revision.value() <= cutoff);
        &self.history[start..]
    }

    /// Whether anything has changed at all since `pinned`.
    pub fn is_stale_at(&self, pinned: Revision) -> bool {
        self.revision > pinned
    }

    /// A snapshot of the current epoch state, for a reader to record.
    pub fn epoch_snapshot(&self) -> vanta_core::EpochSnapshot {
        self.epochs.snapshot()
    }

    /// Whether a transaction would be accepted right now, without applying it.
    pub fn would_accept(&self, transaction: &DeltaTransaction) -> bool {
        self.validate(transaction).is_ok()
    }

    /// Discard history. The engine keeps its revision and epochs.
    pub fn clear_history(&mut self) {
        self.history.clear();
    }
}

/// A file's dominant class, for the change log.
///
/// A file with several symbols is recorded under the most severe class it
/// contains, because a reader asking "did this file change?" wants to know
/// whether anything beyond it could be stale.
fn file_class_of(symbols: &[SymbolChange], _path: &str) -> ChangeClass {
    symbols
        .iter()
        .map(|s| s.class)
        .fold(ChangeClass::Unchanged, |worst, class| {
            worst.max_severity(class)
        })
}

/// The domain a path belongs to: its first directory, or the repository root.
fn domain_of(path: &str) -> String {
    path.split('/')
        .next()
        .filter(|s| !s.is_empty() && *s != ".")
        .unwrap_or("root")
        .to_string()
}

/// Attach evidence to an edge at build time.
///
/// Exposed so the index can mint edges with the same rules the engine expects.
pub fn staged_edge(
    source: EntityId,
    target: EntityId,
    channel: Channel,
    evidence: Evidence,
    revision: Revision,
) -> EdgeChange {
    EdgeChange::added(Edge::new(source, target, channel, evidence, revision))
}

/// What a file classification contributes to a frontier.
pub fn classification_channels(file: &FileClassification) -> BTreeSet<Channel> {
    file.channels_touched()
}

/// Per-symbol classes for a file, for callers that want them separately.
pub fn classification_symbols(file: &FileClassification) -> &[SymbolClassification] {
    &file.symbols
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::changeset::FileEvent;
    use crate::classifier::classify_batch;
    use std::collections::BTreeMap;
    use vanta_core::fingerprint::FileFingerprint;

    fn fp(b: u64) -> SymbolFingerprint {
        SymbolFingerprint::new(1, 2, 3, 4, b)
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

    /// Staging helper that behaves like a real caller: ids are assigned once and
    /// remembered across batches, because a caller that re-derived an id from
    /// position would see a renamed file every time one was added.
    struct Caller {
        ids: BTreeMap<String, EntityId>,
        next: u32,
    }

    impl Caller {
        fn new() -> Self {
            Caller {
                ids: BTreeMap::new(),
                next: 1,
            }
        }

        fn stage(
            &mut self,
            engine: &mut DeltaEngine,
            changes: Vec<FileChange>,
        ) -> DeltaTransaction {
            for change in &changes {
                self.ids.entry(change.path.clone()).or_insert_with(|| {
                    let id = EntityId::new(0, self.next);
                    self.next += 1;
                    id
                });
            }
            let changeset = ChangeSet {
                batch_id: 1,
                base_revision: engine.revision(),
                files: changes,
            };
            let classification = classify_batch(&changeset);
            engine.build(&changeset, &classification, &self.ids)
        }
    }

    fn stage(engine: &mut DeltaEngine, changes: Vec<FileChange>) -> DeltaTransaction {
        let mut caller = Caller {
            ids: BTreeMap::new(),
            next: 1,
        };
        // One batch only, so a fresh caller assigns in order exactly as the older
        // helper did.
        for change in &changes {
            caller
                .ids
                .insert(change.path.clone(), EntityId::new(0, caller.next));
            caller.next += 1;
        }
        let changeset = ChangeSet {
            batch_id: 1,
            base_revision: engine.revision(),
            files: changes,
        };
        let classification = classify_batch(&changeset);
        engine.build(&changeset, &classification, &caller.ids)
    }

    #[test]
    fn a_commit_advances_the_revision_by_exactly_one() {
        let mut engine = DeltaEngine::new();
        let tx = stage(
            &mut engine,
            vec![change("src/a.rs", &[("f", fp(5))], &[("f", fp(6))])],
        );
        assert_eq!(engine.commit(&tx).expect("commit"), Revision::new(1));
        assert_eq!(engine.revision(), Revision::new(1));
    }

    #[test]
    fn epochs_move_for_touched_domains_and_not_for_others() {
        // The whole point of the epoch tier: an auth save must not invalidate a
        // context about the database layer.
        let mut engine = DeltaEngine::new();
        let tx = stage(
            &mut engine,
            vec![change(
                "src/auth/token.rs",
                &[("f", fp(5))],
                &[("f", fp(6))],
            )],
        );
        engine.commit(&tx).expect("commit");
        assert_eq!(engine.epochs().get(&Domain::new("src")), 1);
        assert_eq!(engine.epochs().get(&Domain::new("docs")), 0);
        assert!(!engine.epochs().is_stale(&EpochTable::new().snapshot()));
    }

    #[test]
    fn a_stale_transaction_is_rejected_rather_than_applied() {
        // Applying it would discard whatever was committed in between, and the
        // caller would have no way to notice.
        let mut engine = DeltaEngine::new();
        let first = stage(
            &mut engine,
            vec![change("src/a.rs", &[("f", fp(5))], &[("f", fp(6))])],
        );
        engine.commit(&first).expect("commit");

        let mut other = DeltaEngine::new();
        let stale = stage(
            &mut other,
            vec![change("src/b.rs", &[("g", fp(5))], &[("g", fp(6))])],
        );
        assert_eq!(stale.base_revision, Revision::ZERO);

        let err = engine.commit(&stale).expect_err("stale basing");
        assert!(matches!(err, VantaError::RevisionUnavailable { .. }));
        assert_eq!(
            engine.revision(),
            Revision::new(1),
            "the revision did not move"
        );
    }

    #[test]
    fn a_failed_commit_leaves_the_engine_untouched() {
        // All-or-nothing is the property a reader depends on when it compares a
        // cached result against a revision.
        let mut engine = DeltaEngine::new();
        let mut tx = stage(
            &mut engine,
            vec![change("src/a.rs", &[("f", fp(5))], &[("f", fp(6))])],
        );
        // A duplicate path is a validation failure partway through a real
        // transaction.
        tx.file_changes
            .push(change("src/a.rs", &[("f", fp(5))], &[("f", fp(6))]));

        let before_revision = engine.revision();
        let before_epochs = engine.epochs().get(&Domain::new("src"));
        let before_history = engine.history_len();

        assert!(engine.commit(&tx).is_err());
        assert_eq!(engine.revision(), before_revision);
        assert_eq!(engine.epochs().get(&Domain::new("src")), before_epochs);
        assert_eq!(engine.history_len(), before_history, "no partial history");
    }

    #[test]
    fn a_duplicate_path_is_rejected() {
        let mut engine = DeltaEngine::new();
        let mut tx = stage(
            &mut engine,
            vec![change("src/a.rs", &[("f", fp(5))], &[("f", fp(6))])],
        );
        tx.file_changes
            .push(change("src/a.rs", &[("f", fp(5))], &[("f", fp(6))]));
        assert!(engine.validate(&tx).is_err());
    }

    #[test]
    fn a_deleted_symbol_may_not_carry_an_after_fingerprint() {
        let mut engine = DeltaEngine::new();
        let mut tx = stage(&mut engine, vec![change("src/a.rs", &[("f", fp(5))], &[])]);
        if let Some(symbol) = tx.symbol_changes.first_mut() {
            symbol.after = Some(fp(5));
        }
        assert!(engine.validate(&tx).is_err());
    }

    #[test]
    fn a_created_symbol_may_not_carry_a_before_fingerprint() {
        let mut engine = DeltaEngine::new();
        let mut tx = stage(&mut engine, vec![change("src/a.rs", &[], &[("f", fp(5))])]);
        if let Some(symbol) = tx.symbol_changes.first_mut() {
            symbol.before = Some(fp(5));
        }
        assert!(engine.validate(&tx).is_err());
    }

    #[test]
    fn a_body_only_batch_produces_an_empty_frontier() {
        // The complexity claim in one assertion: a change that touches no channel
        // cannot invalidate anything outside itself.
        let mut engine = DeltaEngine::new();
        let tx = stage(
            &mut engine,
            vec![change("src/a.rs", &[("f", fp(5))], &[("f", fp(6))])],
        );
        assert!(tx.impact.channels_touched.is_empty(), "{:?}", tx.impact);
        assert!(!tx.impact.escapes());
        assert_eq!(tx.impact.depth, 0);
    }

    #[test]
    fn an_interface_change_produces_a_channel_carrying_frontier() {
        let mut engine = DeltaEngine::new();
        let before = SymbolFingerprint::new(1, 2, 3, 4, 5);
        let after = SymbolFingerprint::new(1, 2, 9, 4, 5);
        let tx = stage(
            &mut engine,
            vec![change("src/a.rs", &[("f", before)], &[("f", after)])],
        );
        assert!(tx.impact.channels_touched.contains(&Channel::Callers));
        assert!(tx.impact.escapes());
        assert_eq!(tx.impact.depth, 1);
    }

    #[test]
    fn a_noop_transaction_still_advances_the_revision() {
        // The batch was observed; leaving the revision behind would make a later
        // transaction appear based on a state that never existed.
        let mut engine = DeltaEngine::new();
        let empty = ChangeSet {
            batch_id: 1,
            base_revision: Revision::ZERO,
            files: vec![],
        };
        let tx = engine.build(&empty, &classify_batch(&empty), &BTreeMap::new());
        assert!(tx.is_noop());
        assert_eq!(engine.commit(&tx).expect("commit"), Revision::new(1));
    }

    #[test]
    fn diff_since_names_what_moved_while_an_agent_worked() {
        // This is what replaces MVCC: the agent learns not just that it is
        // stale but *what* changed.
        let mut engine = DeltaEngine::new();

        let tx = stage(
            &mut engine,
            vec![change(
                "src/auth/token.rs",
                &[("verify", fp(5))],
                &[("verify", fp(6))],
            )],
        );
        engine.commit(&tx).expect("commit");
        let pinned = engine.revision();

        let tx = stage(
            &mut engine,
            vec![change(
                "src/db/pool.rs",
                &[("connect", fp(5))],
                &[("connect", fp(6))],
            )],
        );
        engine.commit(&tx).expect("commit");

        let moved = engine.diff_since(pinned);
        assert_eq!(moved.len(), 1, "{moved:?}");
        assert_eq!(moved[0].path, "src/db/pool.rs");
        assert!(moved[0].affects_symbol("connect"));
        assert!(!moved[0].affects_symbol("verify"));
        assert!(engine.is_stale_at(pinned));
    }

    #[test]
    fn diff_since_is_empty_when_nothing_moved() {
        let engine = DeltaEngine::new();
        assert!(engine.diff_since(Revision::ZERO).is_empty());
        assert!(!engine.is_stale_at(Revision::ZERO));
    }

    #[test]
    fn diff_since_from_a_future_revision_is_empty() {
        // A snapshot taken against a newer store than the engine has. Reading
        // it must not underflow into "everything changed".
        let mut engine = DeltaEngine::new();
        let tx = stage(
            &mut engine,
            vec![change("src/a.rs", &[("f", fp(5))], &[("f", fp(6))])],
        );
        engine.commit(&tx).expect("commit");
        assert!(engine.diff_since(Revision::new(999)).is_empty());
    }

    #[test]
    fn history_is_bounded() {
        // The only unbounded structure in the engine, so it is capped.
        let mut engine = DeltaEngine::new();
        engine.history_limit = 4;
        for i in 0..10 {
            let tx = stage(
                &mut engine,
                vec![change("src/a.rs", &[("f", fp(i))], &[("f", fp(i + 1))])],
            );
            engine.commit(&tx).expect("commit");
        }
        assert_eq!(engine.history_len(), 4);
    }

    #[test]
    fn would_accept_reports_validity_without_applying() {
        let mut engine = DeltaEngine::new();
        let tx = stage(
            &mut engine,
            vec![change("src/a.rs", &[("f", fp(5))], &[("f", fp(6))])],
        );
        assert!(engine.would_accept(&tx));
        engine.commit(&tx).expect("commit");
        assert!(
            !engine.would_accept(&tx),
            "the same transaction cannot be applied twice"
        );
    }

    #[test]
    fn a_new_path_gets_a_minted_id_the_caller_can_persist() {
        // The caller knows the ids of files it has already seen. A path it does
        // not know is new, and needs an id that ends up somewhere durable.
        let mut engine = DeltaEngine::new();
        let changeset = ChangeSet {
            batch_id: 1,
            base_revision: Revision::ZERO,
            files: vec![change("src/new.rs", &[], &[("f", fp(5))])],
        };
        let tx = engine.build(&changeset, &classify_batch(&changeset), &BTreeMap::new());
        let minted = tx.file_ids["src/new.rs"];
        assert_ne!(minted, EntityId::PRIMARY);
        assert_eq!(
            tx.symbol_changes[0].file, minted,
            "the symbol is attributed to its file"
        );
    }

    #[test]
    fn a_supplied_file_id_is_the_one_that_is_used() {
        let mut engine = DeltaEngine::new();
        let changeset = ChangeSet {
            batch_id: 1,
            base_revision: Revision::ZERO,
            files: vec![change("src/a.rs", &[("f", fp(5))], &[("f", fp(6))])],
        };
        let ids = BTreeMap::from([("src/a.rs".to_string(), EntityId::new(0, 4242))]);
        let tx = engine.build(&changeset, &classify_batch(&changeset), &ids);
        assert_eq!(tx.file_ids["src/a.rs"], EntityId::new(0, 4242));
    }

    #[test]
    fn a_symbol_attributed_to_a_file_the_transaction_does_not_carry_is_rejected() {
        // A stale id means the symbol is being retired or re-keyed by a change
        // that never happened.
        let mut engine = DeltaEngine::new();
        let mut tx = stage(
            &mut engine,
            vec![change("src/a.rs", &[("f", fp(5))], &[("f", fp(6))])],
        );
        tx.symbol_changes[0].file = EntityId::new(0, 9999);
        assert!(engine.validate(&tx).is_err());
    }

    #[test]
    fn the_history_record_names_the_file_the_caller_supplied() {
        // Two batches over two files, with ids remembered across batches. A
        // caller that derived ids from position would have both records claiming
        // file 1, and the second would look like it renamed the first.
        let mut engine = DeltaEngine::new();
        let mut caller = Caller::new();

        let tx = caller.stage(
            &mut engine,
            vec![change("src/a.rs", &[("f", fp(5))], &[("f", fp(6))])],
        );
        engine.commit(&tx).expect("commit");
        let tx = caller.stage(
            &mut engine,
            vec![change("src/b.rs", &[("g", fp(5))], &[("g", fp(6))])],
        );
        engine.commit(&tx).expect("commit");

        let history = engine.history();
        assert_eq!(history.len(), 2);
        assert_ne!(
            history[0].file, history[1].file,
            "each record names its own file"
        );
        assert!(history.iter().all(|r| r.file.is_some()));
        assert!(history[1].symbols.contains(&"g".to_string()));
    }

    #[test]
    fn a_file_with_no_symbols_is_still_a_file_change() {
        // A file whose content moved but which declares nothing - a manifest, a
        // lock file - is a real change even though no symbol changed. Treating it
        // as a no-op would leave its row stale forever.
        let mut engine = DeltaEngine::new();
        let tx = stage(&mut engine, vec![change("src/a.rs", &[], &[])]);
        assert!(tx.symbol_changes.is_empty());
        assert!(!tx.is_noop(), "the file change itself is the work");
        assert_eq!(engine.commit(&tx).expect("commit"), Revision::new(1));
    }

    #[test]
    fn clearing_history_leaves_the_revision_alone() {
        let mut engine = DeltaEngine::new();
        let tx = stage(
            &mut engine,
            vec![change("src/a.rs", &[("f", fp(5))], &[("f", fp(6))])],
        );
        engine.commit(&tx).expect("commit");
        engine.clear_history();
        assert_eq!(engine.history_len(), 0);
        assert_eq!(engine.revision(), Revision::new(1));
    }
}
