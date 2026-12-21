//! Drive the real startup ingest over a real directory and prove a graph builds.
//!
//! ## Why this exists
//!
//! The Tauri command the UI calls to "create a memory graph" is
//! `graph_build` -> `vanta::commands::graph_build` -> `vanta::ingest::reindex_project`.
//! `reindex_project` needs a `tauri::AppHandle` for exactly two things: choosing
//! the store path under app-data, and saving the world snapshot afterwards. The
//! work it performs - `VantaService::open_in` + `ingest_into` - needs neither, and
//! both live in `haru_lib`, whose test binary does not load on this machine.
//! So this example runs the crate-level half directly, which is the half that
//! decides whether an index exists at all.
//!
//! What is reproduced here, deliberately verbatim in behaviour:
//!
//! * the store is opened writable (`VantaService::open` -> `Index::open(_, false)`),
//!   which is where the `PRAGMA journal_mode` failure used to stop everything;
//! * the same content-fingerprint skip (`Store::content_fingerprints` +
//!   `is_stale`), so a warm re-index reads bytes and parses nothing;
//! * the same chunked, **two-pass** commit loop, because a single pass cannot
//!   resolve a reference to a file the direct index has not learned yet;
//! * the same edge construction as `VantaService::index_sources`.
//!
//! What is reported at the end is what `vanta::graph::Snapshot::build` reads:
//! the store's rows, plus a Louvain pass over the influence matrix through
//! `vanta_index::cluster` - the same call `graph.rs` makes.
//!
//! ```text
//! cargo run --release -p vanta-lab --example ingest_real_project -- <dir> [store.db]
//! ```
//!
//! The store defaults to a temporary path outside the project. It is never
//! written into a project root.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

use vanta_core::{EntityAllocator, EntityId, FileEntity, SymbolEntity};
use vanta_index::store::{is_stale, Index, StoreBatch};
use vanta_parser::grammar::GrammarRegistry;
use vanta_parser::parse::ParseEngine;

/// Files per store transaction. `vanta::ingest::INGEST_CHUNK_FILES`.
const INGEST_CHUNK_FILES: usize = 512;

/// One pass cannot see the whole repository; a second resolves what the first
/// could not. `vanta::ingest::MAX_INGEST_PASSES`.
const MAX_INGEST_PASSES: usize = 2;

/// `vanta::ingest::parser_accepts` - what a bundled grammar can read.
fn parser_accepts(path: &Path) -> bool {
    let ext = GrammarRegistry::extension_of(path);
    !ext.is_empty() && GrammarRegistry::builtin().resolve(&ext).is_ok()
}

/// `vanta::ingest::relative_key` - the store keys files by this and nothing else.
fn relative_key(root: &Path, path: &Path) -> Option<String> {
    path.strip_prefix(root)
        .ok()
        .map(|rel| rel.to_string_lossy().replace('\\', "/"))
}

/// Repository-relative, forward-slashed, extension-and-size filtered file list.
fn walk_project(root: &Path, ceiling: u64) -> (Vec<(String, PathBuf)>, usize) {
    let mut candidates = Vec::new();
    let mut oversized = 0usize;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in rd.flatten() {
            let path = entry.path();
            let Ok(ft) = entry.file_type() else { continue };
            if ft.is_dir() {
                stack.push(path);
                continue;
            }
            if !ft.is_file() || !parser_accepts(&path) {
                continue;
            }
            match std::fs::metadata(&path) {
                Ok(meta) if meta.len() > ceiling => {
                    oversized += 1;
                    continue;
                }
                Ok(_) => {}
                Err(_) => continue,
            }
            if let Some(key) = relative_key(root, &path) {
                candidates.push((key, path));
            }
        }
    }
    // Sorted, so two runs over an unchanged tree ingest in the same order.
    candidates.sort_by(|a, b| a.0.cmp(&b.0));
    (candidates, oversized)
}

/// One ingest pass over the items, chunked, returning unresolved references.
fn run_pass(
    index: &mut Index,
    engine: &mut ParseEngine,
    ids: &mut EntityAllocator,
    by_qualified: &mut BTreeMap<(u64, String), u64>,
    items: &[(String, String)],
    stats: &mut (usize, usize, usize),
) -> usize {
    let mut unresolved_total = 0usize;
    for chunk in items.chunks(INGEST_CHUNK_FILES) {
        let mut batch = StoreBatch {
            revision: vanta_core::Revision::new(index.revision().value() + 1),
            committed_ms: 1,
            ..Default::default()
        };
        let mut batch_files: BTreeMap<String, EntityId> = BTreeMap::new();
        let mut batch_symbols: BTreeMap<String, EntityId> = BTreeMap::new();
        for (path, content) in chunk {
            let Ok(unit) = engine.parse_file(Path::new(path), content) else {
                continue;
            };
            let file_id = *batch_files.entry(path.clone()).or_insert_with(|| {
                index
                    .direct()
                    .id_of_path(path)
                    .unwrap_or_else(|| ids.allocate())
            });
            let mut file = FileEntity::new(file_id, path.clone(), unit.language.clone());
            file.size = content.len() as u64;
            file.fingerprint = unit.fingerprint;
            batch.files.push(file);

            for symbol in &unit.symbols {
                let key = (file_id.raw(), symbol.qualified_name.clone());
                let symbol_id = EntityId::from_raw(
                    *by_qualified
                        .entry(key)
                        .or_insert_with(|| ids.allocate().raw()),
                );
                batch_symbols.insert(symbol.qualified_name.clone(), symbol_id);
                let mut entity = SymbolEntity::new(
                    symbol_id,
                    file_id,
                    symbol.name.clone(),
                    symbol.kind,
                    symbol.start_line,
                    symbol.end_line,
                );
                entity.qualified_name = symbol.qualified_name.clone();
                entity.fingerprint = symbol.fingerprint();
                batch.symbols.push(entity);
            }
            stats.1 += unit.symbols.len();

            for reference in &unit.references {
                let Some(target) = unit
                    .resolve(reference)
                    .and_then(|s| batch_symbols.get(&s.qualified_name).copied())
                    .or_else(|| {
                        index
                            .direct()
                            .candidates(&reference.name)
                            .first()
                            .map(|h| h.symbol)
                    })
                else {
                    unresolved_total += 1;
                    continue;
                };
                let Some(source) = unit
                    .symbol_at(reference.line)
                    .and_then(|s| batch_symbols.get(&s.qualified_name).copied())
                else {
                    unresolved_total += 1;
                    continue;
                };
                if source == target {
                    continue;
                }
                batch.edges.push(vanta_core::Edge::new(
                    source,
                    target,
                    match reference.kind {
                        vanta_parser::ir::ReferenceKind::Call => vanta_core::Channel::Callees,
                        vanta_parser::ir::ReferenceKind::TypeUse
                        | vanta_parser::ir::ReferenceKind::Inherit => {
                            vanta_core::Channel::TypeUsers
                        }
                        _ => vanta_core::Channel::Dependencies,
                    },
                    reference.evidence.clone(),
                    vanta_core::Revision::new(index.revision().value() + 1),
                ));
                stats.2 += 1;
            }
        }
        batch.revision = vanta_core::Revision::new(index.revision().value() + 1);
        index
            .apply(&batch)
            .unwrap_or_else(|e| panic!("apply failed: {e}"));
        stats.0 += chunk.len();
    }
    unresolved_total
}

fn main() -> ExitCode {
    let root = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    let store = std::env::args()
        .nth(2)
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            std::env::temp_dir().join(format!("vanta-ingest-real-{}.db", std::process::id()))
        });

    println!("== real ingest of {} ==", root.display());
    println!("store: {}", store.display());
    if root.join("vanta.db").exists() {
        println!(
            "NOTE: the project root contains a vanta.db. Nothing here writes one; if one \
             exists it was put there by something else."
        );
    }

    let mut failures = 0usize;

    // -- The open. `VantaService::open` -> `Index::open(path, false)`. ----------
    //
    // This is the call that used to fail for every project with
    // `pragma journal_mode failed: Execute returned results`.
    let opened = Instant::now();
    let mut index = match Index::open(&store.to_string_lossy(), false) {
        Ok(index) => {
            println!(
                "[ok] writable store opened in {} ms",
                opened.elapsed().as_millis()
            );
            index
        }
        Err(e) => {
            println!("[FAIL] the writable store did not open: {e}");
            return ExitCode::FAILURE;
        }
    };
    let had_rows = index.stats();
    println!(
        "      store already held {} files / {} symbols / {} edges",
        had_rows.files, had_rows.symbols, had_rows.edges
    );

    let mut engine = ParseEngine::builtin().expect("grammars verify");
    let mut ids = EntityAllocator::new(0);
    let mut by_qualified: BTreeMap<(u64, String), u64> = BTreeMap::new();

    // -- Cold ingest. ----------------------------------------------------------
    let total = Instant::now();
    let read_started = Instant::now();
    let (candidates, oversized) = walk_project(&root, 256 * 1024);
    let known: HashMap<String, u64> = index.content_fingerprints().expect("stored fingerprints");
    let mut items: Vec<(String, String)> = Vec::new();
    let mut unreadable = 0usize;
    let mut already_known = 0usize;
    for (key, path) in candidates {
        match std::fs::read_to_string(&path) {
            Ok(content) => {
                if !is_stale(&known, &key, &content) {
                    already_known += 1;
                    continue;
                }
                items.push((key, content));
            }
            Err(_) => unreadable += 1,
        }
    }
    let read_ms = read_started.elapsed().as_millis();

    let mut stats = (0usize, 0usize, 0usize);
    let mut passes = 0usize;
    for pass in 1..=MAX_INGEST_PASSES {
        if items.is_empty() {
            break;
        }
        passes = pass;
        if run_pass(
            &mut index,
            &mut engine,
            &mut ids,
            &mut by_qualified,
            &items,
            &mut stats,
        ) == 0
        {
            break;
        }
    }
    let cold = total.elapsed();

    let s = index.stats();
    println!();
    println!("cold ingest ({oversized} oversized, {unreadable} unreadable, {already_known} already indexed unchanged)");
    println!("  walk+read     : {read_ms} ms");
    println!("  parse+commit  : {} ms", cold.as_millis());
    println!("  wall total    : {:.2} s", cold.as_secs_f64());
    println!("  passes        : {passes}");
    println!("  files         : {}", s.files);
    println!("  symbols       : {}", s.symbols);
    println!("  edges         : {}", s.edges);
    println!("  revisions     : {}", s.revision);

    if s.files > 0 && s.symbols > 0 && s.edges > 0 {
        println!("[PASS] the index is populated");
    } else {
        println!("[FAIL] the index is empty; no graph can be built from it");
        failures += 1;
    }

    // -- The projection `vanta::graph::Snapshot::build` reads. -----------------
    let projected = Instant::now();
    let rows = index.store().load_all().expect("load store rows");
    let entity_ids: Vec<EntityId> = rows.symbols.iter().map(|s| s.id).collect();
    let communities = vanta_index::cluster::louvain(index.influence(), &entity_ids);
    let grouped = vanta_index::cluster::members(&communities);
    let mut degrees: Vec<usize> = vec![0; entity_ids.len()];
    let mut drawable_edges = 0usize;
    let index_of: HashMap<u64, usize> = entity_ids
        .iter()
        .enumerate()
        .map(|(i, id)| (id.raw(), i))
        .collect();
    for edge in &rows.edges {
        if edge.source == edge.target {
            continue;
        }
        if let (Some(&a), Some(&b)) = (
            index_of.get(&edge.source.raw()),
            index_of.get(&edge.target.raw()),
        ) {
            degrees[a] += 1;
            degrees[b] += 1;
            drawable_edges += 1;
        }
    }
    let connected = degrees.iter().filter(|d| **d > 0).count();
    let largest = grouped
        .iter()
        .map(|(_, members)| members.len())
        .max()
        .unwrap_or(0);
    println!();
    println!("graph projection in {} ms", projected.elapsed().as_millis());
    println!("  nodes         : {} symbols", entity_ids.len());
    println!(
        "  edges         : {} (non-self, both ends present)",
        drawable_edges
    );
    println!("  nodes w/ deg>0: {connected}");
    println!("  communities   : {}", grouped.len());
    println!("  largest comm. : {largest} symbols");

    if drawable_edges == 0 || connected == 0 {
        println!("[FAIL] the projection has no drawable edges");
        failures += 1;
    } else {
        println!("[PASS] the graph projection has nodes and edges to draw");
    }

    // -- Warm re-index. -------------------------------------------------------
    let warm = Instant::now();
    let known: HashMap<String, u64> = index.content_fingerprints().expect("stored fingerprints");
    let mut fresh = 0usize;
    let mut skipped = 0usize;
    for (key, path) in walk_project(&root, 256 * 1024).0 {
        let Ok(content) = std::fs::read_to_string(&path) else {
            continue;
        };
        if is_stale(&known, &key, &content) {
            fresh += 1;
        } else {
            skipped += 1;
        }
    }
    let after = index.stats();
    println!();
    println!(
        "warm re-index: {skipped} unchanged and skipped, {fresh} to parse, \
         {:.2} s total (walk+read only)",
        warm.elapsed().as_secs_f64()
    );
    if fresh == 0 && skipped > 0 && after == s {
        println!("[PASS] a re-index of an unchanged tree parses nothing and changes nothing");
    } else {
        println!("[FAIL] warm re-index: {fresh} still stale, stats moved {s:?} -> {after:?}");
        failures += 1;
    }

    println!();
    println!(
        "store after ingest: {} bytes",
        std::fs::metadata(&store).map(|m| m.len()).unwrap_or(0)
    );
    if failures == 0 {
        println!("RESULT: PASS");
        ExitCode::SUCCESS
    } else {
        println!("RESULT: FAIL ({failures})");
        ExitCode::FAILURE
    }
}
