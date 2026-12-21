//! End-to-end-ish index pipeline test: temp source tree ? tree-sitter parse ?
//! indexer DB inserts ? reference population ? hybrid search. No AppHandle.

#[cfg(test)]
mod tests {
    use crate::indexer::db::{
        insert_code_chunk, insert_file, insert_fts_entry, insert_import, insert_summary,
        insert_symbol, populate_references_from_imports, recalculate_importance_scores_imports,
        InsertSymbolArgs,
    };
    use crate::indexer::search::execute_search;
    use crate::indexer::ts_parser::TsParser;
    use rusqlite::Connection;
    use std::fs;
    use std::path::{Path, PathBuf};

    fn temp_project(label: &str) -> (PathBuf, Connection) {
        let dir =
            std::env::temp_dir().join(format!("haru_pipeline_{}_{}", label, uuid::Uuid::new_v4()));
        fs::create_dir_all(dir.join("src")).unwrap();
        let db_path = dir.join("haru_test.db");
        let _ = fs::remove_file(&db_path);
        let conn = Connection::open(&db_path).expect("open temp db");
        crate::db::schema::initialize_all_tables(&conn).expect("init schema");
        (dir, conn)
    }

    fn index_source(
        conn: &Connection,
        parser: &mut TsParser,
        dir: &Path,
        rel: &str,
        content: &str,
        resolve: impl Fn(&str) -> Option<String>,
    ) -> i64 {
        let abs = dir.join(rel);
        fs::write(&abs, content).unwrap();
        let parsed = parser.parse_file(&abs, content);

        let file_id = insert_file(conn, rel, content.len() as u64, 1, &parsed.language).unwrap();

        let mut symbol_ids = Vec::new();
        for sym in &parsed.symbols {
            let id = insert_symbol(InsertSymbolArgs {
                conn,
                file_id,
                name: &sym.name,
                kind: &sym.kind,
                line: sym.line,
                col: sym.col,
                end_line: sym.end_line,
                end_col: sym.end_col,
                ast_kind: &sym.ast_kind,
                importance_score: 0.0,
                container: sym.container.as_deref(),
            })
            .unwrap();
            symbol_ids.push(id);
        }

        for imp in &parsed.imports {
            let name = imp.name.trim_end_matches(';');
            let resolved = resolve(&imp.source);
            insert_import(conn, file_id, &imp.source, name, resolved.as_deref()).unwrap();
        }

        insert_code_chunk(
            conn,
            file_id,
            symbol_ids.first().copied(),
            "",
            1,
            content.lines().count(),
            content,
            "pipeline-test-hash",
        )
        .unwrap();
        let first_sym = parsed.symbols.first();
        insert_fts_entry(
            conn,
            rel,
            "",
            first_sym.map(|s| s.name.as_str()).unwrap_or(""),
            content,
        )
        .unwrap();
        insert_summary(conn, file_id, &parsed.summary).unwrap();

        file_id
    }

    fn count(conn: &Connection, sql: &str) -> i64 {
        conn.query_row(sql, [], |r| r.get(0)).unwrap()
    }

    #[test]
    fn pipeline_parse_index_search_references() {
        let (dir, conn) = temp_project("full");
        let mut parser = TsParser::new().expect("tree-sitter parser");

        let main_rs = "use crate::utils::helper;\n\nfn main() {\n    let _ = helper();\n}\n";
        let utils_rs = "pub fn helper() -> i32 {\n    42\n}\n";
        let tool_py = "def frobnicate():\n    return 'frob'\n";

        index_source(&conn, &mut parser, &dir, "src/main.rs", main_rs, |source| {
            if source.contains("utils") {
                Some("src/utils.rs".to_string())
            } else {
                None
            }
        });
        index_source(&conn, &mut parser, &dir, "src/utils.rs", utils_rs, |_| None);
        index_source(&conn, &mut parser, &dir, "src/tool.py", tool_py, |_| None);

        assert_eq!(count(&conn, "SELECT COUNT(*) FROM files"), 3);
        assert_eq!(
            count(&conn, "SELECT COUNT(*) FROM symbols"),
            3,
            "main + helper + frobnicate"
        );
        assert_eq!(
            count(&conn, "SELECT COUNT(*) FROM code_chunks"),
            3,
            "one chunk per file"
        );
        assert_eq!(count(&conn, "SELECT COUNT(*) FROM imports"), 1);

        let refs = populate_references_from_imports(&conn).unwrap();
        assert_eq!(refs, 1, "use crate::utils::helper should resolve to helper");
        assert_eq!(count(&conn, "SELECT COUNT(*) FROM references_table"), 1);

        recalculate_importance_scores_imports(&conn).unwrap();
        let helper_score: f64 = conn
            .query_row(
                "SELECT importance_score FROM symbols WHERE name = 'helper'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(
            helper_score > 0.0,
            "referenced symbol should gain importance"
        );

        let results = execute_search(&conn, "helper").unwrap();
        assert!(!results.is_empty(), "search should find helper");
        assert!(results.iter().any(|r| r.file_path == "src/utils.rs"));
        assert!(results.iter().any(|r| r.file_path == "src/main.rs"));
        let top = &results[0];
        assert_eq!(
            top.file_path, "src/utils.rs",
            "symbol+fts match should outrank fts-only"
        );
        assert!(top.matches.iter().any(|m| m.kind == "symbol"));

        let py_results = execute_search(&conn, "frobnicate").unwrap();
        assert!(!py_results.is_empty());
        assert!(py_results.iter().any(|r| r.file_path == "src/tool.py"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn pipeline_incremental_reparse_keeps_symbols() {
        let (dir, _conn) = temp_project("incremental");
        let mut parser = TsParser::new().expect("tree-sitter parser");
        let abs = dir.join("src/lib.rs");
        let content = "pub fn alpha() -> i32 { 1 }\npub fn beta() -> i32 { 2 }\n";
        fs::write(&abs, content).unwrap();

        let first = parser.parse_file(&abs, content);
        assert_eq!(first.symbols.len(), 2);
        assert_eq!(first.symbols[0].name, "alpha");
        assert_eq!(first.symbols[1].name, "beta");

        let second = parser
            .parse_file_incremental(&abs, content, (content.len() as u64, 1))
            .expect("cached content should parse instantly");
        assert_eq!(second.symbols.len(), 2);

        let edited = "pub fn alpha() -> i32 { 1 }\npub fn beta() -> i32 { 2 }\npub fn gamma() -> i32 { 3 }\n";
        let third = parser
            .parse_file_incremental(&abs, edited, (edited.len() as u64, 2))
            .expect("small edit should fit the incremental budget");
        assert_eq!(third.symbols.len(), 3);
        assert!(third.symbols.iter().any(|s| s.name == "gamma"));

        let _ = fs::remove_dir_all(&dir);
    }
}
