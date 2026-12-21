//! Measure `Index::apply` against `Index::force_rebuild` on a real store.
//!
//! The claim under test: applying a batch used to cost a full `rebuild`, i.e. a
//! read of every row already written, so ingesting N chunks cost O(N^2) and
//! indexing a repository got slower the further it got. This measures both
//! shapes against a store that already holds a real repository, so the numbers
//! are about real row counts rather than a fixture.
//!
//! ```text
//! cargo run --release -p vanta-lab --example fold_vs_rebuild -- <store.db> [batches]
//! ```

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use vanta_core::{EntityAllocator, EntityId, FileEntity, SymbolEntity};
use vanta_index::store::{Index, StoreBatch};
use vanta_parser::parse::ParseEngine;

fn one_file_batch(
    path: &str,
    content: &str,
    index: &Index,
    engine: &mut ParseEngine,
    ids: &mut EntityAllocator,
    by_qualified: &mut BTreeMap<(u64, String), u64>,
    revision: u64,
) -> Option<StoreBatch> {
    let unit = engine.parse_file(Path::new(path), content).ok()?;
    let file_id = index
        .direct()
        .id_of_path(path)
        .unwrap_or_else(|| ids.allocate());
    let mut file = FileEntity::new(file_id, path.to_string(), unit.language.clone());
    file.size = content.len() as u64;
    file.fingerprint = unit.fingerprint;

    let mut batch = StoreBatch {
        revision: vanta_core::Revision::new(revision),
        committed_ms: 1,
        ..Default::default()
    };
    batch.files.push(file);
    let mut local: BTreeMap<String, EntityId> = BTreeMap::new();
    for symbol in &unit.symbols {
        let key = (file_id.raw(), symbol.qualified_name.clone());
        let id = EntityId::from_raw(
            *by_qualified
                .entry(key)
                .or_insert_with(|| ids.allocate().raw()),
        );
        local.insert(symbol.qualified_name.clone(), id);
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
    Some(batch)
}

fn main() {
    let store = PathBuf::from(
        std::env::args()
            .nth(1)
            .unwrap_or_else(|| "target/vanta-zed-throwaway.db".into()),
    );
    let rounds: u32 = std::env::args()
        .nth(2)
        .and_then(|s| s.parse().ok())
        .unwrap_or(64);

    let mut index = Index::open(&store.to_string_lossy(), false).expect("open the store");
    let base = index.stats();
    println!(
        "store: {} files / {} symbols / {} edges",
        base.files, base.symbols, base.edges
    );
    if base.files == 0 {
        eprintln!("store is empty; run ingest_real_project first");
        std::process::exit(2);
    }

    let mut engine = ParseEngine::builtin().expect("grammars");
    // Resume past the store's highest id and re-key `(file, qualified name)` from
    // the rows already written, exactly as `VantaService::adopt_store_rows` does:
    // an allocator starting at zero would hand out ids that collide with rows
    // this store already holds.
    let rows = index.store().load_all().expect("load rows");
    let highest = rows
        .symbols
        .iter()
        .map(|s| (s.id.raw() >> 16) as u32)
        .chain(rows.files.iter().map(|f| (f.id.raw() >> 16) as u32))
        .max()
        .unwrap_or(0);
    let mut ids = EntityAllocator::resume_from(0, highest);
    let mut by_qualified: BTreeMap<(u64, String), u64> = BTreeMap::new();
    for symbol in &rows.symbols {
        by_qualified.insert(
            (symbol.file.raw(), symbol.qualified_name.clone()),
            symbol.id.raw(),
        );
    }

    // A batch that touches a real file, so `apply` has real work to do.
    let sample: Vec<(String, String)> = ["crates/zed/src/main.rs", "crates/zed/src/zed.rs"]
        .iter()
        .filter_map(|p| {
            std::fs::read_to_string(Path::new(&store).parent().unwrap_or(Path::new(".")).join(p))
                .ok()
                .or_else(|| {
                    std::env::var("VANTA_SAMPLE_DIR")
                        .ok()
                        .and_then(|d| std::fs::read_to_string(Path::new(&d).join(p)).ok())
                })
                .map(|c| (p.to_string(), c))
        })
        .collect();
    if sample.is_empty() {
        eprintln!("set VANTA_SAMPLE_DIR to the repository root; no sample file found");
        std::process::exit(2);
    }

    // -- fold: `Index::apply` --------------------------------------------------
    let mut apply_total = 0f64;
    let mut apply_n = 0u32;
    for r in 0..rounds {
        let batch = one_file_batch(
            &sample[0].0,
            &sample[0].1,
            &index,
            &mut engine,
            &mut ids,
            &mut by_qualified,
            base.revision + r as u64 + 1,
        )
        .expect("batch");
        let symbols = batch.symbols.len().max(1);
        let started = Instant::now();
        index.apply(&batch).expect("apply");
        let elapsed = started.elapsed().as_secs_f64();
        apply_total += elapsed;
        apply_n += 1;
        println!("  apply  round {r}: {:.4} s ({} symbols)", elapsed, symbols);
    }

    // -- rebuild: the shape `apply` used to have -------------------------------
    let mut rebuild_total = 0f64;
    for r in 0..rounds.min(8) {
        let started = Instant::now();
        index.force_rebuild().expect("rebuild");
        let elapsed = started.elapsed().as_secs_f64();
        rebuild_total += elapsed;
        println!("  rebuild round {r}: {:.4} s", elapsed);
    }
    let rebuild_n = rounds.min(8).max(1);

    let apply_avg = apply_total / apply_n as f64;
    let rebuild_avg = rebuild_total / rebuild_n as f64;
    println!();
    println!("apply   average: {apply_avg:.4} s/batch");
    println!("rebuild average: {rebuild_avg:.4} s/batch");
    println!(
        "ratio   : {:.1}x - a per-batch rebuild costs the whole repository, not the batch",
        rebuild_avg / apply_avg.max(1e-9)
    );
    println!(
        "projected cost of a {}k-batch cold ingest at this repository size:",
        base.files / 1000
    );
    println!("  fold   : {:.1} s", apply_avg * base.files as f64);
    println!("  rebuild: {:.0} s", rebuild_avg * base.files as f64);
}
