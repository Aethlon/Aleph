//! Naive vs delta: the benchmark VANTA's claim rests on.
//!
//! Runs the same change through the legacy transitive-impact walk and through the
//! influence matrix, on a generated repository, and reports both. The exit code
//! is non-zero if the two ever disagree about what was reached — a speedup bought
//! by reaching fewer entities is a bug, and this is the check that catches it.
//!
//! ```text
//! cargo run --release -p vanta-lab --example naive_vs_delta
//! ```

use std::process::ExitCode;

use vanta_core::{ChangeClass, EntityId, Level};
use vanta_incremental::{
    classify_batch, ChangeBatcher, ChangeSet, DeltaEngine, FileChange, FileEvent,
};
use vanta_index::{InfluenceMatrix, FLOOR};
use vanta_lab::falsify::{compare_symbols, judge, NaiveWalker};
use vanta_lab::synthetic::{call_evidence, edited, generate, reformatted, Shape, CALL_CHANNEL};
use vanta_lab::Report;

fn main() -> ExitCode {
    println!();
    println!("  naive_vs_delta — legacy walk vs incremental influence matrix");
    println!("  {}", "=".repeat(78));

    let mut report = Report::new();

    for shape in [Shape::small(), Shape::medium(), Shape::large()] {
        println!();
        println!(
            "  repository: {} files, ~{} symbols, ~{} edges",
            shape.files,
            shape.total_symbols(),
            shape.total_edges()
        );
        println!("  {}", "-".repeat(78));

        let repo = generate(shape);
        let mut matrix = InfluenceMatrix::new();

        for symbol in &repo.symbols {
            if let Err(e) = matrix.declare(symbol.file, symbol.id) {
                eprintln!("declare failed: {e}");
                return ExitCode::from(1);
            }
        }
        for (caller, callee) in &repo.calls {
            if let Err(e) =
                matrix.add_symmetric(*caller, *callee, CALL_CHANNEL, 1.0, call_evidence(*callee))
            {
                eprintln!("edge failed: {e}");
                return ExitCode::from(1);
            }
        }
        let naive = NaiveWalker::from_calls(&repo.calls);
        println!(
            "  indexed: {} files, {} symbols, {} edges",
            matrix.file_count(),
            matrix.symbol_count(),
            matrix.edge_count()
        );

        // One changed file, one changed symbol, at each severity.
        let target_symbol = repo.symbols[shape.total_symbols() / 2].clone();
        let seeds = vec![target_symbol.id];

        println!();
        println!(
            "  {:<22} {:>9} {:>9} {:>11} {:>11} {:>9}  {}",
            "change", "legacy", "vanta", "legacy us", "vanta us", "speedup", "invariants"
        );
        println!("  {}", "-".repeat(90));

        for (label, class) in [
            ("reformat (no change)", ChangeClass::Unchanged),
            ("body only", ChangeClass::BodyChange),
            ("dependency set", ChangeClass::DependencyChange),
            ("signature", ChangeClass::InterfaceChange),
            ("structure", ChangeClass::StructuralChange),
            ("identity", ChangeClass::IdentityChange),
            ("created", ChangeClass::Created),
        ] {
            let comparison = compare_symbols(&matrix, &naive, &seeds, class, 2);
            let verdict = judge(&matrix, &naive, &seeds, class, 2);
            let invariants = if verdict.all_hold() {
                "ok".to_string()
            } else {
                verdict.describe()
            };
            println!(
                "  {:<22} {:>9} {:>9} {:>11} {:>11} {:>9}  {}",
                label,
                comparison.naive.reached,
                comparison.fast.reached,
                comparison.naive.micros,
                comparison.fast.micros,
                comparison
                    .speedup()
                    .map(|s| format!("{s:.1}x"))
                    .unwrap_or_else(|| "-".to_string()),
                invariants,
            );
            if !verdict.all_hold() {
                report.record(vanta_lab::Verdict::fail(
                    "the incremental frontier is sound and local",
                    format!("{} files, {label}: {}", shape.files, verdict.describe()),
                ));
            }
        }

        // The headline claim, measured where it matters: many changed files, and
        // the work each approach does.
        let changed: Vec<EntityId> = (0..shape.files.min(50)).map(|i| repo.file_id(i)).collect();
        let mut seeds: Vec<EntityId> = Vec::new();
        for file in &changed {
            if let Some(symbols) = matrix.symbols_of(*file) {
                for bits in symbols.iter() {
                    seeds.push(EntityId::from_raw(bits as u64));
                }
            }
        }
        let bulk = compare_symbols(&matrix, &naive, &seeds, ChangeClass::InterfaceChange, 1);
        println!();
        println!(
            "  bulk: {} files / {} symbols changed, signature level",
            changed.len(),
            seeds.len()
        );
        println!(
            "    legacy reached {:>8}  in {:>8} us",
            bulk.naive.reached, bulk.naive.micros
        );
        println!(
            "    vanta  reached {:>8}  in {:>8} us   ({})",
            bulk.fast.reached,
            bulk.fast.micros,
            bulk.speedup()
                .map(|s| format!("{s:.1}x faster"))
                .unwrap_or_else(|| "n/a".into())
        );
        let bulk_verdict = judge(&matrix, &naive, &seeds, ChangeClass::InterfaceChange, 1);
        if !bulk_verdict.all_hold() {
            report.record(vanta_lab::Verdict::fail(
                "a bulk signature change stays sound",
                bulk_verdict.describe(),
            ));
        }
    }

    // The design claims that are cheap to check and easy to break.
    println!();
    println!("  behavioural claims");
    println!("  {}", "-".repeat(78));
    behavioural_claims(&mut report);

    report.print();
    if report.all_hold() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

/// Claims about what a change should cost, rather than how long it takes.
fn behavioural_claims(report: &mut Report) {
    let repo = generate(Shape::medium());
    let mut matrix = InfluenceMatrix::new();
    for symbol in &repo.symbols {
        matrix.declare(symbol.file, symbol.id).expect("declare");
    }
    for (caller, callee) in &repo.calls {
        matrix
            .add_symmetric(*caller, *callee, CALL_CHANNEL, 1.0, call_evidence(*callee))
            .expect("edge");
    }

    // 1. A reformat reaches nothing.
    let file = repo.file(0);
    let reformatted = reformatted(file);
    let same = reformatted.fingerprint.ast == file.fingerprint.ast
        && reformatted.fingerprint.content != file.fingerprint.content;
    let frontier = matrix.frontier_for_files(&[file.id], ChangeClass::Unchanged, FLOOR, 1);
    report.record(if same && frontier.is_empty() {
        vanta_lab::Verdict::pass(
            "a reformat moves bytes and reaches nothing",
            format!(
                "content moved, ast held, frontier {} entities",
                frontier.len()
            ),
        )
    } else {
        vanta_lab::Verdict::fail(
            "a reformat moves bytes and reaches nothing",
            format!("ast held: {same}, frontier {} entities", frontier.len()),
        )
    });

    // 2. A body edit reaches nothing outside its file.
    let symbol = &repo.symbols[5];
    let body_edit = edited(symbol, Level::Body);
    let classified = vanta_core::classify_symbol(&symbol.fingerprint, &body_edit.fingerprint);
    let class = ChangeClass::from_level(classified, symbol.fingerprint.has_behavior());
    let frontier = matrix.frontier_for_files(&[symbol.file], class, FLOOR, 1);
    report.record(if class == ChangeClass::BodyChange && frontier.is_empty() {
        vanta_lab::Verdict::pass(
            "a body edit is local",
            format!("classified {class:?}, frontier {} entities", frontier.len()),
        )
    } else {
        vanta_lab::Verdict::fail(
            "a body edit is local",
            format!("classified {class:?}, frontier {} entities", frontier.len()),
        )
    });

    // 3. A signature change does reach callers.
    let symbol = &repo.symbols[50];
    let signature = edited(symbol, Level::Interface);
    let classified = vanta_core::classify_symbol(&symbol.fingerprint, &signature.fingerprint);
    let class = ChangeClass::from_level(classified, symbol.fingerprint.has_behavior());
    let frontier = matrix.frontier_for_symbols(&[symbol.id], class, FLOOR, 1);
    report.record(
        if class == ChangeClass::InterfaceChange && !frontier.is_empty() {
            vanta_lab::Verdict::pass(
                "a signature change reaches its callers",
                format!("classified {class:?}, reached {} callers", frontier.len()),
            )
        } else {
            vanta_lab::Verdict::fail(
                "a signature change reaches its callers",
                format!("classified {class:?}, reached {} callers", frontier.len()),
            )
        },
    );

    // 4. The end-to-end path: events in, one revision out, no escape.
    let mut batcher = ChangeBatcher::new(300);
    let before = repo.symbols[0].fingerprint;
    let after = edited(&repo.symbols[0], Level::Body).fingerprint;
    let mut change = FileChange::new(&repo.file(0).path, FileEvent::Modified);
    change = change.with_symbols(
        [(repo.symbols[0].qualified_name.clone(), before)]
            .into_iter()
            .collect(),
        [(repo.symbols[0].qualified_name.clone(), after)]
            .into_iter()
            .collect(),
    );
    batcher.ingest(change, 1_000);
    let changeset: ChangeSet = batcher.flush(None).expect("a batch");
    let classification = classify_batch(&changeset);
    let mut engine = DeltaEngine::new();
    let ids = std::collections::BTreeMap::from([(repo.file(0).path.clone(), repo.file_id(0))]);
    let transaction = engine.build(&changeset, &classification, &ids);
    report.record(
        if !transaction.impact.escapes() && classification.channels.is_empty() {
            vanta_lab::Verdict::pass(
                "a body-only batch commits one revision and escapes nothing",
                format!(
                    "revision -> {}, channels touched {:?}, symbols changed {}",
                    transaction.target_revision.value(),
                    transaction.impact.channels_touched,
                    transaction.symbol_changes.len()
                ),
            )
        } else {
            vanta_lab::Verdict::fail(
                "a body-only batch commits one revision and escapes nothing",
                format!(
                    "escapes: {}, channels {:?}",
                    transaction.impact.escapes(),
                    transaction.impact.channels_touched
                ),
            )
        },
    );
}
