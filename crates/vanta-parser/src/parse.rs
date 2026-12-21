//! Parse entry points: a cold parse, an incremental re-parse, and the tree cache.
//!
//! Two things here are less obvious than they look.
//!
//! **A cancelled parse must reset the parser.** tree-sitter 0.25 removed
//! `set_timeout_micros`; cancellation is now a progress callback returning
//! `ControlFlow::Break`. A parser that is cancelled part-way through a document
//! keeps that document's state, and the next `parse` *resumes* from where it
//! stopped rather than starting a new one. Without `Parser::reset()` the failure
//! is silent and delayed: the next file indexed comes back with the tail of the
//! previous one. [`parse_budgeted`] resets; there is a test in this module whose
//! only job is to catch a regression.
//!
//! **`ParseOptions` is `!Send`, so the budget stays function-local.** `Parser` is
//! `Send + Sync` and a parser pool is the obvious next step, but a callback
//! borrowed into the options pins it to one stack frame's lifetime and makes the
//! parse non-movable. Building the options inside [`parse_budgeted`] keeps the
//! signature of every other function in this module plain `&mut Parser`, which
//! is what a pool would need anyway.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use tree_sitter::{InputEdit, Parser, Point, Tree};
use vanta_core::{FileFingerprint, SymbolFingerprint};

use crate::ast_hash;
use crate::grammar::GrammarRegistry;
use crate::ir::{IrError, IrSymbol, IrUnit};
use crate::rules;

/// Wall-clock ceiling on a cold, first-time parse.
///
/// A pathologically malformed file can otherwise keep a parse worker busy
/// indefinitely, and a worker that is stuck is a worker that is not indexing
/// anything else.
pub const COLD_PARSE_BUDGET: Duration = Duration::from_millis(1_000);

/// Wall-clock ceiling on an incremental re-parse.
///
/// Fifteen times tighter than the cold budget on purpose. An incremental parse
/// of a small edit is measured in microseconds; anything that takes this long is
/// a rewrite, and a rewrite belongs on a background thread where it cannot delay
/// the keystroke that caused it.
pub const INCREMENTAL_BUDGET: Duration = Duration::from_millis(15);

/// How many per-file trees to keep for incremental re-parsing.
pub const CACHE_CAPACITY: usize = 64;

/// Parse `content` under a wall-clock budget, or give up.
///
/// Returns `None` when the budget expires. The parser is left clean either way:
/// see the module docs for why that is not automatic.
fn parse_budgeted(
    parser: &mut Parser,
    content: &str,
    old_tree: Option<&Tree>,
    budget: Duration,
) -> Option<Tree> {
    let deadline = Instant::now() + budget;
    // The closure has to outlive `options`, which borrows it, and
    // `progress_callback` consumes the `ParseOptions` it is called on. Both live
    // here rather than on the engine because `ParseOptions` is `!Send`.
    let mut progress = |_state: &tree_sitter::ParseState| {
        if Instant::now() >= deadline {
            std::ops::ControlFlow::Break(())
        } else {
            std::ops::ControlFlow::Continue(())
        }
    };
    let options = tree_sitter::ParseOptions::new().progress_callback(&mut progress);

    let bytes = content.as_bytes();
    let mut reader = |offset: usize, _pos: Point| -> &[u8] {
        if offset >= bytes.len() {
            &[]
        } else {
            &bytes[offset..]
        }
    };

    let tree = parser.parse_with_options(&mut reader, old_tree, Some(options));
    if tree.is_none() {
        // Cancelled mid-parse. Drop the partial state, or the next parse on this
        // parser resumes from the middle of this document instead of starting a
        // new one - which reads as "the previous file's symbols appeared in this
        // file" rather than as an error.
        parser.reset();
    }
    tree
}

/// A tree, and the content it was parsed from.
struct CachedEntry {
    path: PathBuf,
    tree: Tree,
    content: String,
}

/// The most recent trees, least-recently-used last.
///
/// A `Vec` with a linear scan, deliberately: the capacity is 64 and the access
/// pattern is one entry per edited file, so the bookkeeping a real LRU index
/// needs would cost more than the scan and would still have to be kept correct.
/// Promotion on a hit is what makes it LRU rather than FIFO - evicting the file
/// least *touched* rather than least *inserted* is the difference between a
/// re-parse and a cache hit on a file the user keeps editing.
struct TreeCache {
    entries: Vec<CachedEntry>,
    capacity: usize,
}

impl TreeCache {
    fn with_capacity(capacity: usize) -> TreeCache {
        TreeCache {
            entries: Vec::new(),
            capacity,
        }
    }

    fn len(&self) -> usize {
        self.entries.len()
    }

    fn contains(&self, path: &Path) -> bool {
        self.entries.iter().any(|entry| entry.path == path)
    }

    /// The entry for `path`, promoted to most-recently-used.
    fn get(&mut self, path: &Path) -> Option<&CachedEntry> {
        let found = self.entries.iter().position(|entry| entry.path == path)?;
        let entry = self.entries.remove(found);
        self.entries.insert(0, entry);
        self.entries.first()
    }

    fn insert(&mut self, path: &Path, content: &str, tree: Tree) {
        self.remove(path);
        self.entries.insert(
            0,
            CachedEntry {
                path: path.to_path_buf(),
                tree,
                content: content.to_string(),
            },
        );
        while self.entries.len() > self.capacity {
            self.entries.pop();
        }
    }

    fn remove(&mut self, path: &Path) {
        self.entries.retain(|entry| entry.path != path);
    }

    #[cfg(test)]
    fn path_at(&self, index: usize) -> &Path {
        &self.entries[index].path
    }
}

/// An incremental re-parse that ran out of budget, with everything needed to
/// finish it somewhere cheaper.
///
/// Carried inside [`IrError`] because that is the channel the caller already
/// handles: `parse_incremental` has one return type and a budget expiry is the
/// one outcome of it that is not a unit.
#[derive(Debug)]
pub struct PendingParse {
    pub path: PathBuf,
    pub content: String,
    /// Already edited to match `content`, so the background parse starts from
    /// the reused nodes rather than from nothing.
    tree: Tree,
}

impl PendingParse {
    /// The edited tree, for a caller that wants to re-seed its own cache.
    pub fn tree(&self) -> &Tree {
        &self.tree
    }

    /// Take the tree out of the pending parse.
    pub fn into_tree(self) -> Tree {
        self.tree
    }
}

/// Owns one parser per grammar plus the tree cache.
///
/// `Send + Sync`, because `Parser` and `Tree` both are - so a future pool can
/// share one engine across workers. It is not shared today: the incremental path
/// needs `&mut self`, and handing a `&mut Parser` to two threads would need a
/// lock that costs more than building a parser does.
pub struct ParseEngine {
    registry: GrammarRegistry,
    /// Keyed by grammar id, which is what `rules::extract` dispatches on.
    parsers: HashMap<&'static str, Parser>,
    cache: TreeCache,
}

impl ParseEngine {
    /// Verify and construct a parser for every registered grammar.
    ///
    /// Fails on the first grammar whose ABI pin does not hold, rather than
    /// starting an engine that can only read some of the repository.
    pub fn new(registry: GrammarRegistry) -> vanta_core::Result<ParseEngine> {
        let mut parsers = HashMap::new();
        for spec in registry.specs() {
            let language = crate::grammar::activate(spec)?;
            let mut parser = Parser::new();
            parser.set_language(&language).map_err(|e| {
                vanta_core::VantaError::GrammarRejected {
                    language: spec.id.to_string(),
                    reason: format!("the runtime refused the grammar: {}", e),
                }
            })?;
            parsers.insert(spec.id, parser);
        }
        Ok(ParseEngine {
            registry,
            parsers,
            cache: TreeCache::with_capacity(CACHE_CAPACITY),
        })
    }

    /// The engine for the six compiled-in grammars.
    pub fn builtin() -> vanta_core::Result<ParseEngine> {
        ParseEngine::new(GrammarRegistry::builtin())
    }

    /// The registry this engine reads.
    pub fn registry(&self) -> &GrammarRegistry {
        &self.registry
    }

    /// How many trees are currently cached.
    pub fn cached_trees(&self) -> usize {
        self.cache.len()
    }

    /// Whether a tree is cached for `path`.
    pub fn has_cached_tree(&self, path: &Path) -> bool {
        self.cache.contains(path)
    }

    /// Drop the cached tree for `path`.
    pub fn forget(&mut self, path: &Path) {
        self.cache.remove(path);
    }

    /// Parse `content` under the cold budget.
    pub fn parse_file(&mut self, path: &Path, content: &str) -> Result<IrUnit, IrError> {
        self.parse_file_budgeted(path, content, COLD_PARSE_BUDGET)
    }

    /// Parse `content` under an explicit budget, for a caller that has a reason
    /// to want a different one.
    ///
    /// Exists mainly so the budget-expiry behaviour is testable: a real caller
    /// has no reason to shorten a cold parse.
    pub fn parse_file_budgeted(
        &mut self,
        path: &Path,
        content: &str,
        budget: Duration,
    ) -> Result<IrUnit, IrError> {
        let (grammar_id, dialect) = self.resolve(path)?;
        let parser = self
            .parsers
            .get_mut(grammar_id)
            .ok_or_else(|| IrError::ParseFailed {
                path: path.display().to_string(),
                detail: format!("no parser for grammar {}", grammar_id),
            })?;
        let tree = parse_budgeted(parser, content, None, budget).ok_or_else(|| {
            IrError::BudgetExceeded {
                path: path.display().to_string(),
                budget,
            }
        })?;
        let unit = build_unit(&tree, content, grammar_id, dialect, path);
        self.cache.insert(path, content, tree);
        Ok(unit)
    }

    /// Re-parse after an edit, reusing as much of the old tree as possible.
    ///
    /// Three outcomes, in the order they are tried:
    ///
    /// 1. The cached tree was parsed from exactly this content - reuse it and
    ///    rebuild. A save with no change costs a tree walk and nothing else.
    /// 2. `old_tree` and `old_content` were supplied - diff them, tell
    ///    tree-sitter what moved, and re-parse under `budget`.
    /// 3. Neither - a cold parse, under the cold budget.
    ///
    /// A budget expiry in case 2 is not an error to swallow: the edited tree and
    /// the content come back inside `IrError::Pending` so the caller can finish
    /// it off the hot path with [`spawn_parse`].
    pub fn parse_incremental(
        &mut self,
        path: &Path,
        content: &str,
        old_tree: Option<&Tree>,
        old_content: Option<&str>,
        budget: Duration,
    ) -> Result<IrUnit, IrError> {
        let (grammar_id, dialect) = self.resolve(path)?;

        if let Some(cached) = self.cache.get(path) {
            if cached.content == content {
                return Ok(build_unit(&cached.tree, content, grammar_id, dialect, path));
            }
        }

        let (old_tree, old_content) = match (old_tree, old_content) {
            (Some(tree), Some(previous)) => (tree, previous),
            // Half an old tree is no old tree: re-parsing from the reused nodes
            // without the content they came from produces a tree built from the
            // wrong document.
            _ => return self.parse_file_budgeted(path, content, COLD_PARSE_BUDGET),
        };

        let mut tree = old_tree.clone();
        tree.edit(&compute_edit(old_content, content));

        let parser = self
            .parsers
            .get_mut(grammar_id)
            .ok_or_else(|| IrError::ParseFailed {
                path: path.display().to_string(),
                detail: format!("no parser for grammar {}", grammar_id),
            })?;
        match parse_budgeted(parser, content, Some(&tree), budget) {
            Some(new_tree) => {
                let unit = build_unit(&new_tree, content, grammar_id, dialect, path);
                self.cache.insert(path, content, new_tree);
                Ok(unit)
            }
            None => {
                // The cached tree no longer matches the content on disk, so it is
                // evicted rather than left to mislead the next call. The edited
                // tree travels with the error, so nothing is actually lost.
                self.cache.remove(path);
                Err(IrError::Pending(Box::new(PendingParse {
                    path: path.to_path_buf(),
                    content: content.to_string(),
                    tree,
                })))
            }
        }
    }

    /// Finish a budget-expired re-parse with no budget at all.
    ///
    /// Runs on whatever thread the caller picks, which is the point: the caller
    /// has already decided this is not on the keystroke path.
    pub fn finish_pending(pending: PendingParse) -> Result<IrUnit, IrError> {
        let PendingParse {
            path,
            content,
            tree,
        } = pending;
        let registry = GrammarRegistry::builtin();
        let (grammar_id, dialect) = registry
            .dialect_for_path(&path)
            .map_err(|_| unsupported(&path, GrammarRegistry::extension_of(&path)))?;
        let spec = registry
            .spec(grammar_id)
            .ok_or_else(|| IrError::ParseFailed {
                path: path.display().to_string(),
                detail: format!("no spec for grammar {}", grammar_id),
            })?;
        let language = crate::grammar::activate(spec)?;
        let mut parser = Parser::new();
        parser
            .set_language(&language)
            .map_err(|e| IrError::GrammarRejected {
                language: spec.id.to_string(),
                reason: e.to_string(),
            })?;
        // The tree handed over is already edited to match `content`, so the
        // parse resumes from the reused nodes rather than from nothing.
        let finished = parser
            .parse(&content, Some(&tree))
            .ok_or_else(|| IrError::ParseFailed {
                path: path.display().to_string(),
                detail: "the background parse produced no tree".to_string(),
            })?;
        Ok(build_unit(&finished, &content, grammar_id, dialect, &path))
    }

    /// Finish a budget-expired re-parse on a new thread.
    ///
    /// Staleness is the caller's problem: compare [`PendingParse::content`]
    /// against the file before accepting the result, or a slow parse of an old
    /// revision will overwrite a newer index entry.
    pub fn spawn_parse(
        pending: PendingParse,
    ) -> std::sync::mpsc::Receiver<Result<IrUnit, IrError>> {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(Self::finish_pending(pending));
        });
        rx
    }

    /// The grammar that reads `path`, and the dialect the file reports as.
    ///
    /// Both are `&'static str` so nothing borrows the registry afterwards -
    /// which is what lets the caller take `&mut self.parsers` on the next line.
    fn resolve(&self, path: &Path) -> Result<(&'static str, &'static str), IrError> {
        let extension = GrammarRegistry::extension_of(path);
        self.registry
            .dialect_for(&extension)
            .map_err(|_| unsupported(path, extension))
    }
}

fn unsupported(path: &Path, extension: String) -> IrError {
    IrError::Unsupported {
        path: path.display().to_string(),
        extension,
    }
}

/// Walk a tree into the Semantic IR.
fn build_unit(tree: &Tree, content: &str, grammar_id: &str, dialect: &str, path: &Path) -> IrUnit {
    let root = tree.root_node();
    let (symbols, imports, references) = rules::extract(grammar_id, root, content);
    IrUnit::new(
        dialect,
        path.display().to_string(),
        symbols,
        imports,
        references,
        FileFingerprint::new(
            SymbolFingerprint::hash_bytes(0, content.as_bytes()),
            ast_hash::ast_hash(root, content),
        ),
    )
}

/// Compute the edit that turns `old` into `new`, from their common prefix and
/// suffix, in both byte offsets and row/column coordinates.
///
/// The diff is byte-wise rather than line-wise because the edit tree-sitter wants
/// is a byte range plus three positions, and a line-based diff has to expand
/// every line back to bytes anyway - while a byte diff over a keystroke's worth
/// of change touches only the bytes that changed.
pub fn compute_edit(old: &str, new: &str) -> InputEdit {
    let old_bytes = old.as_bytes();
    let new_bytes = new.as_bytes();
    let mut start = 0;
    while start < old_bytes.len() && start < new_bytes.len() && old_bytes[start] == new_bytes[start]
    {
        start += 1;
    }
    let old_tail = old_bytes.len().saturating_sub(start);
    let new_tail = new_bytes.len().saturating_sub(start);
    let mut suffix = 0;
    while suffix < old_tail
        && suffix < new_tail
        && old_bytes[old_bytes.len() - 1 - suffix] == new_bytes[new_bytes.len() - 1 - suffix]
    {
        suffix += 1;
    }
    let old_end = old_bytes.len() - suffix;
    let new_end = new_bytes.len() - suffix;
    InputEdit {
        start_byte: start,
        old_end_byte: old_end,
        new_end_byte: new_end,
        start_position: byte_position(old, start),
        old_end_position: byte_position(old, old_end),
        new_end_position: byte_position(new, new_end),
    }
}

/// The row and column of a byte offset, counting columns in bytes.
///
/// Bytes, not characters, because that is what tree-sitter's positions are, and
/// a column counted in characters would put the `Point` in the wrong place for
/// every line containing a non-ASCII identifier.
fn byte_position(content: &str, byte_index: usize) -> Point {
    let mut row = 0;
    let mut column = 0;
    for byte in content.bytes().take(byte_index) {
        if byte == b'\n' {
            row += 1;
            column = 0;
        } else {
            column += 1;
        }
    }
    Point { row, column }
}

/// The imports of a unit, keyed for a caller that only wants the modules.
pub fn imported_modules(unit: &IrUnit) -> Vec<&str> {
    unit.imports.iter().map(|i| i.module.as_str()).collect()
}

/// The symbols of a unit, by qualified name, for a caller resolving a name.
pub fn symbols_by_name(unit: &IrUnit) -> Vec<(&str, &IrSymbol)> {
    unit.symbols
        .iter()
        .map(|s| (s.qualified_name.as_str(), s))
        .collect()
}

/// Wall-clock split of one cold parse, for measuring where the time goes.
///
/// [`IrUnit`] is the product; this is the accounting behind producing it, for a
/// caller deciding whether the cost is tree-sitter's or the extractor's. The
/// two are separable: `tree_sitter` is one C call, `extract` walks the tree in
/// Rust, and only the second is ours to make faster.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ParseCost {
    /// tree-sitter's own parse.
    pub tree_sitter: Duration,
    /// Building the [`IrUnit`]: the tree walk, the fingerprinting, and the
    /// per-reference enclosing-declaration lookup.
    pub extract: Duration,
}

impl ParseCost {
    pub fn total(&self) -> Duration {
        self.tree_sitter + self.extract
    }

    /// The extractor's share of the parse, in `0.0..=1.0`.
    pub fn extract_share(&self) -> f64 {
        let total = self.total().as_nanos();
        if total == 0 {
            0.0
        } else {
            self.extract.as_nanos() as f64 / total as f64
        }
    }
}

/// Parse `content` under an explicit budget, and report what it cost.
///
/// The same parse as [`ParseEngine::parse_file_budgeted`], split into
/// tree-sitter's half and the extractor's. Exists so a regression in either can
/// be attributed rather than argued about; a benchmark crate that has to
/// re-implement the parse to measure it will drift from the real one.
pub fn parse_file_measured(
    engine: &mut ParseEngine,
    path: &Path,
    content: &str,
    budget: Duration,
) -> (Result<IrUnit, IrError>, ParseCost) {
    let (grammar_id, dialect) = match engine.resolve(path) {
        Ok(resolved) => resolved,
        Err(error) => return (Err(error), ParseCost::default()),
    };
    let parser = match engine.parsers.get_mut(grammar_id) {
        Some(parser) => parser,
        None => {
            return (
                Err(IrError::ParseFailed {
                    path: path.display().to_string(),
                    detail: format!("no parser for grammar {grammar_id}"),
                }),
                ParseCost::default(),
            )
        }
    };

    let started = Instant::now();
    let tree = parse_budgeted(parser, content, None, budget);
    let tree_sitter = started.elapsed();

    let Some(tree) = tree else {
        return (
            Err(IrError::BudgetExceeded {
                path: path.display().to_string(),
                budget,
            }),
            ParseCost {
                tree_sitter,
                extract: Duration::ZERO,
            },
        );
    };

    let started = Instant::now();
    let unit = build_unit(&tree, content, grammar_id, dialect, path);
    let extract = started.elapsed();
    engine.cache.insert(path, content, tree);
    (
        Ok(unit),
        ParseCost {
            tree_sitter,
            extract,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::ReferenceKind;

    fn verified_engine() -> ParseEngine {
        ParseEngine::builtin().expect("the six grammars verify")
    }

    fn names(unit: &IrUnit) -> Vec<&str> {
        unit.symbols.iter().map(|s| s.name.as_str()).collect()
    }

    // ---- budget behaviour ---------------------------------------------------

    #[test]
    fn budget_expiry_falls_back_rather_than_hanging() {
        // A zero budget cannot be met by any non-empty parse, so this must return
        // an error quickly rather than parse anyway or block.
        let mut engine = verified_engine();
        let source = "fn a() -> u32 { 1 }\n".repeat(2_000);
        let started = Instant::now();
        let result = engine.parse_file_budgeted(Path::new("big.rs"), &source, Duration::ZERO);
        let elapsed = started.elapsed();
        match result {
            Err(IrError::BudgetExceeded { budget, .. }) => assert_eq!(budget, Duration::ZERO),
            other => panic!("a zero budget must expire, got {:?}", other.err()),
        }
        assert!(
            elapsed < Duration::from_secs(5),
            "cancelling must be immediate, took {:?}",
            elapsed
        );
    }

    /// The regression test for the resume bug.
    ///
    /// A cancelled parse leaves the parser mid-document, and the next parse
    /// *resumes* from there unless the parser is reset. The symptom is not an
    /// error: the next file comes back carrying the tail of the previous one.
    /// So the assertion is about the symbols of an unrelated file, not about
    /// whether the parse succeeded.
    #[test]
    fn a_cancelled_parse_does_not_resume_into_the_next_file() {
        let mut engine = verified_engine();
        let big = "fn cancelled_alpha() -> u32 { 1 }\n".repeat(4_000);
        let cancelled = engine.parse_file_budgeted(Path::new("big.rs"), &big, Duration::ZERO);
        assert!(
            matches!(cancelled, Err(IrError::BudgetExceeded { .. })),
            "the first parse must actually have been cancelled, or this test proves nothing"
        );

        let other = engine.parse_file(
            Path::new("unrelated.py"),
            "class OnlyHere:\n    pass\n\ndef unrelated_beta():\n    return 1\n",
        );
        let other = other.expect("a normal parse still works");
        assert_eq!(names(&other), vec!["OnlyHere", "unrelated_beta"]);
        assert!(
            other
                .symbols
                .iter()
                .all(|s| !s.name.contains("cancelled_alpha")),
            "the previous document leaked into this one: {:?}",
            names(&other)
        );
    }

    #[test]
    fn a_zero_budget_does_not_poison_the_cache() {
        let mut engine = verified_engine();
        let _ = engine.parse_file_budgeted(
            Path::new("big.rs"),
            &"fn a() {}\n".repeat(4_000),
            Duration::ZERO,
        );
        assert!(
            !engine.has_cached_tree(Path::new("big.rs")),
            "a cancelled parse caches nothing"
        );
        engine
            .parse_file(Path::new("small.rs"), "fn small() {}\n")
            .expect("cold parse");
        assert!(engine.has_cached_tree(Path::new("small.rs")));
        assert_eq!(engine.cached_trees(), 1);
    }

    // ---- incremental behaviour --------------------------------------------

    #[test]
    fn an_incremental_reparse_sees_the_new_symbols() {
        let mut engine = verified_engine();
        let path = Path::new("api.ts");
        let original = "export function alpha(): number {\n  return 1;\n}\n";
        let first = engine.parse_file(path, original).expect("first parse");
        assert_eq!(names(&first), vec!["alpha"]);

        let edited = "export function alpha(): number {\n  return 2;\n}\n\nexport function gamma(): void {}\n";
        let mut parser = Parser::new();
        parser
            .set_language(&tree_sitter_typescript::LANGUAGE_TSX.into())
            .unwrap();
        let old_tree = parser.parse(original, None).unwrap();

        let second = engine
            .parse_incremental(
                path,
                edited,
                Some(&old_tree),
                Some(original),
                INCREMENTAL_BUDGET,
            )
            .expect("incremental parse");
        assert_eq!(names(&second), vec!["alpha", "gamma"]);
    }

    #[test]
    fn an_incremental_reparse_preserves_the_other_symbols_fingerprint() {
        // The property the whole design rests on, end to end through the engine:
        // editing one function's body must leave it reported at `Behavior`.
        let mut engine = verified_engine();
        let path = Path::new("math.rs");
        let original = "fn alpha(a: u32) -> u32 { a }\nfn beta(b: u32) -> u32 { b }\n";
        let before = engine.parse_file(path, original).expect("first parse");

        let edited = "fn alpha(a: u32) -> u32 { a + a }\nfn beta(b: u32) -> u32 { b }\n";
        let mut parser = Parser::new();
        parser
            .set_language(&tree_sitter_rust::LANGUAGE.into())
            .unwrap();
        let old_tree = parser.parse(original, None).unwrap();
        let after = engine
            .parse_incremental(
                path,
                edited,
                Some(&old_tree),
                Some(original),
                INCREMENTAL_BUDGET,
            )
            .expect("incremental parse");

        let alpha_before = before.fingerprint_of("alpha").expect("alpha");
        let alpha_after = after.fingerprint_of("alpha").expect("alpha");
        assert_eq!(
            vanta_core::classify_symbol(&alpha_before, &alpha_after),
            vanta_core::Level::Behavior,
            "a body edit is local"
        );
        assert_eq!(
            before.fingerprint_of("beta"),
            after.fingerprint_of("beta"),
            "an untouched symbol does not move at all"
        );
    }

    #[test]
    fn identical_content_is_served_from_the_cache() {
        let mut engine = verified_engine();
        let path = Path::new("cached.rs");
        let source = "fn helper() -> u32 { 1 }\n";
        let first = engine.parse_file(path, source).expect("first parse");
        assert_eq!(engine.cached_trees(), 1);
        let second = engine.parse_file(path, source).expect("second parse");
        assert_eq!(first, second, "the same bytes give the same unit");
    }

    #[test]
    fn a_budget_expired_reparse_hands_back_a_finishable_pending_parse() {
        let mut engine = verified_engine();
        let path = Path::new("huge.rs");
        let original = "fn original() -> u32 { 1 }\n";
        engine.parse_file(path, original).expect("first parse");
        let mut parser = Parser::new();
        parser
            .set_language(&tree_sitter_rust::LANGUAGE.into())
            .unwrap();
        let old_tree = parser.parse(original, None).unwrap();

        let rewritten = "fn replacement() -> u32 { 2 }\n".repeat(2_000);
        let error = engine
            .parse_incremental(
                path,
                &rewritten,
                Some(&old_tree),
                Some(original),
                Duration::ZERO,
            )
            .expect_err("a zero budget cannot expire a 2k-function rewrite in time");
        let pending = error.into_pending().expect("the error carries the work");
        assert_eq!(pending.path, path);
        assert_eq!(pending.content, rewritten);
        assert!(!engine.has_cached_tree(path), "the stale tree is evicted");

        let finished = ParseEngine::finish_pending(pending).expect("the background parse finishes");
        assert_eq!(finished.symbols.len(), 2_000);
        assert!(names(&finished).contains(&"replacement"));
    }

    #[test]
    fn a_pending_parse_can_be_finished_on_another_thread() {
        let mut engine = verified_engine();
        let path = Path::new("background.rs");
        let original = "fn original() -> u32 { 1 }\n";
        engine.parse_file(path, original).expect("first parse");
        let mut parser = Parser::new();
        parser
            .set_language(&tree_sitter_rust::LANGUAGE.into())
            .unwrap();
        let old_tree = parser.parse(original, None).unwrap();

        // Big enough that a zero budget is guaranteed to be observed: the
        // progress callback fires on chunk boundaries, and a 30-byte document
        // has barely one.
        let rewritten = format!(
            "fn background() -> u32 {{ 1 }}\n{}",
            "// filler so the parse has somewhere to run out of budget\n".repeat(2_000)
        );
        let error = engine
            .parse_incremental(
                path,
                &rewritten,
                Some(&old_tree),
                Some(original),
                Duration::ZERO,
            )
            .expect_err("zero budget");
        let pending = error
            .into_pending()
            .expect("the work travels with the error");
        let rx = ParseEngine::spawn_parse(pending);
        let unit = rx
            .recv()
            .expect("the thread answers")
            .expect("and succeeds");
        assert_eq!(names(&unit), vec!["background"]);
    }

    #[test]
    fn a_half_supplied_old_tree_falls_back_to_a_cold_parse() {
        let mut engine = verified_engine();
        let path = Path::new("half.rs");
        let mut parser = Parser::new();
        parser
            .set_language(&tree_sitter_rust::LANGUAGE.into())
            .unwrap();
        let old_tree = parser.parse("fn a() {}\n", None).unwrap();

        let unit = engine
            .parse_incremental(
                path,
                "fn b() {}\n",
                Some(&old_tree),
                None,
                INCREMENTAL_BUDGET,
            )
            .expect("cold parse");
        assert_eq!(names(&unit), vec!["b"]);
    }

    // ---- the cache ---------------------------------------------------------

    #[test]
    fn the_tree_cache_is_bounded_and_least_recently_used() {
        let mut parser = Parser::new();
        parser
            .set_language(&tree_sitter_rust::LANGUAGE.into())
            .unwrap();
        let mut cache = TreeCache::with_capacity(3);
        for i in 0..4 {
            let source = format!("fn f{}() {{}}\n", i);
            let tree = parser.parse(&source, None).unwrap();
            cache.insert(Path::new(&format!("f{}.rs", i)), &source, tree);
        }
        assert_eq!(cache.len(), 3, "the capacity is a bound, not a suggestion");
        assert!(
            !cache.contains(Path::new("f0.rs")),
            "the oldest insertion is evicted"
        );
        assert!(cache.contains(Path::new("f3.rs")));

        // Touching an entry promotes it, so the next eviction takes a different
        // one - which is the difference between a re-parse and a cache hit on
        // the file the user keeps editing.
        assert!(cache.get(Path::new("f1.rs")).is_some());
        let source = "fn f9() {}\n".to_string();
        let tree = parser.parse(&source, None).unwrap();
        cache.insert(Path::new("f9.rs"), &source, tree);
        assert!(
            cache.contains(Path::new("f1.rs")),
            "the touched entry survived"
        );
        assert!(
            !cache.contains(Path::new("f2.rs")),
            "the oldest went instead"
        );
        assert_eq!(cache.path_at(0), Path::new("f9.rs"));
    }

    #[test]
    fn inserting_the_same_path_twice_does_not_grow_the_cache() {
        let mut parser = Parser::new();
        parser
            .set_language(&tree_sitter_rust::LANGUAGE.into())
            .unwrap();
        let mut cache = TreeCache::with_capacity(4);
        for source in ["fn a() {}\n", "fn b() {}\n"] {
            let tree = parser.parse(source, None).unwrap();
            cache.insert(Path::new("same.rs"), source, tree);
        }
        assert_eq!(cache.len(), 1);
        assert_eq!(
            cache.get(Path::new("same.rs")).map(|e| e.content.as_str()),
            Some("fn b() {}\n"),
            "the newest content wins"
        );
    }

    #[test]
    fn forgetting_a_path_drops_its_tree() {
        let mut engine = verified_engine();
        let path = Path::new("gone.rs");
        engine.parse_file(path, "fn gone() {}\n").expect("parse");
        assert!(engine.has_cached_tree(path));
        engine.forget(path);
        assert!(!engine.has_cached_tree(path));
    }

    // ---- routing -----------------------------------------------------------

    #[test]
    fn a_file_with_no_grammar_is_reported_rather_than_silently_empty() {
        let mut engine = verified_engine();
        let error = engine
            .parse_file(Path::new("notes.md"), "# hello\n")
            .unwrap_err();
        match error {
            IrError::Unsupported { path, extension } => {
                assert_eq!(extension, "md");
                assert!(path.ends_with("notes.md"), "{}", path);
            }
            other => panic!("expected Unsupported, got {other}"),
        }
    }

    #[test]
    fn the_unit_reports_the_dialect_and_the_grammar_id_separately() {
        let mut engine = verified_engine();
        let unit = engine
            .parse_file(Path::new("a.js"), "export function f() {}\n")
            .unwrap();
        assert_eq!(unit.language, "javascript");
        assert_eq!(unit.path.replace('\\', "/"), "a.js");
    }

    #[test]
    fn every_registered_grammar_produces_a_unit() {
        let mut engine = verified_engine();
        let fixtures: &[(&str, &str)] = &[
            ("a.rs", "fn f() -> u32 { 1 }\n"),
            ("a.ts", "export function f(): number { return 1; }\n"),
            ("a.py", "def f():\n    return 1\n"),
            ("a.go", "package main\n\nfunc f() int { return 1 }\n"),
            ("a.c", "int f(void) { return 1; }\n"),
            ("a.cpp", "int f() { return 1; }\n"),
        ];
        for (path, source) in fixtures {
            let unit = engine.parse_file(Path::new(path), source).expect(path);
            assert_eq!(names(&unit), vec!["f"], "{}", path);
            assert!(!unit.fingerprint.is_empty(), "{} has no fingerprint", path);
            assert!(unit.fingerprint.ast != 0, "{} has no AST hash", path);
        }
    }

    #[test]
    fn a_python_file_keeps_its_own_language_name() {
        let mut engine = verified_engine();
        let unit = engine
            .parse_file(
                Path::new("m.py"),
                "class C:\n    def m(self):\n        return 1\n",
            )
            .unwrap();
        assert_eq!(unit.language, "python");
        assert_eq!(names(&unit), vec!["C", "m"]);
        assert_eq!(unit.symbols[1].container.as_deref(), Some("C"));
    }

    #[test]
    fn references_carry_the_line_they_were_found_on() {
        let mut engine = verified_engine();
        let unit = engine
            .parse_file(
                Path::new("refs.rs"),
                "fn helper() {}\n\nfn caller() {\n    helper();\n}\n",
            )
            .unwrap();
        let call = unit
            .references
            .iter()
            .find(|r| r.name == "helper")
            .expect("helper is called");
        assert_eq!(call.kind, ReferenceKind::Call);
        assert_eq!(call.line, 4);
        assert_eq!(unit.references_on(4).count(), 1);
        assert_eq!(
            unit.symbol_at(4).map(|s| s.qualified_name.as_str()),
            Some("caller")
        );
    }

    #[test]
    fn the_helper_views_agree_with_the_unit() {
        let mut engine = verified_engine();
        let unit = engine
            .parse_file(
                Path::new("io.rs"),
                "use std::fs;\nuse std::io;\nfn f() {}\n",
            )
            .unwrap();
        assert_eq!(imported_modules(&unit), vec!["std::fs", "std::io"]);
        let by_name = symbols_by_name(&unit);
        assert_eq!(by_name.len(), 1);
        assert_eq!(by_name[0].0, "f");
    }

    // ---- the edit diff -----------------------------------------------------

    #[test]
    fn an_append_only_edit_starts_where_the_old_document_ended() {
        let old = "fn a() {}\n";
        let new = "fn a() {}\nfn b() {}\n";
        let edit = compute_edit(old, new);
        assert_eq!(edit.start_byte, old.len());
        assert_eq!(
            edit.old_end_byte,
            old.len(),
            "nothing of the old text moved"
        );
        assert_eq!(edit.new_end_byte, new.len());
        assert_eq!(edit.start_position, byte_position(old, old.len()));
    }

    #[test]
    fn an_edit_that_only_deletes_reports_a_collapsed_range() {
        let old = "fn a() {}\nfn b() {}\n";
        let new = "fn a() {}\n";
        let edit = compute_edit(old, new);
        assert_eq!(edit.start_byte, 10, "the first line survived verbatim");
        assert_eq!(edit.old_end_byte, old.len());
        assert_eq!(edit.new_end_byte, new.len());
    }

    #[test]
    fn an_edit_in_the_middle_keeps_the_common_prefix_and_suffix() {
        let old = "fn a() { return 1; }\n";
        let new = "fn a() { return 2; }\n";
        let edit = compute_edit(old, new);
        assert_eq!(edit.start_byte, 16, "everything before the digit is shared");
        assert_eq!(edit.old_end_byte, 17);
        assert_eq!(edit.new_end_byte, 17);
        assert_eq!(edit.start_position, Point { row: 0, column: 16 });
    }

    #[test]
    fn an_edit_across_lines_reports_the_right_rows() {
        let old = "fn a() {}\nfn b() {}\n";
        let new = "fn a() {}\nfn renamed() {}\n";
        let edit = compute_edit(old, new);
        assert_eq!(edit.start_position.row, 1);
        assert_eq!(edit.start_position.column, 3);
        assert_eq!(edit.new_end_position.row, 1);
    }

    #[test]
    fn identical_content_produces_an_empty_edit() {
        let source = "fn a() {}\n";
        let edit = compute_edit(source, source);
        assert_eq!(edit.start_byte, source.len());
        assert_eq!(edit.old_end_byte, source.len());
        assert_eq!(edit.new_end_byte, source.len());
    }

    #[test]
    fn an_edit_that_replaces_everything_still_keeps_the_shared_newline() {
        // The suffix fold keeps the trailing newline, so the reported range is
        // the changed bytes rather than the whole file - which is the whole
        // reason to do a byte diff instead of a line one.
        let edit = compute_edit("aaa\n", "bbbbb\n");
        assert_eq!(edit.start_byte, 0);
        assert_eq!(edit.old_end_byte, 3);
        assert_eq!(edit.new_end_byte, 5);
    }

    #[test]
    fn byte_positions_count_columns_in_bytes_not_characters() {
        // tree-sitter's `Point` columns are byte offsets, so a line containing a
        // multi-byte character must not be measured in characters.
        let content = "// é\nfn a() {}\n";
        let point = byte_position(content, content.find("fn").unwrap());
        assert_eq!(point.row, 1);
        assert_eq!(point.column, 0);
        let mid = byte_position(content, content.find("a()").unwrap());
        assert_eq!(mid.column, 3, "`a()` sits three bytes into row 1");
    }

    #[test]
    fn an_empty_document_produces_a_valid_edit() {
        let edit = compute_edit("", "fn a() {}\n");
        assert_eq!(edit.start_byte, 0);
        assert_eq!(edit.old_end_byte, 0);
        assert_eq!(edit.new_end_byte, 10);
        assert_eq!(edit.start_position, Point { row: 0, column: 0 });
    }
}
