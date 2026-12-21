use rusqlite::{params, Connection};
use serde::Serialize;
use std::collections::HashMap;

#[derive(Serialize, Debug, Clone)]
pub struct SearchResult {
    pub file_path: String,
    pub score: i32,
    pub matches: Vec<SearchMatch>,
}

#[derive(Serialize, Debug, Clone)]
pub struct SearchMatch {
    pub kind: String, // "filename", "symbol", "fts_chunk", "summary", "import"
    pub text: String,
    pub line: Option<usize>,
}

/// Executes a Next-Gen Hybrid Search combining FTS5 BM25 Lexical search,
/// AST symbol graph matching with PageRank importance, and context chunking.
pub fn execute_search(conn: &Connection, query: &str) -> Result<Vec<SearchResult>, String> {
    let clean_query = query.trim();
    if clean_query.is_empty() {
        return Ok(Vec::new());
    }

    let query_lower = clean_query.to_ascii_lowercase();
    let like_query = format!("%{}%", query_lower);
    let mut results_map: HashMap<String, SearchResult> = HashMap::new();

    // ── 1. FTS5 BM25 Trigram Full-Text Code Search ──────────────────────
    let sanitized_fts_query = sanitize_fts5_query(clean_query);
    if !sanitized_fts_query.is_empty() {
        let fts_sql = "
            SELECT path, container, name, content, bm25(code_fts) as rank
            FROM code_fts
            WHERE code_fts MATCH ?1
            ORDER BY rank
            LIMIT 30
        ";
        if let Ok(mut stmt) = conn.prepare(fts_sql) {
            if let Ok(mut rows) = stmt.query(params![sanitized_fts_query]) {
                let mut rank_idx = 0;
                while let Ok(Some(row)) = rows.next() {
                    rank_idx += 1;
                    let path: String = row.get(0).unwrap_or_default();
                    let container: String = row.get(1).unwrap_or_default();
                    let name: String = row.get(2).unwrap_or_default();
                    let content: String = row.get(3).unwrap_or_default();

                    // RRF score boost derived from BM25 rank
                    let fts_score = (100.0 / (60.0 + rank_idx as f64) * 50.0) as i32 + 30;

                    let snippet = if !name.is_empty() {
                        format!(
                            "Match in {} ({}): {}",
                            name,
                            container,
                            content.lines().next().unwrap_or("")
                        )
                    } else if !container.is_empty() {
                        format!(
                            "Match in {}: {}",
                            container,
                            content.lines().next().unwrap_or("")
                        )
                    } else {
                        content.lines().next().unwrap_or("").to_string()
                    };

                    let match_item = SearchMatch {
                        kind: "fts_chunk".to_string(),
                        text: snippet,
                        line: None,
                    };

                    results_map
                        .entry(path.clone())
                        .and_modify(|res| {
                            res.score += fts_score;
                            if res.matches.len() < 5 {
                                res.matches.push(match_item.clone());
                            }
                        })
                        .or_insert(SearchResult {
                            file_path: path,
                            score: fts_score,
                            matches: vec![match_item],
                        });
                }
            }
        }
    }

    // ── 2. AST Symbol & Importance Search ──────────────────────────────
    {
        let sym_sql = "
            SELECT s.name, s.kind, s.line, s.container, s.importance_score, f.path
            FROM symbols s
            JOIN files f ON s.file_id = f.id
            WHERE lower(s.name) LIKE ?1 OR lower(s.container) LIKE ?1
            LIMIT 50
        ";
        if let Ok(mut stmt) = conn.prepare(sym_sql) {
            if let Ok(mut rows) = stmt.query(params![like_query]) {
                while let Ok(Some(row)) = rows.next() {
                    let sym_name: String = row.get(0).unwrap_or_default();
                    let sym_kind: String = row.get(1).unwrap_or_default();
                    let sym_line: i64 = row.get(2).unwrap_or(0);
                    let container: Option<String> = row.get(3).ok();
                    let importance: f64 = row.get(4).unwrap_or(0.0);
                    let path: String = row.get(5).unwrap_or_default();

                    let name_lower = sym_name.to_ascii_lowercase();
                    let base_score = if name_lower == query_lower {
                        120
                    } else if name_lower.starts_with(&query_lower) {
                        80
                    } else {
                        40
                    };

                    let importance_boost = (importance * 30.0) as i32;
                    let match_score = base_score + importance_boost;

                    let display_text = match container {
                        Some(c) => format!("Symbol: {}::{} ({})", c, sym_name, sym_kind),
                        None => format!("Symbol: {} ({})", sym_name, sym_kind),
                    };

                    let m = SearchMatch {
                        kind: "symbol".to_string(),
                        text: display_text,
                        line: Some(sym_line as usize),
                    };

                    results_map
                        .entry(path.clone())
                        .and_modify(|res| {
                            res.score += match_score;
                            if res.matches.len() < 5 {
                                res.matches.push(m.clone());
                            }
                        })
                        .or_insert(SearchResult {
                            file_path: path,
                            score: match_score,
                            matches: vec![m],
                        });
                }
            }
        }
    }

    // ── 3. Filename Search ─────────────────────────────────────────────
    {
        if let Ok(mut stmt) =
            conn.prepare("SELECT path FROM files WHERE lower(path) LIKE ?1 LIMIT 30")
        {
            if let Ok(mut rows) = stmt.query(params![like_query]) {
                while let Ok(Some(row)) = rows.next() {
                    let path: String = row.get(0).unwrap_or_default();
                    let filename = std::path::Path::new(&path)
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("")
                        .to_ascii_lowercase();

                    let match_score = if filename == query_lower {
                        150
                    } else if filename.starts_with(&query_lower) {
                        100
                    } else {
                        50
                    };

                    let m = SearchMatch {
                        kind: "filename".to_string(),
                        text: format!("Filename matches query '{}'", clean_query),
                        line: None,
                    };

                    results_map
                        .entry(path.clone())
                        .and_modify(|res| {
                            res.score += match_score;
                            if !res
                                .matches
                                .iter()
                                .any(|existing| existing.kind == "filename")
                            {
                                res.matches.insert(0, m.clone());
                            }
                        })
                        .or_insert(SearchResult {
                            file_path: path,
                            score: match_score,
                            matches: vec![m],
                        });
                }
            }
        }
    }

    // ── 4. Summaries & Imports Search ──────────────────────────────────
    {
        let sum_sql = "
            SELECT f.path, s.content FROM summaries s
            JOIN files f ON s.file_id = f.id
            WHERE lower(s.content) LIKE ?1
            LIMIT 20
        ";
        if let Ok(mut stmt) = conn.prepare(sum_sql) {
            if let Ok(mut rows) = stmt.query(params![like_query]) {
                while let Ok(Some(row)) = rows.next() {
                    let path: String = row.get(0).unwrap_or_default();
                    let content: String = row.get(1).unwrap_or_default();

                    let m = SearchMatch {
                        kind: "summary".to_string(),
                        text: content,
                        line: None,
                    };

                    results_map
                        .entry(path.clone())
                        .and_modify(|res| {
                            res.score += 25;
                            if res.matches.len() < 5 {
                                res.matches.push(m.clone());
                            }
                        })
                        .or_insert(SearchResult {
                            file_path: path,
                            score: 25,
                            matches: vec![m],
                        });
                }
            }
        }
    }

    // Convert results map to sorted vector
    let mut results: Vec<SearchResult> = results_map.into_values().collect();
    results.sort_by_key(|b| std::cmp::Reverse(b.score));

    if results.len() > 30 {
        results.truncate(30);
    }

    Ok(results)
}

fn sanitize_fts5_query(query: &str) -> String {
    let cleaned: String = query
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '_' {
                c
            } else {
                ' '
            }
        })
        .collect();
    let tokens: Vec<&str> = cleaned
        .split_whitespace()
        .filter(|t| t.len() >= 2)
        .collect();
    if tokens.is_empty() {
        String::new()
    } else {
        tokens.join(" AND ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::indexer::db::{insert_file, insert_fts_entry, insert_symbol, InsertSymbolArgs};

    fn temp_conn(label: &str) -> Connection {
        let path =
            std::env::temp_dir().join(format!("haru_search_{}_{}.db", label, std::process::id()));
        let _ = std::fs::remove_file(&path);
        let conn = Connection::open(&path).expect("open temp db");
        crate::db::schema::initialize_all_tables(&conn).expect("init schema");
        conn
    }

    fn add_symbol(conn: &Connection, file_id: i64, name: &str, importance: f64) {
        insert_symbol(InsertSymbolArgs {
            conn,
            file_id,
            name,
            kind: "function",
            line: 1,
            col: 1,
            end_line: 1,
            end_col: 20,
            ast_kind: "function_item",
            importance_score: importance,
            container: None,
        })
        .expect("insert symbol");
    }

    #[test]
    fn execute_search_empty_query_returns_empty() {
        let conn = temp_conn("empty");
        insert_file(&conn, "src/a.ts", 10, 1, "ts").unwrap();
        let results = execute_search(&conn, "   ").unwrap();
        assert!(results.is_empty());
    }

    #[test]
    fn execute_search_finds_fts_and_filename_matches() {
        let conn = temp_conn("basic");
        let widget_id = insert_file(&conn, "src/zephyr_widget.ts", 100, 1, "ts").unwrap();
        let other_id = insert_file(&conn, "src/unrelated.ts", 100, 1, "ts").unwrap();
        insert_fts_entry(
            &conn,
            "src/zephyr_widget.ts",
            "WidgetModule",
            "renderZephyr",
            "fn renderZephyr() { quibble_froth }",
        )
        .unwrap();
        insert_fts_entry(
            &conn,
            "src/unrelated.ts",
            "",
            "unrelated",
            "fn unrelated() { plain_vanilla }",
        )
        .unwrap();
        add_symbol(&conn, widget_id, "renderZephyr", 0.0);
        add_symbol(&conn, other_id, "unrelated", 0.0);

        let results = execute_search(&conn, "zephyr").unwrap();
        assert!(!results.is_empty());
        let top = &results[0];
        assert_eq!(top.file_path, "src/zephyr_widget.ts");
        assert!(top.matches.iter().any(|m| m.kind == "filename"));
        assert!(top.matches.iter().any(|m| m.kind == "fts_chunk"));
    }

    #[test]
    fn execute_search_ranks_exact_symbol_name_above_prefix_match() {
        let conn = temp_conn("ranking");
        let exact_id = insert_file(&conn, "src/exact_symbol.ts", 100, 1, "ts").unwrap();
        let prefix_id = insert_file(&conn, "src/prefix_symbol.ts", 100, 1, "ts").unwrap();
        insert_fts_entry(
            &conn,
            "src/exact_symbol.ts",
            "",
            "renderZephyr",
            "fn renderZephyr() {}",
        )
        .unwrap();
        insert_fts_entry(
            &conn,
            "src/prefix_symbol.ts",
            "",
            "renderZephyrPro",
            "fn renderZephyrPro() {}",
        )
        .unwrap();
        add_symbol(&conn, exact_id, "renderZephyr", 0.0);
        add_symbol(&conn, prefix_id, "renderZephyrPro", 0.0);

        let results = execute_search(&conn, "renderzephyr").unwrap();
        assert!(
            results.len() >= 2,
            "expected both files to match, got {:?}",
            results
        );
        assert_eq!(results[0].file_path, "src/exact_symbol.ts");
        let exact = results
            .iter()
            .find(|r| r.file_path == "src/exact_symbol.ts")
            .unwrap();
        assert!(exact.matches.iter().any(|m| m.kind == "symbol"));
    }
}
