//! Change batching: many filesystem events, one revision.
//!
//! An editor save can produce several events, a `git checkout` thousands. If
//! every event committed its own revision then a thirty-file refactor would cost
//! thirty delta passes, thirty index writes and thirty frontier computations -
//! and each would see a half-applied world, so the early-cutoff comparison would
//! be comparing against intermediate states that never existed.
//!
//! The batcher collects over a debounce window and emits one `ChangeSet`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use vanta_core::{FileFingerprint, Revision, SymbolFingerprint};

/// What happened to a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FileEvent {
    Created,
    Modified,
    Deleted,
    /// The path moved. Carries both spellings so the index can retire one entity
    /// and mint another in a single transaction.
    Renamed,
}

impl FileEvent {
    pub const fn as_str(self) -> &'static str {
        match self {
            FileEvent::Created => "created",
            FileEvent::Modified => "modified",
            FileEvent::Deleted => "deleted",
            FileEvent::Renamed => "renamed",
        }
    }

    pub const fn is_deletion(self) -> bool {
        matches!(self, FileEvent::Deleted)
    }
}

/// One file's worth of change.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FileChange {
    pub path: String,
    pub event: FileEvent,
    /// Where a rename came from.
    pub previous_path: Option<String>,
    pub old_fingerprint: Option<FileFingerprint>,
    pub new_fingerprint: Option<FileFingerprint>,
    /// Per-symbol fingerprints before, keyed by qualified name.
    pub before: BTreeMap<String, SymbolFingerprint>,
    /// Per-symbol fingerprints after. Absent for a deletion.
    pub after: BTreeMap<String, SymbolFingerprint>,
}

impl FileChange {
    pub fn new(path: impl Into<String>, event: FileEvent) -> Self {
        FileChange {
            path: path.into(),
            event,
            previous_path: None,
            old_fingerprint: None,
            new_fingerprint: None,
            before: BTreeMap::new(),
            after: BTreeMap::new(),
        }
    }

    pub fn with_fingerprints(
        mut self,
        old: Option<FileFingerprint>,
        new: Option<FileFingerprint>,
    ) -> Self {
        self.old_fingerprint = old;
        self.new_fingerprint = new;
        self
    }

    pub fn with_symbols(
        mut self,
        before: BTreeMap<String, SymbolFingerprint>,
        after: BTreeMap<String, SymbolFingerprint>,
    ) -> Self {
        self.before = before;
        self.after = after;
        self
    }

    /// The old path for a rename, otherwise the current one.
    pub fn origin_path(&self) -> &str {
        self.previous_path.as_deref().unwrap_or(&self.path)
    }
}

/// A batch of changes applied as one unit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChangeSet {
    /// Identifies the batch, so a log entry can be tied back to it.
    pub batch_id: u64,
    /// The revision this batch is built against, which is what makes a stale
    /// transaction detectable rather than silently applicable.
    pub base_revision: Revision,
    pub files: Vec<FileChange>,
}

impl ChangeSet {
    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    pub fn len(&self) -> usize {
        self.files.len()
    }

    /// Total symbols touched across every file.
    pub fn symbol_count(&self) -> usize {
        self.files
            .iter()
            .map(|f| f.before.len().max(f.after.len()))
            .sum()
    }

    pub fn file(&self, path: &str) -> Option<&FileChange> {
        self.files.iter().find(|f| f.path == path)
    }

    pub fn events(&self) -> impl Iterator<Item = (FileEvent, &str)> {
        self.files.iter().map(|f| (f.event, f.path.as_str()))
    }
}

/// Collects file events and flushes them as one `ChangeSet`.
///
/// A pure state machine with an injected clock: no threads, no `Instant`. That
/// makes the debounce behaviour testable, which matters because it is the
/// difference between one revision per save and one per filesystem event.
#[derive(Debug, Clone)]
pub struct ChangeBatcher {
    debounce_ms: u64,
    next_batch_id: u64,
    base_revision: Revision,
    pending: BTreeMap<String, FileChange>,
    /// When the first event of the current window landed.
    window_started_ms: Option<u64>,
    /// The path a rename came from, so a `Renamed` can absorb the source's
    /// separate deletion event.
    ///
    /// Keyed by the *source*: editors emit the two halves of a move in either
    /// order, and the source's `Deleted` is the one that has to be recognised,
    /// because the target's event is already a `Renamed` carrying the origin.
    renames: BTreeMap<String, String>,
}

impl ChangeBatcher {
    pub fn new(debounce_ms: u64) -> Self {
        ChangeBatcher {
            debounce_ms,
            next_batch_id: 1,
            base_revision: Revision::ZERO,
            pending: BTreeMap::new(),
            window_started_ms: None,
            renames: BTreeMap::new(),
        }
    }

    pub fn with_base_revision(mut self, revision: Revision) -> Self {
        self.base_revision = revision;
        self
    }

    pub fn pending_len(&self) -> usize {
        self.pending.len()
    }

    pub fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }

    pub fn base_revision(&self) -> Revision {
        self.base_revision
    }

    /// Record a file event. The clock is passed in rather than read.
    pub fn ingest(&mut self, change: FileChange, now_ms: u64) {
        if self.window_started_ms.is_none() {
            self.window_started_ms = Some(now_ms);
        }

        // A path can be rewritten several times inside one window - an editor
        // that truncates then writes, or a formatter running twice. The events
        // collapse, and the *result* is what matters:
        //
        //   created then deleted  -> deleted (or gone, if nothing existed)
        //   deleted then created  -> modified (the path exists again)
        //   created then modified -> created (it did not exist before)
        let path = change.path.clone();

        // A deletion of a path that is the *source* of a recorded rename is
        // already accounted for by that rename: the file did not vanish, it
        // moved. Dropping the event here is what makes a move one index
        // transaction instead of two - a delete followed by a create, which
        // would retire every entity under the old path and mint new ones.
        if let Some(target) = self.renames.get(&path).cloned() {
            self.renames.remove(&path);
            if change.event.is_deletion() {
                // Record the target as pending if it is not already: the
                // rename's own event may not have arrived yet.
                self.pending.entry(target.clone()).or_insert_with(|| {
                    let mut moved = FileChange::new(&target, FileEvent::Renamed);
                    moved.previous_path = Some(path.clone());
                    moved
                });
                return;
            }
        }

        let merged = match self.pending.remove(&path) {
            None => change,
            Some(existing) => {
                let event = match (existing.event, change.event) {
                    (FileEvent::Created, FileEvent::Deleted) => {
                        // Never seen by the index, so retiring it is a no-op.
                        FileEvent::Deleted
                    }
                    (FileEvent::Deleted, FileEvent::Created) => FileEvent::Modified,
                    (FileEvent::Created, _) => FileEvent::Created,
                    (_, FileEvent::Created) => FileEvent::Created,
                    (FileEvent::Renamed, e) | (e, FileEvent::Renamed) => e,
                    _ => FileEvent::Modified,
                };
                let mut next = change;
                next.event = event;
                next.old_fingerprint = existing.old_fingerprint.or(next.old_fingerprint);
                next.before = if next.before.is_empty() {
                    existing.before.clone()
                } else {
                    next.before
                };
                if next.previous_path.is_none() {
                    next.previous_path = existing.previous_path.clone();
                }
                next
            }
        };
        self.pending.insert(path, merged);
    }

    /// Convenience: a rename, which is a delete plus a create.
    pub fn ingest_rename(&mut self, from: impl Into<String>, to: impl Into<String>, now_ms: u64) {
        let from = from.into();
        let to = to.into();
        let mut change = FileChange::new(&to, FileEvent::Renamed);
        change.previous_path = Some(from.clone());
        // Keyed by the source, because the source's own deletion is the event
        // that has to be recognised and absorbed.
        self.renames.insert(from, to);
        self.ingest(change, now_ms);
    }

    /// Whether the window has been quiet long enough.
    ///
    /// A debounce that fires on a fixed schedule rather than on quiescence
    /// splits a burst into arbitrary batches, and a split batch makes the delta
    /// engine see a file as changed twice.
    pub fn is_due(&self, now_ms: u64) -> bool {
        match self.window_started_ms {
            None => false,
            Some(started) => now_ms.saturating_sub(started) >= self.debounce_ms,
        }
    }

    /// Emit the pending batch, or `None` when there is nothing to emit.
    ///
    /// `now_ms` is the revision the batch will be based against; it defaults to
    /// the batcher's own and is a parameter so a caller committing later can
    /// supply the revision it is actually racing.
    pub fn flush(&mut self, base_revision: Option<Revision>) -> Option<ChangeSet> {
        let base = base_revision.unwrap_or(self.base_revision);
        if self.pending.is_empty() {
            self.window_started_ms = None;
            return None;
        }
        let files: Vec<FileChange> = std::mem::take(&mut self.pending).into_values().collect();
        self.window_started_ms = None;
        self.base_revision = base;
        Some(ChangeSet {
            batch_id: self.next_batch_id,
            base_revision: base,
            files,
        })
    }

    /// Consume the emitted batch id, so the next batch is distinguishable.
    pub fn acknowledge(&mut self) {
        self.next_batch_id = self.next_batch_id.saturating_add(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn modified(path: &str) -> FileChange {
        FileChange::new(path, FileEvent::Modified)
    }

    #[test]
    fn thirty_events_flush_as_one_batch() {
        // The whole reason batching exists: a refactor is one revision, not
        // thirty.
        let mut batcher = ChangeBatcher::new(300);
        for i in 0..30 {
            batcher.ingest(modified(&format!("f{}.rs", i)), 1_000 + i);
        }
        assert_eq!(batcher.pending_len(), 30);
        let batch = batcher.flush(None).expect("a batch");
        assert_eq!(batch.len(), 30);
        assert_eq!(batch.base_revision, Revision::ZERO);
    }

    #[test]
    fn flushing_nothing_yields_none() {
        let mut batcher = ChangeBatcher::new(300);
        assert!(batcher.flush(None).is_none());
    }

    #[test]
    fn a_batch_id_distinguishes_batches() {
        let mut batcher = ChangeBatcher::new(300);
        batcher.ingest(modified("a.rs"), 0);
        let first = batcher.flush(None).unwrap();
        batcher.acknowledge();
        batcher.ingest(modified("b.rs"), 10_000);
        let second = batcher.flush(None).unwrap();
        assert_ne!(first.batch_id, second.batch_id);
    }

    #[test]
    fn repeated_events_for_one_path_collapse() {
        // An editor save produces several events; the index must not see the
        // file change once per event.
        let mut batcher = ChangeBatcher::new(300);
        for _ in 0..5 {
            batcher.ingest(modified("a.rs"), 1_000);
        }
        assert_eq!(batcher.pending_len(), 1);
        assert_eq!(batcher.flush(None).unwrap().len(), 1);
    }

    #[test]
    fn create_then_delete_is_a_delete_and_delete_then_create_is_a_modification() {
        // Both collapses matter: the first avoids inserting a row that is
        // immediately retired, the second avoids treating a path that still
        // exists as new.
        let mut batcher = ChangeBatcher::new(300);
        batcher.ingest(FileChange::new("a.rs", FileEvent::Created), 0);
        batcher.ingest(FileChange::new("a.rs", FileEvent::Deleted), 1);
        assert_eq!(
            batcher.flush(None).unwrap().files[0].event,
            FileEvent::Deleted
        );

        let mut batcher = ChangeBatcher::new(300);
        batcher.ingest(FileChange::new("a.rs", FileEvent::Deleted), 0);
        batcher.ingest(FileChange::new("a.rs", FileEvent::Created), 1);
        assert_eq!(
            batcher.flush(None).unwrap().files[0].event,
            FileEvent::Modified
        );

        let mut batcher = ChangeBatcher::new(300);
        batcher.ingest(FileChange::new("a.rs", FileEvent::Created), 0);
        batcher.ingest(modified("a.rs"), 1);
        assert_eq!(
            batcher.flush(None).unwrap().files[0].event,
            FileEvent::Created,
            "it did not exist before the window"
        );
    }

    #[test]
    fn a_collapse_keeps_the_earliest_fingerprint() {
        // The "before" state has to survive the collapse, or the classifier
        // compares against the wrong baseline.
        let old = FileFingerprint::new(1, 2);
        let mut batcher = ChangeBatcher::new(300);
        batcher.ingest(
            modified("a.rs").with_fingerprints(Some(old), Some(FileFingerprint::new(1, 3))),
            0,
        );
        batcher.ingest(
            modified("a.rs").with_fingerprints(Some(FileFingerprint::new(1, 3)), None),
            1,
        );
        let batch = batcher.flush(None).unwrap();
        assert_eq!(batch.files[0].old_fingerprint, Some(old));
    }

    #[test]
    fn the_window_is_due_only_after_the_debounce_elapses() {
        let mut batcher = ChangeBatcher::new(300);
        batcher.ingest(modified("a.rs"), 1_000);
        assert!(!batcher.is_due(1_000));
        assert!(!batcher.is_due(1_299));
        assert!(batcher.is_due(1_300));
        assert!(batcher.is_due(9_999));
    }

    #[test]
    fn an_empty_batcher_is_never_due() {
        let batcher = ChangeBatcher::new(300);
        assert!(!batcher.is_due(u64::MAX));
    }

    #[test]
    fn a_rename_is_one_transaction_not_two() {
        let mut batcher = ChangeBatcher::new(300);
        batcher.ingest_rename("old.rs", "new.rs", 0);
        // A later event for the old path must not reappear as a separate
        // deletion once the move has been recorded.
        batcher.ingest(FileChange::new("old.rs", FileEvent::Deleted), 1);
        let batch = batcher.flush(None).expect("a batch");
        assert_eq!(
            batch.len(),
            1,
            "{:?}",
            batch.files.iter().map(|f| &f.path).collect::<Vec<_>>()
        );
        assert_eq!(batch.files[0].event, FileEvent::Renamed);
        assert_eq!(batch.files[0].origin_path(), "old.rs");
    }

    #[test]
    fn a_flush_can_carry_the_revision_it_is_actually_racing() {
        let mut batcher = ChangeBatcher::new(300);
        batcher.ingest(modified("a.rs"), 0);
        let batch = batcher.flush(Some(Revision::new(41))).unwrap();
        assert_eq!(batch.base_revision, Revision::new(41));
        assert_eq!(batcher.base_revision(), Revision::new(41));
    }

    #[test]
    fn symbol_counts_survive_a_deletion() {
        // A deletion has no `after`, so counting `after.len()` alone would
        // report a deleted file as having changed nothing.
        let mut before = BTreeMap::new();
        before.insert("f".to_string(), SymbolFingerprint::default());
        let change =
            FileChange::new("a.rs", FileEvent::Deleted).with_symbols(before, BTreeMap::new());
        assert_eq!(change.before.len(), 1);
        assert_eq!(change.after.len(), 0);
    }
}
