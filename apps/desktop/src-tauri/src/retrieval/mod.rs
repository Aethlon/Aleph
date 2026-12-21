pub mod answerability;
pub mod cache;
pub mod compression;
pub mod context_compaction;
pub mod context_expansion;
pub mod evidence_graph_builder;
pub mod evidence_node;
pub mod evidence_path;
pub mod evidence_ranker;
pub mod execution_context;
pub mod executor;
pub mod graphs;
pub mod memory_rag;
pub mod objective_package;
pub mod pipelines;
pub mod planner;
pub mod quality_score;
pub mod query_analysis;
pub mod repo_snapshot;
pub mod smart_context;

// ── New agent-execution sub-modules ─────────────────────────────────────────
pub use crate::orchestrator;
pub use crate::patch;
pub use crate::recovery;
pub use crate::snapshot;
pub use crate::validator;

pub use executor::execute_step;

use crate::indexer::db;
use answerability::AnswerabilityEngine;
use compression::compress_evidence;
use context_expansion::ContextExpansionEngine;
use evidence_ranker::EvidenceRanker;
use execution_context::ExecutionContext;
use quality_score::evaluate_context_quality;
use query_analysis::analyze_query;
use std::time::Instant;
use tauri::AppHandle;

#[tauri::command]
pub async fn retrieve_context(
    app_handle: AppHandle,
    dir: String,
    query: String,
    active_file: Option<String>,
    open_files: Vec<String>,
    recent_commands: Vec<String>,
) -> Result<ExecutionContext, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let start_time = Instant::now();

        // 1. Check warm traversal cache first
        let cache = cache::get_cache();
        let cache_key = format!("{}:{}:{}", dir, query, active_file.as_deref().unwrap_or(""));
        if let Some(cached_ctx) = cache.warm_traversals.lock().get(&cache_key) {
            return Ok(cached_ctx.clone());
        }

        // 2. Query Analysis & Task Classification (categorizes terms)
        let analysis = analyze_query(&query);

        // 3. Connect to project SQLite database
        let conn = db::get_db_connection(&app_handle, &dir)?;

        // 4. Symbol-First Seeding (Query -> Symbol/File Extraction -> DB Retrieval -> Seeds)
        let mut seed_files = Vec::new();
        let mut seed_symbols = Vec::new();

        // Directly query database for symbol terms
        for sym_term in &analysis.symbol_terms {
            if let Ok(syms) =
                evidence_graph_builder::fetch_symbols_by_name(&conn, sym_term, "seed_symbol")
            {
                for sym_node in syms {
                    if !seed_symbols.contains(&sym_node.name) {
                        seed_symbols.push(sym_node.name.clone());
                    }
                    if !seed_files.contains(&sym_node.file_path) {
                        seed_files.push(sym_node.file_path.clone());
                    }
                }
            }
        }

        // Directly query database for file terms
        for file_term in &analysis.file_terms {
            if let Ok(paths) = evidence_graph_builder::query_files_by_name(&conn, file_term) {
                for path in paths {
                    if !seed_files.contains(&path) {
                        seed_files.push(path);
                    }
                }
            }
        }

        // Fallback: If both symbol and file seed pools are empty, use pipelines with concept terms to search DB
        if seed_files.is_empty() && seed_symbols.is_empty() {
            let db_path = db::get_db_path(&app_handle, &dir)?;
            let pipeline_results = pipelines::run_pipelines(
                db_path,
                &analysis.concept_terms,
                active_file.clone(),
                &open_files,
                &recent_commands,
            )?;

            for r in pipeline_results.iter().take(5) {
                if !seed_files.contains(&r.file_path) {
                    seed_files.push(r.file_path.clone());
                }
                for m in &r.matches {
                    if m.kind == "symbol" && m.text.starts_with("Symbol declaration: ") {
                        let parts: Vec<&str> = m.text["Symbol declaration: ".len()..]
                            .splitn(2, ' ')
                            .collect();
                        if let Some(&sym_name) = parts.first() {
                            let name_clean = sym_name
                                .trim_end_matches(|c: char| !c.is_alphanumeric() && c != '_');
                            if !name_clean.is_empty()
                                && !seed_symbols.contains(&name_clean.to_string())
                            {
                                seed_symbols.push(name_clean.to_string());
                            }
                        }
                    }
                }
            }
        }

        if let Some(ref af) = active_file {
            if !seed_files.contains(af) {
                seed_files.push(af.clone());
            }
        }

        // 5. Context Expansion decision loop and Graph Building
        let ranker = EvidenceRanker::new(
            active_file.clone(),
            &open_files,
            &analysis.symbol_terms,
            &analysis.concept_terms,
        );

        let expansion_engine = ContextExpansionEngine::new(2, 40, 80);
        let (mut graph, traces) = expansion_engine.run_expansion(
            &conn,
            &seed_symbols,
            &seed_files,
            &analysis.task_type,
            &analysis.concept_terms,
            &ranker,
        )?;

        // 5b. Memory Lookups — query knowledge, plans, and decisions
        let knowledge_facts =
            match crate::memory::schema::get_memory_db_connection(&app_handle, &dir) {
                Ok(mem_conn) => {
                    let mut facts = Vec::new();
                    for term in analysis
                        .concept_terms
                        .iter()
                        .chain(analysis.symbol_terms.iter())
                        .take(3)
                    {
                        // `knowledge_facts.value` is sealed, so no SQL predicate can see
                        // inside it; `search_by_query` owns the key-then-value matching
                        // and the over-fetch that keeps sealing from truncating the answer.
                        facts.extend(
                            crate::memory::knowledge::search_by_query(&mem_conn, term, 3)
                                .unwrap_or_default(),
                        );
                    }
                    facts
                }
                Err(_) => Vec::new(),
            };

        let similar_plans =
            futures::executor::block_on(crate::memory::planning::find_similar_plans(
                app_handle.clone(),
                dir.clone(),
                query.clone(),
                Some(3),
            ))
            .unwrap_or_default();

        let related_decisions = futures::executor::block_on(
            crate::memory::decision::get_decisions(app_handle.clone(), dir.clone(), Some(3)),
        )
        .unwrap_or_default();

        // 6. Evidence Ranker (penalize/promote/re-rank) - re-apply to full expanded graph
        let mut ranked_nodes: Vec<_> = graph.nodes.values().cloned().collect();
        ranker.rank_nodes(&mut ranked_nodes);

        // Update graph nodes with final scores
        for node in &ranked_nodes {
            if let Some(n) = graph.nodes.get_mut(&node.id) {
                n.importance_score = node.importance_score;
            }
        }

        // 7. Compression / Deduplication
        let compressed_segments = compress_evidence(&ranked_nodes, &analysis.task_type);

        // 8. Context Quality & Proof-Based Answerability evaluation
        let quality_eval = evaluate_context_quality(&ranked_nodes, &analysis.symbol_terms);
        let (_can_answer, confidence_score, evidence_paths) = AnswerabilityEngine::assess(
            &graph,
            &analysis.task_type,
            &analysis.symbol_terms,
            &analysis.concept_terms,
            &analysis.file_terms,
        );

        let mut quality = quality_eval;
        quality.answerability_score = confidence_score; // Override with proof-based answerability score

        // 9. Trace dependency path relations from graph edges
        let mut dependency_paths = Vec::new();
        for (from_id, edges) in &graph.edges {
            for (to_id, edge_type) in edges {
                dependency_paths.push(format!("{} -[{:?}]-> {}", from_id, edge_type, to_id));
            }
        }

        // 10. Construct Immutable ExecutionContext
        let execution_context = ExecutionContext {
            task_type: analysis.task_type.clone(),
            query_terms: analysis.symbol_terms.clone(),
            ranked_nodes,
            compressed_segments,
            quality,
            traces,
            evidence_paths,
            primary_symbols: analysis.symbol_terms.clone(),
            dependency_paths,
            knowledge_facts,
            similar_plans,
            related_decisions,
        };

        // 11. Cache ExecutionContext
        cache
            .warm_traversals
            .lock()
            .insert(cache_key, execution_context.clone());

        let execution_ms = start_time.elapsed().as_millis();
        tracing::info!("retrieve_context execution took {}ms", execution_ms);

        Ok(execution_context)
    })
    .await
    .map_err(|e| format!("retrieve_context join failed: {}", e))?
}

#[tauri::command]
pub async fn plan_task(context: ExecutionContext) -> Result<planner::ExecutionPlan, String> {
    tauri::async_runtime::spawn_blocking(move || Ok(planner::ExecutionPlan::build(&context)))
        .await
        .map_err(|e| format!("plan_task join failed: {}", e))?
}
