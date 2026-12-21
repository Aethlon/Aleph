use rusqlite::{params, Connection};
use std::collections::HashMap;
use std::path::PathBuf;

#[derive(Clone, Debug, serde::Serialize)]
pub struct PipelineMatchDetails {
    pub kind: String, // "filename", "symbol", "summary", "reference", "dependency", "open_file", "recency", "workspace_context"
    pub text: String,
    pub line: Option<usize>,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct PipelineResult {
    pub file_path: String,
    pub score: i32,
    pub matches: Vec<PipelineMatchDetails>,
}

pub fn run_pipelines(
    db_path: PathBuf,
    expanded_terms: &[String],
    active_file: Option<String>,
    open_files: &[String],
    recent_commands: &[String],
) -> Result<Vec<PipelineResult>, String> {
    let mut results_map: HashMap<String, PipelineResult> = HashMap::new();

    // To implement concurrency simply and safely within Tauri's thread model,
    // we can execute each query on the database using the same or separate connections.
    // Since SQLite connections are fast to open, we open a single local connection for this batch of queries.
    let conn = Connection::open(&db_path).map_err(|e| e.to_string())?;

    for term in expanded_terms {
        let like_query = format!("%{}%", term.to_lowercase());

        // 1. Filename Search
        {
            let mut stmt = conn
                .prepare("SELECT path FROM files WHERE lower(path) LIKE ?1")
                .map_err(|e| e.to_string())?;
            let mut rows = stmt.query(params![like_query]).map_err(|e| e.to_string())?;
            while let Some(row) = rows.next().map_err(|e| e.to_string())? {
                let path: String = row.get(0).map_err(|e| e.to_string())?;
                let filename = std::path::Path::new(&path)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();

                let score = if filename == term.to_lowercase() {
                    120
                } else {
                    60
                };
                insert_match(
                    &mut results_map,
                    &path,
                    score,
                    "filename",
                    &format!("Filename matches term '{}'", term),
                    None,
                );
            }
        }

        // 2. Symbol Search
        {
            let mut stmt = conn.prepare(
                "SELECT s.name, s.kind, s.line, f.path FROM symbols s JOIN files f ON s.file_id = f.id WHERE lower(s.name) LIKE ?1"
            ).map_err(|e| e.to_string())?;
            let mut rows = stmt.query(params![like_query]).map_err(|e| e.to_string())?;
            while let Some(row) = rows.next().map_err(|e| e.to_string())? {
                let sym_name: String = row.get(0).map_err(|e| e.to_string())?;
                let sym_kind: String = row.get(1).map_err(|e| e.to_string())?;
                let sym_line: i64 = row.get(2).map_err(|e| e.to_string())?;
                let path: String = row.get(3).map_err(|e| e.to_string())?;

                let score = if sym_name.to_ascii_lowercase() == term.to_lowercase() {
                    90
                } else {
                    45
                };
                insert_match(
                    &mut results_map,
                    &path,
                    score,
                    "symbol",
                    &format!("Symbol declaration: {} ({})", sym_name, sym_kind),
                    Some(sym_line as usize),
                );
            }
        }

        // 3. Summary Search
        {
            let mut stmt = conn.prepare(
                "SELECT f.path, s.content FROM summaries s JOIN files f ON s.file_id = f.id WHERE lower(s.content) LIKE ?1"
            ).map_err(|e| e.to_string())?;
            let mut rows = stmt.query(params![like_query]).map_err(|e| e.to_string())?;
            while let Some(row) = rows.next().map_err(|e| e.to_string())? {
                let path: String = row.get(0).map_err(|e| e.to_string())?;
                let content: String = row.get(1).map_err(|e| e.to_string())?;

                insert_match(&mut results_map, &path, 35, "summary", &content, None);
            }
        }

        // 4. Reference Search
        {
            let mut stmt = conn.prepare(
                "SELECT s.name, r.line, f.path FROM references_table r JOIN symbols s ON r.symbol_id = s.id JOIN files f ON r.file_id = f.id WHERE lower(s.name) LIKE ?1"
            ).map_err(|e| e.to_string())?;
            let mut rows = stmt.query(params![like_query]).map_err(|e| e.to_string())?;
            while let Some(row) = rows.next().map_err(|e| e.to_string())? {
                let sym_name: String = row.get(0).map_err(|e| e.to_string())?;
                let ref_line: i64 = row.get(1).map_err(|e| e.to_string())?;
                let path: String = row.get(2).map_err(|e| e.to_string())?;

                insert_match(
                    &mut results_map,
                    &path,
                    40,
                    "reference",
                    &format!("Reference to symbol: {}", sym_name),
                    Some(ref_line as usize),
                );
            }
        }

        // 5. Dependency Search (Imports)
        {
            let mut stmt = conn.prepare(
                "SELECT i.name, i.source, f.path FROM imports i JOIN files f ON i.file_id = f.id WHERE lower(i.name) LIKE ?1 OR lower(i.source) LIKE ?1"
            ).map_err(|e| e.to_string())?;
            let mut rows = stmt.query(params![like_query]).map_err(|e| e.to_string())?;
            while let Some(row) = rows.next().map_err(|e| e.to_string())? {
                let imp_name: String = row.get(0).map_err(|e| e.to_string())?;
                let imp_source: String = row.get(1).map_err(|e| e.to_string())?;
                let path: String = row.get(2).map_err(|e| e.to_string())?;

                insert_match(
                    &mut results_map,
                    &path,
                    30,
                    "dependency",
                    &format!("Imports '{}' from '{}'", imp_name, imp_source),
                    None,
                );
            }
        }
    }

    // 6. Open File Search boost
    for path in open_files {
        if results_map.contains_key(path) {
            results_map.entry(path.clone()).and_modify(|res| {
                res.score += 50;
                res.matches.push(PipelineMatchDetails {
                    kind: "open_file".to_string(),
                    text: "File is currently open in active tabs".to_string(),
                    line: None,
                });
            });
        }
    }

    // Active File high boost
    if let Some(ref path) = active_file {
        if results_map.contains_key(path) {
            results_map.entry(path.clone()).and_modify(|res| {
                res.score += 100;
                res.matches.push(PipelineMatchDetails {
                    kind: "open_file".to_string(),
                    text: "File is currently actively focused".to_string(),
                    line: None,
                });
            });
        }
    }

    // 7. Recency Search boost
    {
        let mut stmt = conn
            .prepare("SELECT path, modified FROM files ORDER BY modified DESC LIMIT 10")
            .map_err(|e| e.to_string())?;
        let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
        let mut rank = 10;
        while let Some(row) = rows.next().map_err(|e| e.to_string())? {
            let path: String = row.get(0).map_err(|e| e.to_string())?;
            if results_map.contains_key(&path) {
                results_map.entry(path).and_modify(|res| {
                    res.score += rank * 3; // Boost up to +30 points
                    res.matches.push(PipelineMatchDetails {
                        kind: "recency".to_string(),
                        text: "File was recently modified".to_string(),
                        line: None,
                    });
                });
            }
            rank -= 1;
            if rank == 0 {
                break;
            }
        }
    }

    // 8. Workspace Context Search (terminal context & command boost)
    for cmd in recent_commands {
        let cmd_lower = cmd.to_lowercase();
        for (path, res) in results_map.iter_mut() {
            let filename = std::path::Path::new(path)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_lowercase();

            if cmd_lower.contains(&filename) {
                res.score += 25;
                res.matches.push(PipelineMatchDetails {
                    kind: "workspace_context".to_string(),
                    text: format!("File referenced in recent command: '{}'", cmd),
                    line: None,
                });
            }
        }
    }

    // Convert map to vector
    let mut vec_results: Vec<PipelineResult> = results_map.into_values().collect();
    vec_results.sort_by_key(|b| std::cmp::Reverse(b.score));

    Ok(vec_results)
}

fn insert_match(
    map: &mut HashMap<String, PipelineResult>,
    path: &str,
    score: i32,
    kind: &str,
    text: &str,
    line: Option<usize>,
) {
    let m = PipelineMatchDetails {
        kind: kind.to_string(),
        text: text.to_string(),
        line,
    };

    map.entry(path.to_string())
        .and_modify(|res| {
            res.score += score;
            res.matches.push(m.clone());
        })
        .or_insert(PipelineResult {
            file_path: path.to_string(),
            score,
            matches: vec![m],
        });
}
