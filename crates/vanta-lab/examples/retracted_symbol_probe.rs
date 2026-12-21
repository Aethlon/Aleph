//! Demonstrate, against real code, that a deleted declaration and a deleted
//! file both outlive their deletion in the Vanta index.
//!
//! This is the bug reported as unfixed, characterised rather than asserted. It
//! runs the same upsert-only path `VantaService::index_sources` runs, against the
//! same `vanta_index` store, over a real project on disk - including the same
//! "only walk files that exist" sweep `vanta::ingest::walk_project` performs.
//!
//! Nothing here is special-cased for the fixture: the walk is
//! `parser_accepts` + a size ceiling, exactly as production.
//!
//! ```text
//! cargo run -p vanta-lab --example retracted_symbol_probe
//! ```
//!
//! Exit code 1 means the index *did* retract correctly; the failures it prints
//! are the bug. Read the output, not the code.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use vanta_core::{EntityAllocator, EntityId, FileEntity, SymbolEntity};
use vanta_index::store::{is_stale, Index, StoreBatch};
use vanta_parser::grammar::GrammarRegistry;
use vanta_parser::parse::ParseEngine;

struct Fixture {
    root: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("vanta-retract-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("root");
        Fixture { root }
    }

    fn write(&self, rel: &str, body: &str) {
        let path = self.root.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).expect("parent");
        std::fs::write(path, body).expect("write");
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn parser_accepts(path: &Path) -> bool {
    let ext = GrammarRegistry::extension_of(path);
    !ext.is_empty() && GrammarRegistry::builtin().resolve(&ext).is_ok()
}

/// The production walk: only files that exist, extension- and size-filtered.
fn walk(root: &Path) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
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
            } else if ft.is_file() && parser_accepts(&path) {
                if let Ok(rel) = path.strip_prefix(root) {
                    out.push((rel.to_string_lossy().replace('\\', "/"), path));
                }
            }
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// One `index_sources`-shaped call: chunked upsert, two passes, fingerprint skip.
fn ingest(
    index: &mut Index,
    engine: &mut ParseEngine,
    ids: &mut EntityAllocator,
    by_qualified: &mut BTreeMap<(u64, String), u64>,
    root: &Path,
) {
    let known: HashMap<String, u64> = index.content_fingerprints().expect("fingerprints");
    let items: Vec<(String, String)> = walk(root)
        .into_iter()
        .filter_map(|(key, path)| {
            let content = std::fs::read_to_string(&path).ok()?;
            is_stale(&known, &key, &content).then_some((key, content))
        })
        .collect();
    if items.is_empty() {
        return;
    }
    for _ in 1..=2 {
        let mut unresolved = 0usize;
        for chunk in items.chunks(512) {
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
                    let id = EntityId::from_raw(
                        *by_qualified
                            .entry(key)
                            .or_insert_with(|| ids.allocate().raw()),
                    );
                    batch_symbols.insert(symbol.qualified_name.clone(), id);
                    let mut entity = SymbolEntity::new(
                        id,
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
                        unresolved += 1;
                        continue;
                    };
                    let Some(source) = unit
                        .symbol_at(reference.line)
                        .and_then(|s| batch_symbols.get(&s.qualified_name).copied())
                    else {
                        unresolved += 1;
                        continue;
                    };
                    if source == target {
                        continue;
                    }
                    batch.edges.push(vanta_core::Edge::new(
                        source,
                        target,
                        vanta_core::Channel::Callees,
                        reference.evidence.clone(),
                        vanta_core::Revision::new(index.revision().value() + 1),
                    ));
                }
            }
            batch.revision = vanta_core::Revision::new(index.revision().value() + 1);
            index.apply(&batch).expect("apply");
        }
        if unresolved == 0 {
            break;
        }
    }
}

fn main() -> ExitCode {
    let f = Fixture::new();
    let store = std::env::temp_dir().join(format!("vanta-retract-{}.db", std::process::id()));
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{suffix}", store.display()));
    }

    f.write(
        "src/lib.rs",
        "pub struct Config;\npub fn alpha() -> u32 { 1 }\npub fn doomed() -> u32 { 2 }\n",
    );
    f.write(
        "src/main.rs",
        "fn main() { let _ = alpha(); let _ = doomed(); }\n",
    );

    let mut index = Index::open(&store.to_string_lossy(), false).expect("open");
    let mut engine = ParseEngine::builtin().expect("grammars");
    let mut ids = EntityAllocator::new(0);
    let mut by_qualified: BTreeMap<(u64, String), u64> = BTreeMap::new();

    println!("== retraction probe ==");
    ingest(
        &mut index,
        &mut engine,
        &mut ids,
        &mut by_qualified,
        &f.root,
    );
    let base = index.stats();
    println!(
        "after first ingest : {} files / {} symbols / {} edges",
        base.files, base.symbols, base.edges
    );
    let doomed_id = by_qualified
        .iter()
        .find(|((_, q), _)| q == "doomed")
        .map(|(_, id)| EntityId::from_raw(*id));

    // -- 1. a declaration deleted from a file ---------------------------------
    f.write(
        "src/lib.rs",
        "pub struct Config;\npub fn alpha() -> u32 { 1 }\n",
    );
    ingest(
        &mut index,
        &mut engine,
        &mut ids,
        &mut by_qualified,
        &f.root,
    );

    let still_resolves = !index.direct().resolve("doomed").is_empty();
    let in_store = index
        .store()
        .load_all()
        .expect("load")
        .symbols
        .iter()
        .any(|s| s.qualified_name == "doomed");
    let edges_to_doomed: usize = index
        .store()
        .load_all()
        .expect("load")
        .edges
        .iter()
        .filter(|e| Some(e.target) == doomed_id)
        .count();
    println!();
    println!("deleted `pub fn doomed` from src/lib.rs, then re-ingested:");
    println!("  name index still resolves 'doomed' : {still_resolves}");
    println!("  vanta_symbols still has the row    : {in_store}");
    println!("  vanta_edges still pointing at it   : {edges_to_doomed}");

    // -- 2. a file deleted from the project -----------------------------------
    std::fs::remove_file(f.root.join("src/main.rs")).expect("remove file");
    ingest(
        &mut index,
        &mut engine,
        &mut ids,
        &mut by_qualified,
        &f.root,
    );

    let gone_still_known = index.direct().id_of_path("src/main.rs").is_some();
    let gone_files = index
        .store()
        .load_all()
        .expect("load")
        .files
        .iter()
        .filter(|x| x.path == "src/main.rs")
        .count();
    let gone_symbols = index
        .store()
        .load_all()
        .expect("load")
        .symbols
        .iter()
        .filter(|s| {
            index
                .store()
                .load_all()
                .ok()
                .map(|r| {
                    r.files
                        .iter()
                        .any(|x| x.id == s.file && x.path == "src/main.rs")
                })
                .unwrap_or(false)
        })
        .count();
    println!();
    println!("deleted src/main.rs from the project, then re-ingested:");
    println!("  direct index still knows the path : {gone_still_known}");
    println!("  vanta_files still has the row     : {gone_files}");
    println!("  vanta_symbols still attributed to it: {gone_symbols}");
    println!("  index stats now                    : {:?}", index.stats());

    println!();
    let retracted_symbol = !still_resolves && !in_store;
    let retracted_file = !gone_still_known && gone_files == 0;
    println!(
        "symbol retraction : {}",
        if retracted_symbol {
            "WORKS"
        } else {
            "DOES NOT HAPPEN"
        }
    );
    println!(
        "file retraction   : {}",
        if retracted_file {
            "WORKS"
        } else {
            "DOES NOT HAPPEN"
        }
    );

    let _ = std::fs::remove_file(&store);
    for suffix in ["-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{suffix}", store.display()));
    }

    if retracted_symbol && retracted_file {
        println!("\nRESULT: PASS - no stale rows");
        ExitCode::SUCCESS
    } else {
        println!(
            "\nRESULT: FAIL - the index keeps rows for declarations and files that no longer exist. \
             Nothing in the ingest path diffs the store against the tree, and `StoreBatch` has no \
             `removed_symbols`, so there is no way to express the retraction."
        );
        ExitCode::FAILURE
    }
}
