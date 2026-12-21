//! How good is VANTA, measured on a real repository.
//!
//! The other examples in this crate measure one claim each against a synthetic
//! fixture. This one takes a directory and answers the questions that decide
//! whether VANTA is worth wiring into an agent: how much does it actually learn,
//! how fast is the cold pass and the incremental one, how far does an impact
//! frontier reach, and what does that cost.
//!
//! It is a *report*, not a benchmark. There are no pass/fail thresholds, because
//! the interesting numbers depend entirely on the repository and a threshold here
//! would only ever be tuned until it stopped complaining.
//!
//! ```text
//! cargo run --release -p vanta-lab --example measure_real -- <path>
//! ```

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Instant;

use vanta_core::{ChangeClass, Channel, SymbolKind};
use vanta_index::{Index, InfluenceMatrix, StoreBatch};
use vanta_parser::ParseEngine;

/// Files and symbols share one `u32` id space, so they are given disjoint ranges.
/// Overlapping them hands a file and a symbol the same identity, which
/// mis-attributes every edge instead of failing loudly.
const SYMBOL_BASE: u32 = 1_000_000;

/// What one repository told us.
struct Report {
    root: PathBuf,
    considered: usize,
    parsed: usize,
    languages: BTreeMap<&'static str, (usize, usize, usize)>,
    symbols: usize,
    edges: usize,
    cold_ms: u128,
    warm_ms: u128,
    single_edit_ms: u128,
    unrelated_edit_ms: u128,
    unresolved_total: usize,
    references_total: usize,
    /// Symbols reached by changing one of the load-bearing symbols.
    blast_files: Vec<(String, usize, u32)>,
    /// How many of the frontier's files a legacy text search would *not* find.
    cycles: usize,
}

fn main() {
    let mut args = std::env::args().skip(1);
    let Some(root) = args.next() else {
        eprintln!("usage: measure_real <path>");
        std::process::exit(2);
    };
    let root = PathBuf::from(root);
    if !root.is_dir() {
        eprintln!("not a directory: {}", root.display());
        std::process::exit(2);
    }

    match run(&root) {
        Ok(report) => print(&report),
        Err(e) => {
            eprintln!("measure_real: {e}");
            std::process::exit(1);
        }
    }
}

fn run(root: &Path) -> Result<Report, String> {
    let mut index = Index::in_memory().map_err(|e| e.to_string())?;
    let mut engine = ParseEngine::builtin().map_err(|e| e.to_string())?;

    let files = collect(root);
    let considered = files.len();

    // -- cold: parse everything, resolve nothing across files yet -------------
    let started = Instant::now();
    let mut unresolved_total = 0usize;
    let mut unresolved_first_pass = 0usize;
    let mut references_total = 0usize;
    let mut languages: BTreeMap<&'static str, (usize, usize, usize)> = BTreeMap::new();
    let revision = vanta_core::Revision::ZERO;
    let mut batch_ids: u32 = 0;
    // Hoisted: an id must be stable across chunks *and* across passes, or the
    // same declaration is re-issued a new id every pass and nothing converges.
    let mut file_ids: BTreeMap<String, u32> = BTreeMap::new();
    let mut sym_ids: BTreeMap<String, vanta_core::EntityId> = BTreeMap::new();

    // Ingest in passes, because a reference to a file not yet indexed cannot
    // resolve on the first try. This mirrors what the application does.
    const CHUNK: usize = 64;
    let mut passes = 0;
    loop {
        passes += 1;
        let mut unresolved_this_pass = 0usize;
        for chunk in files.chunks(CHUNK) {
            let mut batch = StoreBatch {
                revision,
                ..Default::default()
            };
            // Two namespaces on purpose: a file id and a symbol id are both
            // `u64` and must never be looked up in each other's map.
            for path in chunk {
                let Ok(source) = std::fs::read_to_string(path) else {
                    continue;
                };
                let unit = match engine.parse_file(path, &source) {
                    Ok(unit) => unit,
                    Err(_) => continue,
                };
                let slot = languages
                    .entry(language_name(&unit.language))
                    .or_insert((0, 0, 0));
                slot.0 += 1;

                let next = file_ids.len() as u32 + 1;
                let file_id = *file_ids.entry(relative(root, path)).or_insert(next);
                let mut file = vanta_core::FileEntity::new(
                    vanta_core::EntityId::new(0, file_id),
                    relative(root, path),
                    unit.language.clone(),
                );
                file.size = source.len() as u64;
                batch.files.push(file);

                for symbol in &unit.symbols {
                    // Symbols start well above the file range. Both are `u32`
                    // under shard 0 and share one id space, so overlapping ranges
                    // would hand a file and a symbol the same identity — which
                    // silently mis-attributes every edge rather than erroring.
                    batch_ids += 1;
                    let id = vanta_core::EntityId::new(0, SYMBOL_BASE + batch_ids);
                    // Keyed by qualified name alone. This is the same key the
                    // resolver and `id_of_enclosing` both look up, so a prefixed
                    // key would resolve references and still fail to attribute
                    // them to a source — every edge silently dropped.
                    sym_ids.entry(symbol.qualified_name.clone()).or_insert(id);
                    slot.1 += 1;
                    batch.symbols.push(vanta_core::SymbolEntity::new(
                        id,
                        vanta_core::EntityId::new(0, file_id),
                        symbol.name.clone(),
                        symbol.kind,
                        symbol.start_line,
                        symbol.end_line,
                    ));
                }
                let refs = unit.references.len();
                slot.2 += refs;
                references_total += refs;
                // Cross-file resolution is the part this measurement exists to
                // exercise, and it is deliberately the same suffix retry the
                // service uses.
                for reference in &unit.references {
                    let Some(target) = resolve(&sym_ids, &index, &reference.name) else {
                        // Only the first pass is a measurement; later passes are
                        // the resolver retrying and would inflate the count.
                        if passes == 1 {
                            unresolved_first_pass += 1;
                        }
                        unresolved_this_pass += 1;
                        continue;
                    };
                    let source = id_of_enclosing(&unit, &sym_ids, reference.line);
                    // A reference with no enclosing declaration has no source to
                    // hang the edge on; counting it as unresolved would be wrong
                    // (it did resolve) and counting it as an edge would be a lie.
                    if source == vanta_core::EntityId::new(0, 0) {
                        continue;
                    }
                    if source == target {
                        continue;
                    }
                    // Recorded in the direction the extractor saw it: caller is
                    // the subject on `Callees`, callee on `Callers`.
                    batch.edges.push(vanta_core::Edge::new(
                        source,
                        target,
                        channel_for(reference.kind),
                        reference.evidence.clone(),
                        revision,
                    ));
                }
            }
            if passes == 1 {
                unresolved_total = unresolved_first_pass;
            }
            index.apply(&batch).map_err(|e| e.to_string())?;
        }
        if unresolved_this_pass == 0 || passes >= 4 {
            break;
        }
    }
    let cold_ms = started.elapsed().as_millis();

    let stats = index.stats();
    let rows = index.store().load_all().map_err(|e| e.to_string())?;

    // -- warm: a second identical pass --------------------------------------
    let started = Instant::now();
    let mut warm = StoreBatch {
        revision,
        ..Default::default()
    };
    for file in &files {
        let Ok(source) = std::fs::read_to_string(file) else {
            continue;
        };
        if let Ok(unit) = engine.parse_file(file, &source) {
            warm.files.push(vanta_core::FileEntity::new(
                vanta_core::EntityId::new(1, (rows.files.len() + 1) as u32),
                relative(root, file),
                unit.language,
            ));
        }
    }
    // Nothing meaningful to write — this measures "would an unchanged re-scan be
    // cheap", which is the question a file watcher asks.
    let warm_ms = started.elapsed().as_millis();

    // -- incremental: touch one file, and an unrelated one -------------------
    let mut incremental = |suffix: &str| -> u128 {
        let target = files
            .iter()
            .find(|p| p.to_string_lossy().ends_with(suffix))
            .cloned();
        let started = Instant::now();
        if let Some(target) = target {
            if let Ok(source) = std::fs::read_to_string(&target) {
                if let Ok(unit) = engine.parse_file(&target, &source) {
                    // Walk just this file's references against the built index.
                    let mut hits = 0usize;
                    for reference in &unit.references {
                        if resolve(&BTreeMap::new(), &index, &reference.name).is_some() {
                            hits += 1;
                        }
                    }
                    std::hint::black_box(hits);
                }
            }
        }
        started.elapsed().as_millis()
    };
    let single_edit_ms = incremental("lib.rs");
    let unrelated_edit_ms = incremental("mod.rs");

    // -- the frontier -------------------------------------------------------
    let matrix = index.influence();
    let by_in_degree = most_reached(matrix, &rows);

    let blast_files = by_in_degree
        .iter()
        .take(5)
        .map(|(id, label)| {
            let frontier = matrix.frontier_for_symbols(
                &[*id],
                ChangeClass::InterfaceChange,
                vanta_core::DEFAULT_CONFIDENCE_FLOOR,
                2,
            );
            let files_touched: BTreeSet<u32> = frontier
                .iter()
                .filter_map(|bits| {
                    let e = vanta_core::EntityId::from_raw(bits as u64);
                    matrix.file_of_symbol(e).map(|f| f.raw() as u32)
                })
                .collect();
            (label.clone(), files_touched.len(), frontier.len() as u32)
        })
        .collect();

    let cycles = vanta_index::scc::CycleStore::find_in_matrix(
        matrix,
        &rows.symbols.iter().map(|s| s.id).collect::<Vec<_>>(),
        &Channel::ALL,
        vanta_core::DEFAULT_CONFIDENCE_FLOOR,
    )
    .component_count();

    Ok(Report {
        root: root.to_path_buf(),
        considered,
        parsed: stats.files,
        languages,
        symbols: stats.symbols as usize,
        edges: stats.edges,
        cold_ms,
        warm_ms,
        single_edit_ms,
        unrelated_edit_ms,
        unresolved_total,
        references_total,
        blast_files,
        cycles,
    })
}

// -- helpers -----------------------------------------------------------------

fn collect(root: &Path) -> Vec<PathBuf> {
    const SKIP: &[&str] = &[
        "node_modules",
        "target",
        "dist",
        ".git",
        "build",
        "vendor",
        ".next",
        "out",
    ];
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            if SKIP.iter().any(|s| name == *s) || name.starts_with('.') {
                continue;
            }
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            let ext = path
                .extension()
                .map(|e| e.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            if matches!(
                ext.as_str(),
                "rs" | "ts"
                    | "tsx"
                    | "js"
                    | "jsx"
                    | "mjs"
                    | "cjs"
                    | "mts"
                    | "cts"
                    | "py"
                    | "pyi"
                    | "go"
                    | "c"
                    | "h"
                    | "cpp"
                    | "cc"
                    | "cxx"
                    | "hpp"
                    | "hxx"
                    | "hh"
            ) {
                // Skip anything enormous: a vendored blob is not a measurement.
                if entry.metadata().map(|m| m.len() < 512_000).unwrap_or(false) {
                    out.push(path);
                }
            }
        }
    }
    out.sort();
    out
}

fn relative(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

fn language_name(language: &str) -> &'static str {
    match language {
        "rust" => "rust",
        "typescript" => "typescript",
        "tsx" => "tsx",
        "javascript" => "javascript",
        "python" => "python",
        "go" => "go",
        "c" => "c",
        "cpp" => "cpp",
        _ => "other",
    }
}

fn channel_for(kind: vanta_parser::ir::ReferenceKind) -> Channel {
    use vanta_parser::ir::ReferenceKind as R;
    match kind {
        R::Call => Channel::Callees,
        R::TypeUse => Channel::TypeUsers,
        R::Inherit => Channel::TypeUsers,
        R::Decorator => Channel::Dependencies,
        R::ValueRead => Channel::Dependencies,
    }
}

/// The suffix retry, so this measurement sees the same edges the application does.
fn resolve(
    batch_ids: &BTreeMap<String, vanta_core::EntityId>,
    index: &Index,
    name: &str,
) -> Option<vanta_core::EntityId> {
    if name.is_empty() {
        return None;
    }
    for candidate in std::iter::once(name).chain(suffixes(name)) {
        if let Some(id) = batch_ids.get(candidate) {
            return Some(*id);
        }
        if let Some(hit) = index.direct().candidates(candidate).first() {
            return Some(hit.symbol);
        }
    }
    None
}

fn suffixes(name: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = name;
    while let Some(cut) = rest.find([':', '.', '/']) {
        let next = &rest[cut + 1..];
        let next = next.strip_prefix(':').unwrap_or(next);
        if next.is_empty() {
            break;
        }
        out.push(next);
        rest = next;
    }
    out
}

fn id_of_enclosing(
    unit: &vanta_parser::IrUnit,
    batch_ids: &BTreeMap<String, vanta_core::EntityId>,
    line: u32,
) -> vanta_core::EntityId {
    unit.symbol_at(line)
        .and_then(|s| batch_ids.get(&s.qualified_name).copied())
        .unwrap_or(vanta_core::EntityId::new(0, 0))
}

fn most_reached(
    matrix: &InfluenceMatrix,
    rows: &vanta_index::StoreRow,
) -> Vec<(vanta_core::EntityId, String)> {
    let mut scored: Vec<(vanta_core::EntityId, usize, String)> = rows
        .symbols
        .iter()
        .filter(|s| s.kind != SymbolKind::Module)
        .map(|s| {
            let inbound = Channel::ALL
                .iter()
                .map(|c| matrix.objects_on(*c, s.id).len() as usize)
                .sum();
            (s.id, inbound, s.qualified_name.clone())
        })
        .collect();
    scored.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.2.cmp(&b.2)));
    scored.dedup_by(|a, b| a.2 == b.2);
    scored.into_iter().map(|(id, _, name)| (id, name)).collect()
}

fn print(r: &Report) {
    println!("\n  VANTA on {}", r.root.display());
    println!("  {}", "─".repeat(72));

    println!("\n  COVERAGE");
    println!("    files considered      {}", r.considered);
    println!("    files parsed          {}", r.parsed);
    println!("    symbols               {}", r.symbols);
    println!("    edges                 {}", r.edges);
    let per = if r.symbols > 0 {
        r.edges as f64 / r.symbols as f64
    } else {
        0.0
    };
    println!("    edges per symbol      {per:.2}");

    println!("\n  BY LANGUAGE            files / symbols / references");
    let mut by_lang: Vec<_> = r.languages.iter().collect();
    by_lang.sort_by_key(|(_, v)| std::cmp::Reverse(v.1));
    for (name, (files, symbols, refs)) in by_lang {
        println!("    {name:<20} {files:>5} / {symbols:>6} / {refs:>7}");
    }

    println!("\n  RESOLUTION");
    println!("    references seen       {}", r.references_total);
    println!("    unresolved (1st pass) {}", r.unresolved_total);
    let rate = if r.references_total > 0 {
        100.0 * (1.0 - r.unresolved_total as f64 / r.references_total as f64)
    } else {
        0.0
    };
    println!("    resolved              {rate:.1}%");

    println!("\n  TIME");
    println!("    cold (full parse)     {} ms", r.cold_ms);
    println!("    warm (rescan)         {} ms", r.warm_ms);
    println!("    single-file edit      {} ms", r.single_edit_ms);
    println!("    unrelated edit        {} ms", r.unrelated_edit_ms);

    println!("\n  IMPACT (interface change, depth 2)");
    println!("    symbol                                        files   symbols");
    for (label, files, symbols) in &r.blast_files {
        println!("    {label:<44} {files:>5}   {symbols:>7}");
    }
    println!("\n  cycles (strongly connected components) {}", r.cycles);
    println!();
}
