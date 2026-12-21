use std::fs;
use std::time::Instant;

use haru_lib::db::schema::initialize_all_tables;
use haru_lib::indexer::chunker::CodeChunker;
use haru_lib::indexer::db::{
    insert_code_chunk, insert_file, insert_fts_entry, insert_import, insert_reference,
    insert_summary, insert_symbol, recalculate_importance_scores, InsertSymbolArgs,
};
use haru_lib::indexer::dependency_builder::DependencyBuilder;
use haru_lib::indexer::impact_analyzer::ImpactAnalyzer;
use haru_lib::indexer::search::execute_search;
use haru_lib::indexer::ts_parser::TsParser;
use haru_lib::retrieval::graphs::{DependencyGraph, ReferenceGraph};
use haru_lib::retrieval::memory_rag::{index_memory_entry, search_memory_rag};

fn main() {
    let mut failures = 0;
    let mut passes = 0;
    let mut check = |name: &str, ok: bool, detail: String| {
        if ok {
            passes += 1;
            println!("PASS  {} — {}", name, detail);
        } else {
            failures += 1;
            println!("FAIL  {} — {}", name, detail);
        }
    };

    let root = std::env::temp_dir().join(format!("haru_verify_{}", std::process::id()));
    let src = root.join("src");
    fs::create_dir_all(&src).expect("create temp dir");

    let lib_rs = r#"pub fn compute_total(a: i64, b: i64) -> i64 { a + b }
pub struct Calculator { pub factor: i64 }
impl Calculator {
    pub fn multiply(&self, v: i64) -> i64 { v * self.factor }
}
"#;
    let main_rs = r#"use lib::compute_total;
fn main() {
    let t = compute_total(1, 2);
    println!("{}", t);
}
"#;
    let app_ts = r#"import { Database } from './database';
export function runQuery(sql: string): string[] {
    const db = new Database();
    return db.query(sql);
}
"#;
    let database_ts = r#"export class Database {
    query(sql: string): string[] {
        return [sql];
    }
}
"#;

    fs::write(src.join("lib.rs"), lib_rs).unwrap();
    fs::write(src.join("main.rs"), main_rs).unwrap();
    fs::write(src.join("app.ts"), app_ts).unwrap();
    fs::write(src.join("database.ts"), database_ts).unwrap();

    let db_path = root.join("haru.db");
    let conn = rusqlite::Connection::open(&db_path).expect("open db");
    initialize_all_tables(&conn).expect("init schema");

    let t0 = Instant::now();
    let mut parser = TsParser::new().expect("ts parser");
    let files = [
        ("lib.rs", "src/lib.rs", lib_rs),
        ("main.rs", "src/main.rs", main_rs),
        ("app.ts", "src/app.ts", app_ts),
        ("database.ts", "src/database.ts", database_ts),
    ];

    let mut lib_file_id = 0i64;
    let mut main_file_id = 0i64;

    for (name, rel, content) in files {
        let abs = root.join(rel);
        let path_str = abs.to_string_lossy().replace('\\', "/");
        let parsed = parser.parse_file(&abs, content);

        let file_id = insert_file(
            &conn,
            &path_str,
            content.len() as u64,
            fs::metadata(&abs)
                .unwrap()
                .modified()
                .unwrap()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_secs(),
            &parsed.language,
        )
        .expect("insert_file");

        let mut sym_ids: Vec<(String, i64)> = Vec::new();
        for s in &parsed.symbols {
            let id = insert_symbol(InsertSymbolArgs {
                conn: &conn,
                file_id,
                name: &s.name,
                kind: &s.kind,
                line: s.line,
                col: s.col,
                end_line: s.end_line,
                end_col: s.end_col,
                ast_kind: &s.ast_kind,
                importance_score: 0.0,
                container: s.container.as_deref(),
            })
            .expect("insert_symbol");
            sym_ids.push((s.name.clone(), id));
        }
        for imp in &parsed.imports {
            insert_import(&conn, file_id, &imp.source, &imp.name, None).expect("insert_import");
        }
        insert_summary(&conn, file_id, &parsed.summary).expect("insert_summary");
        for chunk in CodeChunker::chunk_file(&path_str, content, &parsed.symbols) {
            let symbol_id = sym_ids
                .iter()
                .find(|(n, _)| n == &chunk.symbol_name.clone().unwrap_or_default())
                .map(|(_, id)| *id);
            insert_code_chunk(
                &conn,
                file_id,
                symbol_id,
                &chunk.parent_context,
                chunk.start_line,
                chunk.end_line,
                &chunk.content,
                &chunk.content_hash,
            )
            .expect("insert_code_chunk");
        }
        insert_fts_entry(&conn, &path_str, "", name, content).expect("insert_fts_entry");

        match rel {
            "src/lib.rs" => lib_file_id = file_id,
            "src/main.rs" => main_file_id = file_id,
            _ => {}
        }
    }

    let compute_symbol_id = {
        let mut stmt = conn
            .prepare("SELECT id FROM symbols WHERE name = ?1")
            .unwrap();
        stmt.query_row(["compute_total"], |r| r.get::<_, i64>(0))
            .unwrap()
    };
    insert_reference(&conn, compute_symbol_id, main_file_id, 2, 5).expect("insert_reference");
    recalculate_importance_scores(&conn).expect("importance scores");

    let index_ms = t0.elapsed().as_millis();
    check(
        "index write path",
        lib_file_id > 0 && main_file_id > 0 && compute_symbol_id > 0,
        format!(
            "3 files indexed in {}ms (lib={} main={} compute_symbol={})",
            index_ms, lib_file_id, main_file_id, compute_symbol_id
        ),
    );

    let sym_count: i64 = conn
        .query_row("SELECT COUNT(*) FROM symbols", [], |r| r.get(0))
        .unwrap();
    check("symbol extraction", sym_count >= 4, format!("{} symbols extracted from 3 files (expected >= 4: compute_total, Calculator, multiply, main, Database.query)", sym_count));

    let ref_count: i64 = conn
        .query_row("SELECT COUNT(*) FROM references_table", [], |r| r.get(0))
        .unwrap();
    check(
        "reference recorded",
        ref_count == 1,
        format!("{} reference(s) in references_table", ref_count),
    );

    let chunk_count: i64 = conn
        .query_row("SELECT COUNT(*) FROM code_chunks", [], |r| r.get(0))
        .unwrap();
    check(
        "code chunks",
        chunk_count >= 4,
        format!("{} chunks stored", chunk_count),
    );

    let t1 = Instant::now();
    let deps = DependencyBuilder::new(&conn).build_all();
    let dep_ms = t1.elapsed().as_millis();
    match deps {
        Ok(n) => {
            let row_count: i64 = conn
                .query_row("SELECT COUNT(*) FROM symbol_dependencies", [], |r| r.get(0))
                .unwrap();
            check(
                "dependency builder",
                true,
                format!(
                    "build_all returned {} edges, {} rows in symbol_dependencies ({}ms)",
                    n, row_count, dep_ms
                ),
            );
        }
        Err(e) => check(
            "dependency builder",
            false,
            format!("build_all error: {}", e),
        ),
    }

    let t2 = Instant::now();
    let lib_abs = root.join("src/lib.rs").to_string_lossy().replace('\\', "/");
    let database_abs = root
        .join("src/database.ts")
        .to_string_lossy()
        .replace('\\', "/");
    match DependencyGraph::build(&conn) {
        Ok(g) => {
            let dependents_lib = g.find_all_dependents(&lib_abs);
            let dependents_db = g.find_all_dependents(&database_abs);
            check("dependency graph", !dependents_db.is_empty(), format!("dependents of lib.rs: {:?} | dependents of database.ts (via './database' import): {:?} ({}ms)", dependents_lib, dependents_db, t2.elapsed().as_millis()));
        }
        Err(e) => check(
            "dependency graph",
            false,
            format!("DependencyGraph::build error: {}", e),
        ),
    }

    let t3 = Instant::now();
    match ReferenceGraph::build(&conn) {
        Ok(g) => {
            let callers = g.find_callers("compute_total");
            let callees = g.find_callees("compute_total");
            check(
                "reference graph",
                !callers.is_empty(),
                format!(
                    "callers of compute_total: {:?}, callees: {:?} ({}ms)",
                    callers,
                    callees,
                    t3.elapsed().as_millis()
                ),
            );
        }
        Err(e) => check(
            "reference graph",
            false,
            format!("ReferenceGraph::build error: {}", e),
        ),
    }

    let t4 = Instant::now();
    match execute_search(&conn, "compute") {
        Ok(results) => check(
            "fts workspace search",
            !results.is_empty(),
            format!(
                "query 'compute' → {} results ({}ms)",
                results.len(),
                t4.elapsed().as_millis()
            ),
        ),
        Err(e) => check(
            "fts workspace search",
            false,
            format!("search error: {}", e),
        ),
    }

    let t5 = Instant::now();
    match ImpactAnalyzer::new(&conn).get_impact("compute_total", None) {
        Ok(impact) => check(
            "impact analyzer",
            true,
            format!(
                "impact of compute_total resolved ({}ms): {}",
                t5.elapsed().as_millis(),
                serde_json::to_string(&impact)
                    .unwrap_or_default()
                    .chars()
                    .take(160)
                    .collect::<String>()
            ),
        ),
        Err(e) => check("impact analyzer", false, format!("get_impact error: {}", e)),
    }

    let t6 = Instant::now();
    match index_memory_entry(
        &conn,
        "db:connection",
        "The app opens one pooled SQLite connection per project with WAL enabled",
    ) {
        Ok(()) => match search_memory_rag(&conn, "sqlite connection pooling", 3) {
            Ok(facts) => check(
                "memory rag round-trip",
                !facts.is_empty(),
                format!(
                    "memory_rag search found {} fact(s) incl. '{}' ({}ms)",
                    facts.len(),
                    facts.first().map(|f| f.key.as_str()).unwrap_or(""),
                    t6.elapsed().as_millis()
                ),
            ),
            Err(e) => check(
                "memory rag round-trip",
                false,
                format!("search_memory_rag error: {}", e),
            ),
        },
        Err(e) => check(
            "memory rag round-trip",
            false,
            format!("index_memory_entry error: {}", e),
        ),
    }

    let mem_tables: Vec<String> = {
        let mut stmt = conn.prepare("SELECT name FROM sqlite_master WHERE type='table' AND name IN ('knowledge_facts','plans','decisions','execution_records','semantic_embeddings','graph_nodes','graph_edges','memory_embeddings')").unwrap();
        let rows = stmt.query_map([], |r| r.get::<_, String>(0)).unwrap();
        rows.filter_map(|r| r.ok()).collect()
    };
    check(
        "memory schema tables",
        mem_tables.len() == 8,
        format!("tables present: {:?}", mem_tables),
    );

    conn.execute(
        "INSERT INTO knowledge_facts (id, key, value, confidence, source, related_symbols, created_at, updated_at) VALUES ('k1','cfg:flag','feature_flags_enabled',1.0,'verify',NULL,0,0)",
        [],
    ).expect("insert knowledge_fact");
    let kf_count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM knowledge_facts WHERE key='cfg:flag'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    check(
        "knowledge fact store",
        kf_count == 1,
        "knowledge_facts insert+select ok".to_string(),
    );

    use haru_lib::planflow::{classify_task, TaskScale};
    let small = classify_task("fix the typo in the button label");
    let large = classify_task("create a new landing page website with auth and a backend api");
    check(
        "planflow classify",
        small == TaskScale::Small && large == TaskScale::Large,
        format!("small goal -> {:?}, feature goal -> {:?}", small, large),
    );

    let oc_preset = haru_lib::provider_models::preset("opencode");
    check(
        "opencode provider preset",
        oc_preset
            .as_ref()
            .map(|p| {
                p.base_url == "https://api.opencode.ai"
                    && !p.models.is_empty()
                    && !p.default_model.is_empty()
            })
            .unwrap_or(false),
        format!(
            "base_url={:?} models={} default={:?}",
            oc_preset.as_ref().map(|p| p.base_url.as_str()),
            oc_preset.as_ref().map(|p| p.models.len()).unwrap_or(0),
            oc_preset.as_ref().map(|p| p.default_model)
        ),
    );

    let pf_conn = rusqlite::Connection::open(root.join("haru.db")).unwrap();
    let _ = pf_conn;
    let artifacts = haru_lib::planflow::artifacts::generate_artifacts_dir(
        &root.to_string_lossy(),
        "create a full dashboard module with database, auth and design system",
    );
    match artifacts {
        Ok(paths) => {
            let mut all_exist = true;
            for p in &paths {
                if !root.join(p).exists() {
                    all_exist = false;
                }
            }
            check(
                "planflow artifacts",
                all_exist && paths.len() == 4,
                format!("written: {:?}", paths),
            );
        }
        Err(e) => check(
            "planflow artifacts",
            false,
            format!("generate error: {}", e),
        ),
    }
    let task_md_path = root.join(".haru/task.md");
    let mut all_good = task_md_path.exists();
    let mut task_count = 0usize;
    if let Ok(content) = std::fs::read_to_string(&task_md_path) {
        task_count = content.matches("## Task ").count();
        all_good = all_good && task_count == 5;
    }
    check(
        "planflow task.md",
        all_good,
        format!("task.md exists with {} tasks", task_count),
    );

    let _ = fs::remove_dir_all(&root);
    println!("\n=== RESULT: {} passed, {} failed ===", passes, failures);
    std::process::exit(if failures == 0 { 0 } else { 1 });
}
