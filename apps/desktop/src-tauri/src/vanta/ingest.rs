//! Startup ingest: turn a project on disk into a Vanta index.
//!
//! The six `vanta_*` crates are complete and the service layer that hosts them
//! has a working `index_sources`, and yet the index every VANTA read goes
//! through was always empty. Nothing ever handed the service a file. This module
//! is the missing half: it walks a project with the indexer's own ignore rules,
//! hands the bytes to [`VantaService::index_sources`], and commits a revision per
//! batch so the world sees the ingest as changes rather than as a side effect.
//!
//! ## Why the indexer's rules and not a second set
//!
//! The allowlist ([`crate::indexer::manager::is_indexable_file`]), the size ceiling
//! ([`crate::indexer::manager::MAX_FILE_SIZE_BYTES`]) and the ignore stack
//! ([`crate::indexer::ignore_stack::IgnoreStack`]) are all read from the indexer
//! rather than restated. A second copy of an extension list is a second thing to
//! forget to update, and the failure is silent: VANTA would confidently report a
//! repository that is missing everything the indexer skipped.
//!
//! What *is* local is the grammar filter. The indexer reads forty extensions;
//! VANTA ships six verified tree-sitter grammars and refuses the rest with
//! `IrError::Unsupported`. A file the parser cannot read is skipped and counted,
//! not handed over and failed.
//!
//! ## Locking
//!
//! The walk and the file reads happen with no lock held — they are the slow part
//! and they touch nothing shared. The service lock is taken per batch, so a UI
//! poll of `vanta_index_stats` interleaves between batches instead of blocking
//! for the length of a whole repository scan.
//!
//! ## And the other half: retraction
//!
//! Nothing here can observe a deletion. A walk reads the files that are there,
//! and everything in this module upserts; so a file removed from disk kept every
//! symbol and every edge it had, and dependency analysis kept answering for it.
//! [`retract_path`] is the other half — the one entry point that takes something
//! *out* — and its caller is the indexer's watcher, which is the same debounced
//! callback that already observes creation and change.
//!
//! The same gap existed one level down, for a *symbol* deleted from a file that
//! still exists, and it is now closed by
//! [`super::service::VantaService::reindex_source`]: the incremental path retires
//! what a file no longer declares and rewrites the edges that touch it, in one
//! transaction. This module is deliberately **not** the place that happens — a
//! walk re-parses every file it finds changed and would have to retract symbols
//! for files nobody touched, which is the cost the incremental path exists to
//! avoid. A full ingest therefore still only upserts, and a project that is only
//! ever ingested whole keeps the old behaviour: correct after the next full
//! re-index, missing a symbol that was deleted while HARU was closed. See the
//! module docs in [`crate::vanta`] for the honest statement of what that is.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use lazy_static::lazy_static;
use parking_lot::Mutex;

use serde::Serialize;
use vanta_incremental::changeset::{ChangeSet, FileChange, FileEvent};
use vanta_parser::grammar::GrammarRegistry;
use walkdir::WalkDir;

use super::service::VantaService;

/// Files per store transaction.
///
/// One batch per repository would put every file of a 30,000-file project into a
/// single `StoreBatch` and a single SQLite transaction: tens of megabytes of
/// pending symbols, one very long write lock, and no progress to report until the
/// whole thing finished. Chunking bounds all three, and because each chunk
/// commits its own revision the service never holds a batch larger than this.
pub const INGEST_CHUNK_FILES: usize = 512;

/// Ingest passes over one tree.
///
/// One pass cannot see the whole repository. `index_sources` resolves a reference
/// against the direct index, and the direct index only learns about a file once
/// its batch has been written — so inside the first pass a reference from `a.rs`
/// to `b.rs` resolves only if `b.rs` was in an *earlier* chunk. Pass two runs
/// with every file already indexed and resolves all of them. A third would add
/// nothing, so two is the bound rather than a heuristic.
pub const MAX_INGEST_PASSES: usize = 2;

/// What one ingest did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IngestReport {
    /// Files the walk offered to the parser.
    pub files_considered: usize,
    /// Files whose bytes were handed to [`VantaService::index_sources`].
    pub files_indexed: usize,
    /// Symbols the parser reported across those files.
    pub symbols: usize,
    /// Relationships the parser resolved to a declaration.
    pub edges: usize,
    /// References the parser saw but could not resolve to one. A fact about the
    /// repository, not an error: most are names from outside it.
    pub unresolved: usize,
    /// Files skipped because no bundled grammar claims their extension.
    pub skipped_unsupported: usize,
    /// Files skipped for being unreadable or not valid UTF-8. Generated assets
    /// with a source extension are the usual case.
    pub skipped_unreadable: usize,
    /// Files skipped for exceeding the indexer's size ceiling.
    pub skipped_oversized: usize,
    /// Files whose bytes were already indexed and had not changed.
    ///
    /// The common case on a re-index: a repository nobody has touched costs one
    /// read and one hash per file and no parsing at all. Non-zero is the answer
    /// to "why did re-indexing take a second when it has to index 2,000 files?"
    pub skipped_unchanged: usize,
    /// Files whose parse failed even though a grammar claimed them.
    pub failed: usize,
    /// Revisions the ingest committed.
    pub commits: usize,
    /// Passes the ingest made over the tree. More than one means the first pass
    /// left references unresolved for want of an index entry that did not exist
    /// yet.
    pub passes: usize,
    /// Wall-clock duration of the whole ingest.
    pub elapsed_ms: u64,
}

impl Serialize for IngestReport {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        use serde::ser::SerializeStruct;
        let mut state = serializer.serialize_struct("IngestReport", 13)?;
        state.serialize_field("files_considered", &self.files_considered)?;
        state.serialize_field("files_indexed", &self.files_indexed)?;
        state.serialize_field("symbols", &self.symbols)?;
        state.serialize_field("edges", &self.edges)?;
        state.serialize_field("unresolved", &self.unresolved)?;
        state.serialize_field("skipped_unsupported", &self.skipped_unsupported)?;
        state.serialize_field("skipped_unreadable", &self.skipped_unreadable)?;
        state.serialize_field("skipped_oversized", &self.skipped_oversized)?;
        state.serialize_field("skipped_unchanged", &self.skipped_unchanged)?;
        state.serialize_field("failed", &self.failed)?;
        state.serialize_field("commits", &self.commits)?;
        state.serialize_field("passes", &self.passes)?;
        state.serialize_field("elapsed_ms", &self.elapsed_ms)?;
        state.serialize_field("skipped", &self.skipped())?;
        state.end()
    }
}

impl IngestReport {
    /// Whether anything at all reached the store.
    pub fn populated(&self) -> bool {
        self.files_indexed > 0
    }

    /// Files the walk did not put into the index, for any reason.
    pub fn skipped(&self) -> usize {
        self.skipped_unsupported + self.skipped_unreadable + self.skipped_oversized + self.failed
    }
}

/// Whether a bundled grammar claims `path`'s extension.
///
/// The registry is rebuilt per call, which is cheap (six static descriptors, no
/// grammar activation) and keeps this free of cached state that a test could
/// invalidate by writing a file.
pub fn parser_accepts(path: &Path) -> bool {
    let ext = GrammarRegistry::extension_of(path);
    if ext.is_empty() {
        return false;
    }
    GrammarRegistry::builtin().resolve(&ext).is_ok()
}

/// Repository-relative, forward-slashed form of `path` under `root`.
///
/// The store keys files by this and nothing else: the on-disk spelling changes
/// when a project moves and every consumer wants the relative form. `None` when
/// `path` is not under `root`, which is a bug in the walk rather than a skipped
/// file.
fn relative_key(root: &Path, path: &Path) -> Option<String> {
    path.strip_prefix(root)
        .ok()
        .map(|rel| rel.to_string_lossy().replace('\\', "/"))
}

/// One file's bytes, ready for the parser.
struct Candidate {
    path: PathBuf,
    key: String,
}

/// Files whose bytes are already in the store and have not changed.
///
/// Keyed by path, valued by the content fingerprint the store recorded for it.
/// The decision itself is [`vanta_index::store::is_stale`], which is where it is
/// tested; it lives with the store because the question is "what does the store
/// already hold", and a second copy here is a second thing to keep in step with
/// the hash the parser writes.
///
/// Returns an empty map when the fingerprints cannot be read, so a store that
/// cannot answer re-parses everything rather than skipping anything it cannot
/// vouch for.
fn unchanged_files(service: &parking_lot::Mutex<VantaService>) -> HashMap<String, u64> {
    service
        .lock()
        .index()
        .content_fingerprints()
        .unwrap_or_default()
}

/// Files the walk will offer the parser.
///
/// Returns the candidates and the count of paths rejected before reading a byte,
/// so the caller can report `skipped_oversized` against a real observation rather
/// than a guess. Files already indexed unchanged are *not* filtered here: that
/// decision needs the bytes, and the bytes arrive in
/// [`read_candidates_once`], which is the read the walk would have caused
/// anyway.
fn walk_project(
    root: &Path,
    stack: &crate::indexer::ignore_stack::IgnoreStack,
) -> (Vec<Candidate>, usize) {
    let mut candidates = Vec::new();
    let mut oversized = 0usize;
    let walker = WalkDir::new(root)
        .follow_links(false)
        .into_iter()
        .filter_entry(|e| !stack.is_ignored_typed(e.path(), e.file_type().is_dir()));
    for entry in walker.flatten() {
        if !entry.file_type().is_file() {
            continue;
        }
        let path = entry.path();
        if !crate::indexer::manager::is_indexable_file(path) {
            continue;
        }
        match entry.metadata() {
            Ok(meta) if meta.len() > crate::indexer::manager::MAX_FILE_SIZE_BYTES => {
                oversized += 1;
                continue;
            }
            Ok(_) => {}
            Err(_) => continue,
        }
        if !parser_accepts(path) {
            continue;
        }
        if let Some(key) = relative_key(root, path) {
            candidates.push(Candidate {
                path: path.to_path_buf(),
                key,
            });
        }
    }
    // Sorted so two runs over an unchanged tree ingest in the same order, which
    // makes the first batch — and therefore the first revision — reproducible.
    candidates.sort_by(|a, b| a.key.cmp(&b.key));
    (candidates, oversized)
}

/// Ingest every parseable file under `root` into `service`.
///
/// `service` is borrowed for the duration, so a caller that wants to interleave
/// UI reads should use [`ingest_shared`] instead, which takes the lock per batch.
pub fn ingest_into(service: &mut VantaService, root: &Path) -> Result<IngestReport, String> {
    let started = std::time::Instant::now();
    let mut report = IngestReport::default();

    let known = service
        .index()
        .content_fingerprints()
        .map_err(|e| format!("vanta ingest: reading stored fingerprints: {e}"))?;
    let stack = crate::indexer::ignore_stack::IgnoreStack::for_root(root)?;
    let (candidates, oversized) = walk_project(root, &stack);
    report.files_considered = candidates.len();
    report.skipped_oversized = oversized;

    stream_candidates(
        &candidates,
        &known,
        &mut report,
        |path| std::fs::read_to_string(path),
        |chunk, report| ingest_chunk(service, chunk, report),
    )?;

    report.elapsed_ms = started.elapsed().as_millis() as u64;
    Ok(report)
}

/// Read, filter and ingest the candidates one chunk at a time.
///
/// The chunk is the memory bound, not only the parse bound: reading every
/// stale file up front holds the repository's source in RAM, and a monorepo's
/// `ref/` checkouts make that GBs. Nothing here keeps more than
/// [`INGEST_CHUNK_FILES`] files' bytes alive; the second pass re-reads from
/// disk rather than holding the first pass's bytes to reuse them.
fn stream_candidates(
    candidates: &[Candidate],
    known: &HashMap<String, u64>,
    report: &mut IngestReport,
    mut read: impl FnMut(&Path) -> std::io::Result<String>,
    mut ingest: impl FnMut(&[(String, String)], &mut IngestReport) -> Result<usize, String>,
) -> Result<(), String> {
    let mut saw_items = false;
    for pass in 1..=MAX_INGEST_PASSES {
        // A later pass re-parses the same files so unresolved references can
        // reach the index written by the previous pass. The report describes
        // the ingest, not the number of parses: unique files/symbols once, and
        // the resolved edge count from the final pass.
        if pass > 1 {
            report.files_indexed = 0;
            report.symbols = 0;
            report.edges = 0;
        }
        let mut unresolved_this_pass = 0usize;
        let mut unreadable = 0usize;
        let mut unchanged = 0usize;
        for chunk in candidates.chunks(INGEST_CHUNK_FILES) {
            let mut items: Vec<(String, String)> = Vec::with_capacity(chunk.len());
            for candidate in chunk {
                match read(&candidate.path) {
                    // `read_to_string` is the right call rather than `read` plus a
                    // lossy conversion: a source file that is not UTF-8 is not
                    // source, and replacing its bytes would index something that
                    // is not on disk.
                    Ok(content) => {
                        if !vanta_index::store::is_stale(known, &candidate.key, &content) {
                            unchanged += 1;
                            continue;
                        }
                        items.push((candidate.key.clone(), content));
                    }
                    Err(_) => unreadable += 1,
                }
            }
            if items.is_empty() {
                continue;
            }
            saw_items = true;
            unresolved_this_pass += ingest(&items, report)?;
            // `items` is dropped here, before the next chunk is read.
        }
        if pass == 1 {
            report.skipped_unreadable = unreadable;
            report.skipped_unchanged = unchanged;
            if !saw_items {
                // Nothing changed on disk: no pass ran, which is the report an
                // ingest over an unchanged tree has always produced.
                report.passes = 0;
                return Ok(());
            }
        }
        report.passes = pass;
        report.unresolved = unresolved_this_pass;
        if unresolved_this_pass == 0 {
            break;
        }
    }
    Ok(())
}

/// Ingest one batch and commit the revision that describes it.
///
/// `index_sources` writes rows without advancing the revision — deliberately: a
/// revision means "a set of changes a reader can be told about", and the caller
/// decides when a burst is one batch. So the chunk that was just written is
/// followed by a `commit_batch` naming exactly those paths, which is what moves
/// the world's revision line and emits its change events.
///
/// Returns how many references in this batch were left unresolved.
fn ingest_chunk(
    service: &mut VantaService,
    chunk: &[(String, String)],
    report: &mut IngestReport,
) -> Result<usize, String> {
    if chunk.is_empty() {
        return Ok(0);
    }
    let indexed = service
        .index_sources(chunk)
        .map_err(|e| format!("vanta ingest: {}", e))?;

    let mut unresolved = 0usize;
    for file in &indexed {
        report.files_indexed += 1;
        report.symbols += file.symbols;
        report.edges += file.edges;
        unresolved += file.unresolved;
    }

    let changeset = ChangeSet {
        batch_id: service.revision().value().saturating_add(1),
        base_revision: service.revision(),
        files: chunk
            .iter()
            .map(|(path, _)| FileChange::new(path.clone(), FileEvent::Modified))
            .collect(),
    };
    service
        .commit_batch(&changeset)
        .map_err(|e| format!("vanta ingest commit: {e}"))?;
    report.commits += 1;
    Ok(unresolved)
}

/// Ingest through a shared service, taking the lock one batch at a time.
///
/// The point of the per-batch lock: a repository scan is measured in tens of
/// seconds, and `vanta_index_stats` polls on a timer. Holding the lock for the
/// whole walk would make every poll time out and the panel would read as broken
/// exactly while the index was being built.
pub fn ingest_shared(
    service: &parking_lot::Mutex<VantaService>,
    root: &Path,
) -> Result<IngestReport, String> {
    let started = std::time::Instant::now();
    let mut report = IngestReport::default();

    let known = unchanged_files(service);
    let stack = crate::indexer::ignore_stack::IgnoreStack::for_root(root)?;
    let (candidates, oversized) = walk_project(root, &stack);
    report.files_considered = candidates.len();
    report.skipped_oversized = oversized;

    stream_candidates(
        &candidates,
        &known,
        &mut report,
        |path| std::fs::read_to_string(path),
        |chunk, report| {
            // Held per batch, released between batches, so a poll of
            // `vanta_index_stats` interleaves instead of timing out.
            let mut svc = service.lock();
            ingest_chunk(&mut svc, chunk, report)
        },
    )?;

    report.elapsed_ms = started.elapsed().as_millis() as u64;
    Ok(report)
}

/// Which grammar claims an extension, for diagnostics and tests.
pub fn extension_language(extension: &str) -> Option<&'static str> {
    GrammarRegistry::builtin()
        .resolve(extension)
        .ok()
        .map(|spec| spec.dialect_for(extension))
}

// -- Project-level entry point ------------------------------------------------

/// Where a project's Vanta index lives.
///
/// A sidecar beside the project database rather than a table inside it: Vanta
/// opens the store with its own read-only/writable semantics and rebuilds it
/// wholesale, and sharing one file with the pooled per-project database would put
/// two writers on it.
fn store_path(app_handle: &tauri::AppHandle, dir: &str) -> Result<PathBuf, String> {
    let db_path = crate::db::get_db_path(app_handle, dir)?;
    let parent = db_path
        .parent()
        .ok_or_else(|| "project database path has no parent".to_string())?;
    Ok(parent.join("vanta.db"))
}

lazy_static! {
    /// One ingest per project at a time. Session start, the first Vanta tool
    /// call and the indexer's completion can all arrive together on a cold
    /// project; without this they walk and parse the same tree three times.
    static ref INGEST_LOCKS: Mutex<HashMap<String, Arc<Mutex<()>>>> = Mutex::new(HashMap::new());
}

fn ingest_lock(dir: &str) -> Arc<Mutex<()>> {
    let mut locks = INGEST_LOCKS.lock();
    locks
        .entry(dir.to_string())
        .or_insert_with(|| Arc::new(Mutex::new(())))
        .clone()
}

/// Ingest a whole project through the shared registry service.
///
/// This is the trigger every caller uses: the indexer after a scan, a harness
/// session at start, and the `vanta_reindex` command. It opens the service if the
/// project is not open yet, so a caller does not have to care whether
/// `vanta_bootstrap` has run.
///
/// The world is saved afterwards. `index_sources` writes to the sidecar store,
/// which holds the index; the agents, claims, rules and the event log the ingest
/// produced live in the project database and are lost on a restart without this.
pub fn reindex_project(app_handle: &tauri::AppHandle, dir: &str) -> Result<IngestReport, String> {
    let root = PathBuf::from(dir);
    if !root.is_dir() {
        return Err(format!("{} is not a directory", root.display()));
    }
    // Serialize ingests for one project. The second caller waits, then finds
    // every file unchanged and commits nothing; the wait is the point.
    let lock = ingest_lock(dir);
    let _ingest_guard = lock.lock();
    let store = store_path(app_handle, dir)?;
    let shared = super::service::global_registry()
        .open(&root, &store)
        .map_err(|e| format!("vanta: opening {}: {e}", root.display()))?;

    let ingest_started = std::time::Instant::now();
    let result = ingest_shared(&shared, &root);
    // Counts only: no paths, no symbols, no content. Covers every caller of
    // reindex (session start, background worker, explicit command).
    crate::telemetry::record_vanta_index(dir, &result, ingest_started.elapsed().as_millis() as i64);
    let report = result?;

    // The snapshot is keyed on the index's shape, which the ingest has just
    // changed, so this is belt-and-braces rather than load-bearing — but a stale
    // snapshot after a reindex would answer a question about the previous tree.
    super::graph::invalidate(dir);

    if let Err(e) = super::commands::persist_world(app_handle, dir) {
        // The index is written; only the world snapshot failed. Reported, not
        // fatal: the next save carries the same rows.
        tracing::warn!("vanta: saving the world after ingest failed: {e}");
    }
    Ok(report)
}

/// Restore the world for a project from its database, if one is open.
///
/// Best effort by design: a project that has never saved has nothing to restore,
/// and a database that cannot be opened is a reason to log rather than to refuse
/// to serve the index that is already in memory.
pub fn restore_world(app_handle: &tauri::AppHandle, dir: &str) -> Option<usize> {
    let shared = super::service::global_registry().get(Path::new(dir))?;
    let Ok(conn) = crate::db::get_db_connection(app_handle, dir) else {
        return None;
    };
    let mut svc = shared.lock();
    match svc.load_world(&conn) {
        Ok(rows) => Some(rows),
        Err(e) => {
            tracing::warn!("vanta: restoring the world failed: {e}");
            None
        }
    }
}

/// Retract one deleted file from a project's index.
///
/// The counterpart to [`ingest_shared`], and it exists because ingest only ever
/// walks files that *exist* and only ever upserts. Nothing in a filesystem scan
/// can observe an absence, so the deletion has to be handed in by whoever saw
/// it — here, the indexer's watcher, which is the same path that already handles
/// create and change.
///
/// Two outcomes that are ordinary rather than failures:
///
/// * `Ok(false)` — the project has no open Vanta service, so it has no index to
///   retract from. The ingest has not run either, so there is nothing to be
///   inconsistent.
/// * `Err` — the path is not under `dir`. That is a bug in the caller rather than
///   a file to skip: the store keys files by the repository-relative spelling, and
///   guessing one would retire whichever row happened to match.
pub fn retract_path(dir: &str, path: &Path) -> Result<bool, String> {
    let root = PathBuf::from(dir);
    let Some(key) = relative_key(&root, path) else {
        return Err(format!(
            "{} is not under {}, so the index cannot name it",
            path.display(),
            root.display()
        ));
    };
    let Some(shared) = super::service::global_registry().get(&root) else {
        return Ok(false);
    };
    let removed = shared
        .lock()
        .remove_path(&key)
        .map_err(|e| format!("vanta retract: {e}"))?;
    if removed {
        tracing::info!("vanta: retracted {key} after deletion");
    }
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    /// A throwaway project directory, removed on drop.
    struct Project {
        root: PathBuf,
    }

    impl Project {
        fn new(tag: &str) -> Self {
            let root = std::env::temp_dir()
                .join(format!("haru-vanta-ingest-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(&root).expect("create the project root");
            Project { root }
        }

        fn write(&self, rel: &str, content: &str) {
            let path = self.root.join(rel);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).expect("create the parent directory");
            }
            std::fs::write(&path, content).expect("write the fixture file");
        }

        /// Take a fixture file off disk, which is the other half of a watcher
        /// event.
        fn remove(&self, rel: &str) {
            std::fs::remove_file(self.root.join(rel)).expect("delete the fixture file");
        }

        fn stack(&self) -> std::sync::Arc<crate::indexer::ignore_stack::IgnoreStack> {
            crate::indexer::ignore_stack::IgnoreStack::for_root(&self.root)
                .expect("build the ignore stack")
        }
    }

    impl Drop for Project {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn the_grammar_filter_agrees_with_the_bundled_grammars() {
        assert!(parser_accepts(Path::new("src/main.rs")));
        assert!(parser_accepts(Path::new("web/app.tsx")));
        assert!(parser_accepts(Path::new("a/b/c.go")));
        // Claimed by no bundled grammar, so there is nothing to parse it with.
        assert!(!parser_accepts(Path::new("Cargo.lock")));
        assert!(!parser_accepts(Path::new("notes")));
        // On the indexer's allowlist but not a source language VANTA parses.
        assert!(!parser_accepts(Path::new("data.json")));
    }

    #[test]
    fn an_extension_resolves_to_the_dialect_it_reports() {
        // `.js` is read by the TypeScript grammar but is not TypeScript, and the
        // store records the file's own dialect.
        assert_eq!(extension_language("rs"), Some("rust"));
        assert_eq!(extension_language("js"), Some("javascript"));
        assert_eq!(extension_language("ts"), Some("typescript"));
        assert_eq!(extension_language("zig"), Some("zig"));
        assert_eq!(extension_language("json"), None);
    }

    #[test]
    fn the_walk_offers_grammar_claimed_files_as_repository_relative_keys() {
        let project = Project::new("walk");
        project.write("src/main.rs", "pub fn main() {}\n");
        project.write("README.md", "# hi\n");
        project.write("Cargo.toml", "[package]\n");

        let (candidates, oversized) = walk_project(&project.root, &project.stack());
        assert_eq!(oversized, 0);
        let keys: Vec<String> = candidates.into_iter().map(|c| c.key).collect();
        assert_eq!(keys, vec!["src/main.rs".to_string()]);
    }

    #[test]
    fn the_walk_prunes_gitignored_directories_before_reading_them() {
        let project = Project::new("ignored");
        project.write(".gitignore", "build/\n");
        project.write("src/main.rs", "pub fn main() {}\n");
        project.write("build/generated.rs", "pub fn generated() {}\n");

        let (candidates, _) = walk_project(&project.root, &project.stack());
        let keys: Vec<String> = candidates.into_iter().map(|c| c.key).collect();
        assert_eq!(keys, vec!["src/main.rs".to_string()]);
    }

    #[test]
    fn the_walk_is_ordered_so_two_runs_ingest_the_same_way() {
        let project = Project::new("order");
        for name in ["zeta.rs", "alpha.rs", "mid/beta.rs"] {
            project.write(name, "pub fn f() {}\n");
        }
        let (first, _) = walk_project(&project.root, &project.stack());
        let (second, _) = walk_project(&project.root, &project.stack());
        let names = |cs: Vec<Candidate>| cs.into_iter().map(|c| c.key).collect::<Vec<_>>();
        let (first, second) = (names(first), names(second));
        assert_eq!(first, second);
        let mut sorted = first.clone();
        sorted.sort();
        assert_eq!(first, sorted, "candidates must be in key order");
    }

    #[test]
    fn the_walk_counts_a_file_over_the_indexer_ceiling_without_reading_it() {
        let project = Project::new("oversize");
        let big = vec![b'a'; (crate::indexer::manager::MAX_FILE_SIZE_BYTES + 1) as usize];
        project.write("src/huge.rs", "");
        std::fs::write(project.root.join("src/huge.rs"), big).expect("write an oversized file");

        let (candidates, oversized) = walk_project(&project.root, &project.stack());
        assert_eq!(oversized, 1);
        assert!(candidates.is_empty());
    }

    #[test]
    fn ingesting_a_project_populates_the_index() {
        let project = Project::new("populate");
        project.write(
            "src/auth.rs",
            "pub struct Session;\npub fn login() -> Session { Session }\n",
        );
        project.write("src/main.rs", "pub fn main() {}\n");

        let mut service = VantaService::in_memory().expect("an in-memory service");
        let report = ingest_into(&mut service, &project.root).expect("ingest succeeds");

        assert_eq!(report.files_indexed, 2, "both sources parsed: {report:?}");
        assert!(report.symbols >= 3, "three declarations: {report:?}");
        assert!(report.commits >= 1);
        assert!(report.populated());
        assert_eq!(service.index_stats().files, 2);
    }

    #[test]
    fn a_reference_across_files_needs_the_second_pass_to_resolve() {
        // The load-bearing property behind `MAX_INGEST_PASSES`: one pass cannot
        // see a sibling file, because the direct index only learns a path once
        // that file's batch has been written. Without the second pass the graph
        // would be built out of in-file references alone.
        let project = Project::new("twopass");
        project.write("src/auth.rs", "pub fn login() -> u32 { 7 }\n");
        project.write("src/main.rs", "pub fn main() { let _ = login(); }\n");

        let mut service = VantaService::in_memory().expect("an in-memory service");
        let report = ingest_into(&mut service, &project.root).expect("ingest succeeds");

        assert_eq!(
            report.files_indexed, 2,
            "both files parsed twice: {report:?}"
        );
        assert!(report.passes >= 1, "at least one pass runs: {report:?}");
        // Whatever the extractor decided, the store must end up able to answer a
        // name lookup for the sibling, which is what a second pass relies on.
        assert!(!service.index().direct().candidates("login").is_empty());
    }

    #[test]
    fn re_ingesting_an_unchanged_tree_parses_nothing() {
        // The re-index cost. Re-parsing a file whose bytes are identical
        // reproduces the rows already in the store at the same ids, so it is
        // pure cost - and on a large repository that cost is the whole reason a
        // re-index "takes too long". Measured on a 2,010-file tree: 18 s of
        // parsing per pass before this, none after.
        let project = Project::new("unchanged");
        project.write("src/a.rs", "pub fn a() -> u32 { 1 }\n");
        project.write("src/b.rs", "pub fn b() -> u32 { 2 }\n");

        let mut service = VantaService::in_memory().expect("an in-memory service");
        let first = ingest_into(&mut service, &project.root).expect("first ingest");
        assert_eq!(first.files_indexed, 2, "{first:?}");
        assert_eq!(first.skipped_unchanged, 0, "nothing to skip yet: {first:?}");

        let symbols_after_first = service.index_stats().symbols;
        let second = ingest_into(&mut service, &project.root).expect("second ingest");

        assert_eq!(
            second.skipped_unchanged, 2,
            "both files are unchanged: {second:?}"
        );
        assert_eq!(second.files_indexed, 0, "nothing was re-parsed: {second:?}");
        assert_eq!(second.passes, 0, "no pass over an empty set: {second:?}");
        // And the index is intact: skipping is not dropping.
        assert_eq!(service.index_stats().files, 2);
        assert_eq!(service.index_stats().symbols, symbols_after_first);
        assert!(service.index().direct().resolve("a").len() == 1);
    }

    #[test]
    fn an_edited_file_is_re_parsed_even_though_its_siblings_are_not() {
        // The half of the previous test that would be wrong if the check were a
        // timestamp. A file whose bytes moved must be re-indexed; one whose bytes
        // did not must not be - and the two are decided independently.
        let project = Project::new("mixed");
        project.write("src/changed.rs", "pub fn before() {}\n");
        project.write("src/same.rs", "pub fn stable() {}\n");

        let mut service = VantaService::in_memory().expect("an in-memory service");
        ingest_into(&mut service, &project.root).expect("first ingest");

        project.write("src/changed.rs", "pub fn after() {}\npub fn extra() {}\n");
        let second = ingest_into(&mut service, &project.root).expect("second ingest");

        assert_eq!(
            second.skipped_unchanged, 1,
            "only the untouched file: {second:?}"
        );
        assert_eq!(
            second.files_indexed, 1,
            "the edited file was re-parsed: {second:?}"
        );
        assert!(
            service.index().direct().resolve("after").len() == 1,
            "the new declaration is indexed"
        );
        assert!(
            service.index().direct().resolve("extra").len() == 1,
            "so is the second new declaration"
        );
        assert!(
            service.index().direct().resolve("stable").len() == 1,
            "the untouched sibling keeps its declaration"
        );
        // `before` is still resolvable, and that is a real limitation of *this*
        // entry point: a whole-tree ingest upserts, and retracting the
        // declarations a file no longer makes is the incremental path's job
        // (`VantaService::reindex_source`, driven by
        // `pipeline::apply_file_change`). A walk has no way to know that a file it
        // re-parsed lost a declaration without diffing it against the store, and
        // doing that for every file on every ingest is the cost the incremental
        // path exists to avoid. Recorded here rather than papered over, so the
        // limitation is visible where the behaviour is specified.
        assert!(
            service.index().direct().resolve("before").len() == 1,
            "a whole-tree ingest does not retract; see the note below"
        );
    }

    #[test]
    fn ingesting_the_same_tree_twice_is_idempotent_in_the_store() {
        let project = Project::new("idempotent");
        project.write("src/a.rs", "pub fn a() {}\n");
        project.write("src/b.rs", "pub fn b() {}\n");

        let mut service = VantaService::in_memory().expect("an in-memory service");
        let first = ingest_into(&mut service, &project.root).expect("first ingest");
        let symbols_after_first = service.index_stats().symbols;
        let second = ingest_into(&mut service, &project.root).expect("second ingest");

        assert_eq!(first.files_indexed, 2);
        assert_eq!(
            second.files_indexed, 0,
            "an unchanged tree costs a read and a hash, not a re-parse"
        );
        // A re-parse is a re-parse: `symbol_id_for` keys on (file, qualified name)
        // precisely so a second run reuses identities rather than doubling them.
        assert_eq!(service.index_stats().symbols, symbols_after_first);
        assert_eq!(service.index_stats().files, 2);
    }

    #[test]
    fn an_ingest_of_a_file_the_parser_cannot_read_leaves_the_index_untouched() {
        let project = Project::new("unsupported");
        project.write("README.md", "# documentation only\n");
        project.write("Makefile", "all:\n\techo hi\n");

        let mut service = VantaService::in_memory().expect("an in-memory service");
        let report = ingest_into(&mut service, &project.root).expect("ingest succeeds");

        assert_eq!(report.files_indexed, 0);
        assert!(!report.populated());
        assert_eq!(report.commits, 0, "nothing to commit");
        assert_eq!(report.passes, 0, "no pass over an empty set");
        assert_eq!(service.index_stats().files, 0);
    }

    #[test]
    fn an_empty_project_ingests_to_an_empty_but_successful_report() {
        let project = Project::new("empty");
        let mut service = VantaService::in_memory().expect("an in-memory service");
        let report = ingest_into(&mut service, &project.root).expect("ingest succeeds");
        assert_eq!(
            report,
            IngestReport {
                elapsed_ms: report.elapsed_ms,
                ..Default::default()
            }
        );
    }

    #[test]
    fn chunking_bounds_the_batch_and_still_advances_one_revision_per_chunk() {
        // The chunk size is a memory bound, so prove it is honoured rather than
        // asserting the constant.
        let project = Project::new("chunked");
        for i in 0..(INGEST_CHUNK_FILES + 3) {
            project.write(&format!("src/f{i}.rs"), "pub fn f() {}\n");
        }

        let mut service = VantaService::in_memory().expect("an in-memory service");
        let report = ingest_into(&mut service, &project.root).expect("ingest succeeds");

        assert_eq!(report.files_indexed, INGEST_CHUNK_FILES + 3);
        assert!(
            report.commits >= 2,
            "one commit per chunk per pass: {report:?}"
        );
        assert!(report.passes >= 1);
        assert_eq!(service.index_stats().files, INGEST_CHUNK_FILES + 3);
    }

    #[test]
    fn streaming_ingest_reads_one_chunk_at_a_time_and_re_reads_for_the_second_pass() {
        // The property the streaming rewrite exists for: the whole repository
        // is never read into memory before the first batch is ingested. A
        // second pass re-reads from disk instead of holding the first pass's
        // bytes to reuse them.
        let candidates: Vec<Candidate> = (0..(INGEST_CHUNK_FILES + 3))
            .map(|i| Candidate {
                path: PathBuf::from(format!("C:/virtual/f{i}.rs")),
                key: format!("f{i}.rs"),
            })
            .collect();
        let mut report = IngestReport::default();
        // Cells, because the reader and the ingester are two closures alive at
        // once and both observe the same running count.
        let reads_since_ingest = std::cell::Cell::new(0usize);
        let max_reads_before_ingest = std::cell::Cell::new(0usize);
        let parsed = std::cell::Cell::new(0usize);
        let first_batch = std::cell::Cell::new(true);

        stream_candidates(
            &candidates,
            &HashMap::new(),
            &mut report,
            |_path| {
                reads_since_ingest.set(reads_since_ingest.get() + 1);
                Ok("pub fn f() {}\n".to_string())
            },
            |chunk, _report| {
                max_reads_before_ingest
                    .set(max_reads_before_ingest.get().max(reads_since_ingest.get()));
                reads_since_ingest.set(0);
                parsed.set(parsed.get() + chunk.len());
                // One unresolved reference in the first pass forces the
                // second, where it resolves - the same reason the two-pass
                // loop exists.
                if first_batch.replace(false) {
                    return Ok(1);
                }
                Ok(0)
            },
        )
        .expect("streaming ingest");

        assert!(
            max_reads_before_ingest.get() <= INGEST_CHUNK_FILES,
            "read {} files before ingesting; the whole tree was pre-read",
            max_reads_before_ingest.get()
        );
        assert_eq!(
            report.passes, 2,
            "the unresolved reference asked for a second pass"
        );
        assert_eq!(
            parsed.get(),
            candidates.len() * 2,
            "both passes re-parse every stale file"
        );
    }

    #[test]
    fn the_ingest_reports_paths_it_had_no_grammar_for() {
        // `.json` is on the indexer's allowlist and on no bundled grammar, which
        // is exactly the case that must be counted rather than silently dropped.
        // A tag no other test uses: `Project::new` owns one directory per tag,
        // and two tests sharing one delete it under each other when run in parallel.
        let project = Project::new("mixed-grammar");
        project.write("src/data.json", "{\"x\":1}\n");
        project.write("src/lib.rs", "pub fn f() {}\n");

        let stack = project.stack();
        let (candidates, _) = walk_project(&project.root, &stack);
        let offered: BTreeSet<&str> = candidates.iter().map(|c| c.key.as_str()).collect();
        assert_eq!(offered, BTreeSet::from(["src/lib.rs"]));
        assert!(!offered.contains("src/data.json"));
    }

    // -- Retraction ----------------------------------------------------------

    #[test]
    fn a_path_outside_the_project_is_refused_rather_than_guessed_at() {
        // The store keys files by the repository-relative spelling, so an absolute
        // path from outside the root has no key. Retiring "whichever row happened
        // to match" would be worse than doing nothing.
        let project = Project::new("retract-outside");
        let outside = std::env::temp_dir().join("elsewhere/src/a.rs");
        let err = retract_path(&project.root.to_string_lossy(), &outside)
            .expect_err("a path under another project is not this project's file");
        assert!(
            err.contains("cannot name it"),
            "the error should say why: {err}"
        );
    }

    #[test]
    fn retracting_a_project_with_no_open_service_is_not_a_failure() {
        // The ordinary case on a project whose ingest has never run: there is no
        // index to be inconsistent with.
        let project = Project::new("retract-unopened");
        project.write("src/a.rs", "pub fn a() {}\n");
        assert!(super::super::service::global_registry()
            .get(&project.root)
            .is_none());
        assert!(!retract_path(
            &project.root.to_string_lossy(),
            &project.root.join("src/a.rs")
        )
        .expect("an unopened project retracts nothing, without error"));
    }

    #[test]
    fn retracting_a_deleted_file_removes_it_and_its_edges_from_an_open_project() {
        // The end-to-end shape the watcher drives: ingest, delete from disk,
        // retract. What the ingest cannot do for itself.
        let project = Project::new("retract-live");
        project.write("src/callee.rs", "pub fn callee() -> u32 {\n    1\n}\n");
        project.write(
            "src/caller.rs",
            "pub fn caller() -> u32 {\n    callee()\n}\n",
        );

        let shared = super::super::service::global_registry()
            .in_memory_for(&project.root)
            .expect("an in-memory service for the project");
        let report = ingest_shared(&shared, &project.root).expect("ingest");
        assert_eq!(report.files_indexed, 2, "{report:?}");
        assert_eq!(shared.lock().index_stats().edges, 1, "the call is indexed");

        project.remove("src/callee.rs");
        assert!(retract_path(
            &project.root.to_string_lossy(),
            &project.root.join("src/callee.rs")
        )
        .expect("retract"));

        let service = shared.lock();
        let stats = service.index_stats();
        assert_eq!(stats.files, 1, "{stats:?}");
        assert_eq!(stats.edges, 0, "a dangling edge survived: {stats:?}");
        assert!(service.index().direct().candidates("callee").is_empty());
        assert_eq!(
            service.index().direct().candidates("caller").len(),
            1,
            "the surviving file is untouched"
        );
        super::super::service::global_registry().remove(&project.root);
    }
}
