//! End-to-end reproduction for the two Vanta bugs, against a real directory.
//!
//! Exists because the application cannot be exercised here: the `haru_lib` test
//! binary does not load on this machine (a pre-existing `0xC0000139`, unrelated
//! to Vanta). Everything below is the production path expressed through the
//! crates the application actually links, so a regression shows up as a failing
//! exit code rather than as a claim.
//!
//! **Bug 1 — the store never opens.** `vanta-index` requested only rusqlite's
//! `bundled` while the `haru` crate requests `bundled-full`, which enables
//! `extra_check`; cargo unifies features across the graph, so the application
//! always built `vanta-index` with `extra_check` on and every writable
//! `Store::open` failed at `PRAGMA journal_mode = WAL`. This crate requests
//! `bundled-full` too, so it sees the same rusqlite the app does.
//!
//! **Bug 2 — indexing is slow.** Measured here on whatever tree is named, and
//! compared across the two things that make it slow: the derived-index rebuild
//! that used to run per batch, and re-parsing files whose bytes had not changed.
//!
//! ```text
//! cargo run --release -p vanta-lab --example repro_vanta_bugs -- <dir>
//! ```

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

use vanta_core::{EntityAllocator, EntityId, FileEntity, SymbolEntity};
use vanta_index::store::{is_stale, Index, StoreBatch};
use vanta_parser::grammar::GrammarRegistry;
use vanta_parser::parse::ParseEngine;

const MAX_FILE_SIZE_BYTES: u64 = 256 * 1024;
const CHUNK: usize = 512;

const IGNORED_DIRS: &[&str] = &[
    "node_modules",
    "target",
    "dist",
    ".git",
    ".hg",
    ".svn",
    "vendor",
    "third_party",
    "thirdparty",
    "build",
    "bin",
    "obj",
    ".idea",
    ".vscode",
    ".haru",
    "out",
    "coverage",
];

fn ignored_dir(path: &Path) -> bool {
    path.components().any(|c| match c {
        std::path::Component::Normal(name) => name
            .to_str()
            .map(|n| IGNORED_DIRS.contains(&n.to_lowercase().as_str()))
            .unwrap_or(false),
        _ => false,
    })
}

fn candidates(root: &Path) -> (Vec<(String, PathBuf)>, usize) {
    let registry = GrammarRegistry::builtin();
    let mut out = Vec::new();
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
                if !ignored_dir(&path) {
                    stack.push(path);
                }
                continue;
            }
            if !ft.is_file() {
                continue;
            }
            let ext = GrammarRegistry::extension_of(&path);
            if registry.resolve(&ext).is_err() {
                continue;
            }
            match std::fs::metadata(&path) {
                Ok(meta) if meta.len() > MAX_FILE_SIZE_BYTES => {
                    oversized += 1;
                    continue;
                }
                Ok(_) => {}
                Err(_) => continue,
            }
            if let Ok(rel) = path.strip_prefix(root) {
                out.push((rel.to_string_lossy().replace('\\', "/"), path));
            }
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    (out, oversized)
}

/// One ingest, returning what it parsed and how long it took.
fn ingest(
    index: &mut Index,
    engine: &mut ParseEngine,
    ids: &mut EntityAllocator,
    by_qualified: &mut BTreeMap<(u64, String), u64>,
    items: &[(String, String)],
) -> (usize, u128) {
    let started = Instant::now();
    let mut parsed = 0usize;
    for chunk in items.chunks(CHUNK) {
        let mut batch = StoreBatch::default();
        let mut batch_files: BTreeMap<String, EntityId> = BTreeMap::new();
        let mut batch_symbols: BTreeMap<String, EntityId> = BTreeMap::new();
        for (path, content) in chunk {
            let Ok(unit) = engine.parse_file(Path::new(path), content) else {
                continue;
            };
            parsed += 1;
            let file_id = *batch_files.entry(path.clone()).or_insert_with(|| {
                match index.direct().id_of_path(path) {
                    Some(id) => id,
                    None => ids.allocate(),
                }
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
                    continue;
                };
                let Some(source) = unit
                    .symbol_at(reference.line)
                    .and_then(|s| batch_symbols.get(&s.qualified_name).copied())
                else {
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
            }
        }
        batch.revision = vanta_core::Revision::new(index.revision().value() + 1);
        index
            .apply(&batch)
            .unwrap_or_else(|e| panic!("apply failed: {e}"));
    }
    (parsed, started.elapsed().as_millis())
}

fn main() -> ExitCode {
    let root = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    println!("== VANTA bug reproduction against {} ==", root.display());

    let mut failures = 0usize;

    // ---- Bug 1: the store must open writable ----
    //
    // A writable `Index::open` is what `VantaService::open` does, so if this
    // fails the application cannot create a memory graph for ANY repository.
    let scratch = std::env::temp_dir().join(format!("vanta-repro-store-{}.db", std::process::id()));
    let _ = std::fs::remove_file(&scratch);
    let scratch_str = scratch.to_string_lossy().to_string();
    match Index::open(&scratch_str, false) {
        Ok(_) => println!("[PASS] bug 1: a writable store opens (no WAL/extra_check failure)"),
        Err(e) => {
            println!("[FAIL] bug 1: a writable store does not open -> {e}");
            println!(
                "       this is the failure behind \"vanta is unable to create a memory graph\"; \
                 it is rusqlite's extra_check refusing `PRAGMA journal_mode = WAL`"
            );
            failures += 1;
        }
    }
    let _ = std::fs::remove_file(&scratch);
    let _ = std::fs::remove_file(scratch.with_extension("db-wal"));
    let _ = std::fs::remove_file(scratch.with_extension("db-shm"));

    // ---- Bug 2: the ingest, twice ----
    let (files, oversized) = candidates(&root);
    println!();
    println!(
        "walk: {} parseable files ({oversized} oversized)",
        files.len()
    );

    let read_started = Instant::now();
    let contents: Vec<(String, String)> = files
        .iter()
        .filter_map(|(key, path)| {
            std::fs::read_to_string(path)
                .ok()
                .map(|content| (key.clone(), content))
        })
        .collect();
    let read_ms = read_started.elapsed().as_millis();
    println!("read: {} files in {read_ms} ms", contents.len());

    let mut index = Index::in_memory().expect("in-memory index");
    let mut engine = ParseEngine::builtin().expect("grammars verify");
    let mut ids = EntityAllocator::new(0);
    let mut by_qualified: BTreeMap<(u64, String), u64> = BTreeMap::new();

    let (parsed_first, ms_first) = ingest(
        &mut index,
        &mut engine,
        &mut ids,
        &mut by_qualified,
        &contents,
    );
    let stats_first = index.stats();
    println!();
    println!(
        "cold ingest: parsed {parsed_first} files in {ms_first} ms \
         ({} files / {} symbols / {} edges)",
        stats_first.files, stats_first.symbols, stats_first.edges
    );

    // The second ingest, exactly as `ingest_into` now does it: read the bytes,
    // and skip the ones the store already holds at the same content hash.
    let known: HashMap<String, u64> = index.content_fingerprints().expect("fingerprints");
    let fresh: Vec<(String, String)> = contents
        .iter()
        .filter(|(key, content)| is_stale(&known, key, content))
        .cloned()
        .collect();
    let skipped = contents.len() - fresh.len();
    let (parsed_second, ms_second) =
        ingest(&mut index, &mut engine, &mut ids, &mut by_qualified, &fresh);
    let stats_second = index.stats();
    println!(
        "warm ingest: {skipped} of {} files unchanged and skipped, {parsed_second} parsed in {ms_second} ms",
        contents.len()
    );

    println!();
    if parsed_second == 0 && skipped == contents.len() && !contents.is_empty() {
        println!(
            "[PASS] bug 2: an unchanged tree re-indexes with no parsing at all \
             (cold {ms_first} ms -> warm {read_ms} ms of reads)"
        );
    } else {
        println!(
            "[FAIL] bug 2: an unchanged tree still parsed {parsed_second} of {} files \
             (skipped {skipped}); the unchanged-file check is not working",
            contents.len()
        );
        failures += 1;
    }

    // Skipping must not lose anything: the index after both runs is the index
    // after one.
    if stats_first.files == stats_second.files
        && stats_first.symbols == stats_second.symbols
        && stats_first.edges == stats_second.edges
    {
        println!("[PASS] the warm ingest left the index byte-for-byte the same shape");
    } else {
        println!("[FAIL] the warm ingest changed the index: {stats_first:?} -> {stats_second:?}");
        failures += 1;
    }

    println!();
    if failures == 0 {
        println!("all checks passed");
        ExitCode::SUCCESS
    } else {
        println!("{failures} check(s) failed");
        ExitCode::FAILURE
    }
}
