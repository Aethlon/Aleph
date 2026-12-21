use rusqlite::{params, Connection, Statement};
use std::collections::HashMap;
use std::path::PathBuf;

const INSERT_FILE_SQL: &str =
    "INSERT INTO files (path, size, modified, language) VALUES (?1, ?2, ?3, ?4) \
     ON CONFLICT(path) DO UPDATE SET size = excluded.size, modified = excluded.modified, language = excluded.language";

const SELECT_FILE_ID_SQL: &str = "SELECT id FROM files WHERE path = ?1";

const INSERT_SYMBOL_SQL: &str = "INSERT INTO symbols (file_id, name, kind, line, col, end_line, end_col, ast_kind, importance_score, container) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)";

const INSERT_IMPORT_SQL: &str =
    "INSERT INTO imports (file_id, source, name, resolved_path) VALUES (?1, ?2, ?3, ?4)";

const INSERT_REFERENCE_SQL: &str =
    "INSERT INTO references_table (symbol_id, file_id, line, col) VALUES (?1, ?2, ?3, ?4)";

const INSERT_SUMMARY_SQL: &str =
    "INSERT OR REPLACE INTO summaries (file_id, content) VALUES (?1, ?2)";

const INSERT_CODE_CHUNK_SQL: &str = "INSERT INTO code_chunks (file_id, symbol_id, parent_context, start_line, end_line, content, content_hash)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)";

const INSERT_FTS_ENTRY_SQL: &str =
    "INSERT INTO code_fts (path, container, name, content) VALUES (?1, ?2, ?3, ?4)";

const DELETE_FTS_SQL: &str = "DELETE FROM code_fts WHERE path = ?1";
const DELETE_CHUNKS_SQL: &str = "DELETE FROM code_chunks WHERE file_id = ?1";
const DELETE_IMPORTS_SQL: &str = "DELETE FROM imports WHERE file_id = ?1";
const DELETE_SUMMARIES_SQL: &str = "DELETE FROM summaries WHERE file_id = ?1";
const DELETE_SYMBOLS_SQL: &str = "DELETE FROM symbols WHERE file_id = ?1";

pub fn get_db_path(app_handle: &tauri::AppHandle, dir: &str) -> Result<PathBuf, String> {
    crate::db::get_db_path(app_handle, dir)
}

pub fn get_db_connection(
    app_handle: &tauri::AppHandle,
    dir: &str,
) -> Result<r2d2::PooledConnection<r2d2_sqlite::SqliteConnectionManager>, String> {
    crate::db::get_db_connection(app_handle, dir)
}

pub fn get_raw_connection(
    app_handle: &tauri::AppHandle,
    dir: &str,
) -> Result<rusqlite::Connection, String> {
    crate::db::get_raw_connection(app_handle, dir)
}

pub fn insert_file(
    conn: &Connection,
    path: &str,
    size: u64,
    modified: u64,
    language: &str,
) -> Result<i64, String> {
    conn.execute(
        // Do not use INSERT OR REPLACE here. REPLACE is a DELETE followed by an
        // INSERT, so it changes the file id and relies on cascading side effects.
        // Keeping the id stable makes incremental graph updates deterministic.
        INSERT_FILE_SQL,
        params![path, size, modified, language],
    )
    .map_err(|e| e.to_string())?;
    conn.query_row(SELECT_FILE_ID_SQL, params![path], |row| row.get(0))
        .map_err(|e| e.to_string())
}

/// Remove the derived index data for one file before writing its new AST result.
/// The file row itself is deliberately retained so its identity remains stable.
pub fn clear_file_index(conn: &Connection, file_id: i64) -> Result<(), String> {
    if let Ok(path) = conn.query_row(
        "SELECT path FROM files WHERE id = ?1",
        params![file_id],
        |r| r.get::<_, String>(0),
    ) {
        let _ = conn.execute("DELETE FROM code_fts WHERE path = ?1", params![path]);
    }
    conn.execute(
        "DELETE FROM code_chunks WHERE file_id = ?1",
        params![file_id],
    )
    .map_err(|e| e.to_string())?;
    conn.execute("DELETE FROM imports WHERE file_id = ?1", params![file_id])
        .map_err(|e| e.to_string())?;
    conn.execute("DELETE FROM summaries WHERE file_id = ?1", params![file_id])
        .map_err(|e| e.to_string())?;
    conn.execute("DELETE FROM symbols WHERE file_id = ?1", params![file_id])
        .map_err(|e| e.to_string())?;
    Ok(())
}

pub fn delete_file(conn: &Connection, path: &str) -> Result<(), String> {
    conn.execute("DELETE FROM files WHERE path = ?1", params![path])
        .map_err(|e| e.to_string())?;
    Ok(())
}

pub struct InsertSymbolArgs<'a> {
    pub conn: &'a Connection,
    pub file_id: i64,
    pub name: &'a str,
    pub kind: &'a str,
    pub line: usize,
    pub col: usize,
    pub end_line: usize,
    pub end_col: usize,
    pub ast_kind: &'a str,
    pub importance_score: f64,
    pub container: Option<&'a str>,
}

pub fn insert_symbol(args: InsertSymbolArgs) -> Result<i64, String> {
    args.conn
        .execute(
            INSERT_SYMBOL_SQL,
            params![
                args.file_id,
                args.name,
                args.kind,
                args.line as i64,
                args.col as i64,
                args.end_line as i64,
                args.end_col as i64,
                args.ast_kind,
                args.importance_score,
                args.container
            ],
        )
        .map_err(|e| e.to_string())?;
    Ok(args.conn.last_insert_rowid())
}

pub fn insert_import(
    conn: &Connection,
    file_id: i64,
    source: &str,
    name: &str,
    resolved_path: Option<&str>,
) -> Result<i64, String> {
    conn.execute(
        INSERT_IMPORT_SQL,
        params![file_id, source, name, resolved_path],
    )
    .map_err(|e| e.to_string())?;
    Ok(conn.last_insert_rowid())
}

pub fn insert_reference(
    conn: &Connection,
    symbol_id: i64,
    file_id: i64,
    line: usize,
    col: usize,
) -> Result<i64, String> {
    conn.execute(
        INSERT_REFERENCE_SQL,
        params![symbol_id, file_id, line as i64, col as i64],
    )
    .map_err(|e| e.to_string())?;
    Ok(conn.last_insert_rowid())
}

pub fn insert_summary(conn: &Connection, file_id: i64, content: &str) -> Result<i64, String> {
    conn.execute(INSERT_SUMMARY_SQL, params![file_id, content])
        .map_err(|e| e.to_string())?;
    Ok(conn.last_insert_rowid())
}

pub fn get_file_by_path(conn: &Connection, path: &str) -> Result<Option<(i64, u64, u64)>, String> {
    let mut stmt = conn
        .prepare("SELECT id, size, modified FROM files WHERE path = ?1")
        .map_err(|e| e.to_string())?;

    let mut rows = stmt.query(params![path]).map_err(|e| e.to_string())?;
    if let Some(row) = rows.next().map_err(|e| e.to_string())? {
        let id: i64 = row.get(0).map_err(|e| e.to_string())?;
        let size: i64 = row.get(1).map_err(|e| e.to_string())?;
        let modified: i64 = row.get(2).map_err(|e| e.to_string())?;
        Ok(Some((id, size as u64, modified as u64)))
    } else {
        Ok(None)
    }
}

/// True when an older index row contains a local import recorded before exact
/// target paths were persisted. Re-index it once so future updates stay exact.
pub fn file_requires_import_resolution(conn: &Connection, file_id: i64) -> Result<bool, String> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM imports WHERE file_id = ?1 AND resolved_path IS NULL AND (source LIKE './%' OR source LIKE '../%'))",
        params![file_id],
        |row| row.get(0),
    )
    .map_err(|e| e.to_string())
}

pub fn clear_all(conn: &Connection) -> Result<(), String> {
    conn.execute("DELETE FROM files", [])
        .map_err(|e| e.to_string())?;
    Ok(())
}

pub fn get_file_count(conn: &Connection) -> Result<usize, String> {
    let mut stmt = conn
        .prepare("SELECT COUNT(id) FROM files")
        .map_err(|e| e.to_string())?;
    let count: i64 = stmt
        .query_row([], |row| row.get(0))
        .map_err(|e| e.to_string())?;
    Ok(count as usize)
}

pub fn recalculate_importance_scores(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "
        UPDATE symbols
        SET importance_score = (
            SELECT 1.0 - 1.0 / (1.0 + COUNT(*))
            FROM references_table
            WHERE references_table.symbol_id = symbols.id
        )
        WHERE EXISTS (
            SELECT 1 FROM references_table
            WHERE references_table.symbol_id = symbols.id
        );
        UPDATE symbols
        SET importance_score = 0.0
        WHERE id NOT IN (SELECT DISTINCT symbol_id FROM references_table);
    ",
    )
    .map_err(|e| format!("recalculate_importance_scores failed: {}", e))?;
    Ok(())
}

fn normalize_index_path(path: &str) -> Option<String> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(trimmed.replace('\\', "/"))
}

fn resolve_index_path(
    normalized: &str,
    file_ids: &HashMap<String, i64>,
    file_paths: &[(String, i64)],
) -> Option<i64> {
    if let Some(id) = file_ids.get(normalized) {
        return Some(*id);
    }
    let suffix = format!("/{}", normalized);
    let mut best: Option<(usize, i64)> = None;
    for (path, id) in file_paths {
        if path.ends_with(&suffix) && best.is_none_or(|(len, _)| path.len() > len) {
            best = Some((path.len(), *id));
        }
    }
    if let Some((_, id)) = best {
        return Some(id);
    }
    let mut best_rev: Option<(usize, i64)> = None;
    for (path, id) in file_paths {
        let suffix = format!("/{}", path);
        if normalized.ends_with(&suffix) && best_rev.is_none_or(|(len, _)| path.len() > len) {
            best_rev = Some((path.len(), *id));
        }
    }
    best_rev.map(|(_, id)| id)
}

pub fn populate_references_from_imports(conn: &Connection) -> rusqlite::Result<usize> {
    conn.execute("DELETE FROM references_table", [])?;

    let mut file_ids: HashMap<String, i64> = HashMap::new();
    let mut file_paths: Vec<(String, i64)> = Vec::new();
    {
        let mut stmt = conn.prepare("SELECT id, path FROM files")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let id: i64 = row.get(0)?;
            let path: String = row.get(1)?;
            if let Some(norm) = normalize_index_path(&path) {
                file_ids.entry(norm.clone()).or_insert(id);
                file_paths.push((norm, id));
            }
        }
    }

    let mut symbols_by_file: HashMap<i64, Vec<(String, i64)>> = HashMap::new();
    {
        let mut stmt = conn.prepare("SELECT id, file_id, name FROM symbols ORDER BY id")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let sym_id: i64 = row.get(0)?;
            let file_id: i64 = row.get(1)?;
            let name: String = row.get(2)?;
            symbols_by_file
                .entry(file_id)
                .or_default()
                .push((name, sym_id));
        }
    }

    let mut resolved_cache: HashMap<String, Option<i64>> = HashMap::new();
    let mut insert_stmt = conn.prepare(
        "INSERT INTO references_table (symbol_id, file_id, line, col) VALUES (?1, ?2, ?3, ?4)",
    )?;
    let mut count = 0usize;

    let mut stmt = conn.prepare("SELECT file_id, name, resolved_path FROM imports")?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let import_file_id: i64 = row.get(0)?;
        let import_name: String = row.get(1)?;
        let resolved_path: Option<String> = row.get(2)?;
        let Some(raw) = resolved_path else { continue };
        let Some(norm) = normalize_index_path(&raw) else {
            continue;
        };

        let target_file_id = match resolved_cache.get(&norm) {
            Some(entry) => *entry,
            None => {
                let resolved = resolve_index_path(&norm, &file_ids, &file_paths);
                resolved_cache.insert(norm.clone(), resolved);
                resolved
            }
        };
        let Some(target_file_id) = target_file_id else {
            continue;
        };

        let symbol_id = match symbols_by_file.get(&target_file_id) {
            Some(symbols) => symbols
                .iter()
                .find(|(name, _)| *name == import_name)
                .or_else(|| symbols.first())
                .map(|(_, id)| *id),
            None => None,
        };
        let Some(symbol_id) = symbol_id else {
            continue;
        };

        insert_stmt.execute(params![symbol_id, import_file_id, 0, 0])?;
        count += 1;
    }

    Ok(count)
}

pub fn recalculate_importance_scores_imports(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "
        UPDATE symbols
        SET importance_score = (
            SELECT MIN(10.0, CAST(COUNT(DISTINCT r.file_id) AS REAL))
            FROM references_table r
            JOIN symbols s ON r.symbol_id = s.id
            WHERE s.file_id = symbols.file_id
        )
        WHERE EXISTS (
            SELECT 1
            FROM references_table r
            JOIN symbols s ON r.symbol_id = s.id
            WHERE s.file_id = symbols.file_id
        );
        UPDATE symbols
        SET importance_score = 0.0
        WHERE file_id NOT IN (
            SELECT DISTINCT s.file_id
            FROM references_table r
            JOIN symbols s ON r.symbol_id = s.id
        );
    ",
    )?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub fn insert_code_chunk(
    conn: &Connection,
    file_id: i64,
    symbol_id: Option<i64>,
    parent_context: &str,
    start_line: usize,
    end_line: usize,
    content: &str,
    content_hash: &str,
) -> Result<i64, String> {
    conn.execute(
        INSERT_CODE_CHUNK_SQL,
        params![
            file_id,
            symbol_id,
            parent_context,
            start_line as i64,
            end_line as i64,
            content,
            content_hash
        ],
    )
    .map_err(|e| e.to_string())?;
    Ok(conn.last_insert_rowid())
}

pub fn insert_fts_entry(
    conn: &Connection,
    path: &str,
    container: &str,
    name: &str,
    content: &str,
) -> Result<(), String> {
    conn.execute(
        INSERT_FTS_ENTRY_SQL,
        params![path, container, name, content],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// Reusable prepared statements for the hot per-file index write path. Prepared
/// once per connection (or per transaction restart) and reused across files.
pub struct PreparedInserts<'a> {
    conn: &'a Connection,
    insert_file: Option<Statement<'a>>,
    select_file_id: Option<Statement<'a>>,
    delete_fts: Option<Statement<'a>>,
    delete_chunks: Option<Statement<'a>>,
    delete_imports: Option<Statement<'a>>,
    delete_summaries: Option<Statement<'a>>,
    delete_symbols: Option<Statement<'a>>,
    insert_symbol: Option<Statement<'a>>,
    insert_import: Option<Statement<'a>>,
    insert_reference: Option<Statement<'a>>,
    insert_summary: Option<Statement<'a>>,
    insert_code_chunk: Option<Statement<'a>>,
    insert_fts_entry: Option<Statement<'a>>,
}

impl<'a> PreparedInserts<'a> {
    pub fn new(conn: &'a Connection) -> Self {
        Self {
            conn,
            insert_file: None,
            select_file_id: None,
            delete_fts: None,
            delete_chunks: None,
            delete_imports: None,
            delete_summaries: None,
            delete_symbols: None,
            insert_symbol: None,
            insert_import: None,
            insert_reference: None,
            insert_summary: None,
            insert_code_chunk: None,
            insert_fts_entry: None,
        }
    }

    fn get<'s>(
        slot: &'s mut Option<Statement<'a>>,
        conn: &'a Connection,
        sql: &str,
    ) -> Result<&'s mut Statement<'a>, String> {
        if slot.is_none() {
            *slot = Some(conn.prepare(sql).map_err(|e| e.to_string())?);
        }
        Ok(slot.as_mut().expect("prepared statement slot filled"))
    }

    pub fn insert_file(
        &mut self,
        path: &str,
        size: u64,
        modified: u64,
        language: &str,
    ) -> Result<i64, String> {
        let stmt = Self::get(&mut self.insert_file, self.conn, INSERT_FILE_SQL)?;
        stmt.execute(params![path, size, modified, language])
            .map_err(|e| e.to_string())?;
        let stmt = Self::get(&mut self.select_file_id, self.conn, SELECT_FILE_ID_SQL)?;
        stmt.query_row(params![path], |row| row.get(0))
            .map_err(|e| e.to_string())
    }

    pub fn clear_file_index(&mut self, file_id: i64, path: &str) -> Result<(), String> {
        let stmt = Self::get(&mut self.delete_fts, self.conn, DELETE_FTS_SQL)?;
        stmt.execute(params![path]).map_err(|e| e.to_string())?;
        let stmt = Self::get(&mut self.delete_chunks, self.conn, DELETE_CHUNKS_SQL)?;
        stmt.execute(params![file_id]).map_err(|e| e.to_string())?;
        let stmt = Self::get(&mut self.delete_imports, self.conn, DELETE_IMPORTS_SQL)?;
        stmt.execute(params![file_id]).map_err(|e| e.to_string())?;
        let stmt = Self::get(&mut self.delete_summaries, self.conn, DELETE_SUMMARIES_SQL)?;
        stmt.execute(params![file_id]).map_err(|e| e.to_string())?;
        let stmt = Self::get(&mut self.delete_symbols, self.conn, DELETE_SYMBOLS_SQL)?;
        stmt.execute(params![file_id]).map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn insert_symbol(&mut self, args: InsertSymbolArgs<'_>) -> Result<i64, String> {
        let stmt = Self::get(&mut self.insert_symbol, self.conn, INSERT_SYMBOL_SQL)?;
        stmt.execute(params![
            args.file_id,
            args.name,
            args.kind,
            args.line as i64,
            args.col as i64,
            args.end_line as i64,
            args.end_col as i64,
            args.ast_kind,
            args.importance_score,
            args.container,
        ])
        .map_err(|e| e.to_string())?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn insert_import(
        &mut self,
        file_id: i64,
        source: &str,
        name: &str,
        resolved_path: Option<&str>,
    ) -> Result<i64, String> {
        let stmt = Self::get(&mut self.insert_import, self.conn, INSERT_IMPORT_SQL)?;
        stmt.execute(params![file_id, source, name, resolved_path])
            .map_err(|e| e.to_string())?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn insert_reference(
        &mut self,
        symbol_id: i64,
        file_id: i64,
        line: usize,
        col: usize,
    ) -> Result<i64, String> {
        let stmt = Self::get(&mut self.insert_reference, self.conn, INSERT_REFERENCE_SQL)?;
        stmt.execute(params![symbol_id, file_id, line as i64, col as i64])
            .map_err(|e| e.to_string())?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn insert_summary(&mut self, file_id: i64, content: &str) -> Result<i64, String> {
        let stmt = Self::get(&mut self.insert_summary, self.conn, INSERT_SUMMARY_SQL)?;
        stmt.execute(params![file_id, content])
            .map_err(|e| e.to_string())?;
        Ok(self.conn.last_insert_rowid())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn insert_code_chunk(
        &mut self,
        file_id: i64,
        symbol_id: Option<i64>,
        parent_context: &str,
        start_line: usize,
        end_line: usize,
        content: &str,
        content_hash: &str,
    ) -> Result<i64, String> {
        let stmt = Self::get(
            &mut self.insert_code_chunk,
            self.conn,
            INSERT_CODE_CHUNK_SQL,
        )?;
        stmt.execute(params![
            file_id,
            symbol_id,
            parent_context,
            start_line as i64,
            end_line as i64,
            content,
            content_hash,
        ])
        .map_err(|e| e.to_string())?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn insert_fts_entry(
        &mut self,
        path: &str,
        container: &str,
        name: &str,
        content: &str,
    ) -> Result<(), String> {
        let stmt = Self::get(&mut self.insert_fts_entry, self.conn, INSERT_FTS_ENTRY_SQL)?;
        stmt.execute(params![path, container, name, content])
            .map_err(|e| e.to_string())?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_conn(label: &str) -> Connection {
        let path = std::env::temp_dir().join(format!(
            "haru_indexer_db_{}_{}.db",
            label,
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        let conn = Connection::open(&path).expect("open temp db");
        crate::db::schema::initialize_all_tables(&conn).expect("init schema");
        conn
    }

    fn add_symbol(conn: &Connection, file_id: i64, name: &str) -> i64 {
        insert_symbol(InsertSymbolArgs {
            conn,
            file_id,
            name,
            kind: "function",
            line: 1,
            col: 1,
            end_line: 1,
            end_col: 1,
            ast_kind: "function",
            importance_score: 0.0,
            container: None,
        })
        .expect("insert symbol")
    }

    fn ref_row_count(conn: &Connection) -> i64 {
        conn.query_row("SELECT COUNT(*) FROM references_table", [], |r| r.get(0))
            .unwrap()
    }

    #[test]
    fn populate_references_links_importing_file_to_referenced_file() {
        let conn = temp_conn("populate_links");
        let main_id = insert_file(&conn, "src/main.ts", 10, 1, "ts").unwrap();
        let utils_id = insert_file(&conn, "src/utils.ts", 10, 1, "ts").unwrap();
        insert_file(&conn, "src/unused.ts", 10, 1, "ts").unwrap();
        let other_id = add_symbol(&conn, utils_id, "other");
        let helper_id = add_symbol(&conn, utils_id, "helper");

        insert_import(&conn, main_id, "./utils", "helper", Some("src/utils.ts")).unwrap();
        insert_import(&conn, main_id, "./utils", "nope", Some("src/utils.ts")).unwrap();
        insert_import(&conn, main_id, "./gone", "x", Some("src/gone.ts")).unwrap();
        insert_import(&conn, main_id, "react", "React", None).unwrap();
        insert_import(&conn, main_id, "./empty", "e", Some("")).unwrap();

        let count = populate_references_from_imports(&conn).unwrap();
        assert_eq!(count, 2);
        assert_eq!(ref_row_count(&conn), 2);

        let rows: Vec<(i64, i64, i64, i64)> = {
            let mut stmt = conn
                .prepare("SELECT file_id, symbol_id, line, col FROM references_table")
                .unwrap();
            let mut rows = stmt.query([]).unwrap();
            let mut out = Vec::new();
            while let Some(row) = rows.next().unwrap() {
                out.push((
                    row.get(0).unwrap(),
                    row.get(1).unwrap(),
                    row.get(2).unwrap(),
                    row.get(3).unwrap(),
                ));
            }
            out
        };
        for (file_id, _sym, line, col) in &rows {
            assert_eq!(*file_id, main_id);
            assert_eq!(*line, 0);
            assert_eq!(*col, 0);
        }
        let symbol_ids: Vec<i64> = rows.iter().map(|(_, s, _, _)| *s).collect();
        assert!(
            symbol_ids.contains(&helper_id),
            "name match should target the named symbol"
        );
        assert!(
            symbol_ids.contains(&other_id),
            "unmatched names should fall back to the first symbol of the referenced file"
        );
    }

    #[test]
    fn populate_references_matches_relative_resolved_against_absolute_files() {
        let conn = temp_conn("populate_path_forms");
        let main_id = insert_file(&conn, "C:/fake/proj/src/main.ts", 10, 1, "ts").unwrap();
        let utils_id = insert_file(&conn, "C:/fake/proj/src/utils.ts", 10, 1, "ts").unwrap();
        add_symbol(&conn, utils_id, "helper");

        insert_import(&conn, main_id, "./utils", "helper", Some("src/utils.ts")).unwrap();

        let count = populate_references_from_imports(&conn).unwrap();
        assert_eq!(count, 1);
        let importing: i64 = conn
            .query_row("SELECT file_id FROM references_table", [], |r| r.get(0))
            .unwrap();
        assert_eq!(importing, main_id);
    }

    #[test]
    fn populate_references_matches_absolute_resolved_against_relative_files() {
        let conn = temp_conn("populate_path_forms_rev");
        let main_id = insert_file(&conn, "src/main.ts", 10, 1, "ts").unwrap();
        let utils_id = insert_file(&conn, "src/utils.ts", 10, 1, "ts").unwrap();
        add_symbol(&conn, utils_id, "helper");

        insert_import(
            &conn,
            main_id,
            "./utils",
            "helper",
            Some("C:/fake/proj/src/utils.ts"),
        )
        .unwrap();

        let count = populate_references_from_imports(&conn).unwrap();
        assert_eq!(count, 1);
    }

    #[test]
    fn populate_references_replaces_existing_rows() {
        let conn = temp_conn("populate_replaces");
        let a_id = insert_file(&conn, "src/a.ts", 10, 1, "ts").unwrap();
        let b_id = insert_file(&conn, "src/b.ts", 10, 1, "ts").unwrap();
        let b_sym = add_symbol(&conn, b_id, "bfn");
        insert_reference(&conn, b_sym, a_id, 2, 5).unwrap();
        assert_eq!(ref_row_count(&conn), 1);

        insert_import(&conn, a_id, "./b", "bfn", Some("src/b.ts")).unwrap();
        let count = populate_references_from_imports(&conn).unwrap();
        assert_eq!(count, 1);
        assert_eq!(ref_row_count(&conn), 1);
        let (sym, file, line, col): (i64, i64, i64, i64) = conn
            .query_row(
                "SELECT symbol_id, file_id, line, col FROM references_table",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap();
        assert_eq!(sym, b_sym);
        assert_eq!(file, a_id);
        assert_eq!(line, 0);
        assert_eq!(col, 0);
    }

    #[test]
    fn recalculate_importance_scores_imports_sets_nonzero_scores() {
        let conn = temp_conn("recalc_imports");
        let a1_id = insert_file(&conn, "src/a1.ts", 10, 1, "ts").unwrap();
        let a2_id = insert_file(&conn, "src/a2.ts", 10, 1, "ts").unwrap();
        let b_id = insert_file(&conn, "src/b.ts", 10, 1, "ts").unwrap();
        let b_sym = add_symbol(&conn, b_id, "shared");
        let a1_sym = add_symbol(&conn, a1_id, "a1fn");

        insert_import(&conn, a1_id, "./b", "shared", Some("src/b.ts")).unwrap();
        insert_import(&conn, a2_id, "./b", "shared", Some("src/b.ts")).unwrap();

        let count = populate_references_from_imports(&conn).unwrap();
        assert_eq!(count, 2);
        recalculate_importance_scores_imports(&conn).unwrap();

        let b_score: f64 = conn
            .query_row(
                "SELECT importance_score FROM symbols WHERE id = ?1",
                params![b_sym],
                |r| r.get(0),
            )
            .unwrap();
        assert!((b_score - 2.0).abs() < f64::EPSILON);
        let a1_score: f64 = conn
            .query_row(
                "SELECT importance_score FROM symbols WHERE id = ?1",
                params![a1_sym],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(a1_score, 0.0);
    }

    #[test]
    fn recalculate_importance_scores_imports_caps_at_ten() {
        let conn = temp_conn("recalc_cap");
        let b_id = insert_file(&conn, "src/b.ts", 10, 1, "ts").unwrap();
        let b_sym = add_symbol(&conn, b_id, "shared");

        for i in 0..12 {
            let a_id = insert_file(&conn, &format!("src/a{}.ts", i), 10, 1, "ts").unwrap();
            insert_import(&conn, a_id, "./b", "shared", Some("src/b.ts")).unwrap();
        }

        populate_references_from_imports(&conn).unwrap();
        recalculate_importance_scores_imports(&conn).unwrap();

        let b_score: f64 = conn
            .query_row(
                "SELECT importance_score FROM symbols WHERE id = ?1",
                params![b_sym],
                |r| r.get(0),
            )
            .unwrap();
        assert!((b_score - 10.0).abs() < f64::EPSILON);
    }

    #[test]
    fn populate_references_skips_imports_without_resolved_file_or_symbols() {
        let conn = temp_conn("populate_skips");
        let a_id = insert_file(&conn, "src/a.ts", 10, 1, "ts").unwrap();
        insert_file(&conn, "src/b.ts", 10, 1, "ts").unwrap();
        insert_import(&conn, a_id, "./b", "x", Some("src/b.ts")).unwrap();

        let count = populate_references_from_imports(&conn).unwrap();
        assert_eq!(count, 0);
        assert_eq!(ref_row_count(&conn), 0);
    }

    #[test]
    fn recalculate_importance_scores_scales_with_reference_count() {
        let conn = temp_conn("recalc_plain");
        let a_id = insert_file(&conn, "src/a.ts", 10, 1, "ts").unwrap();
        let b_id = insert_file(&conn, "src/b.ts", 10, 1, "ts").unwrap();
        let c_id = insert_file(&conn, "src/c.ts", 10, 1, "ts").unwrap();
        let b_sym = add_symbol(&conn, b_id, "bfn");
        let c_sym = add_symbol(&conn, c_id, "cfn");
        let untouched = add_symbol(&conn, c_id, "cfn2");

        insert_reference(&conn, b_sym, a_id, 1, 1).unwrap();
        insert_reference(&conn, b_sym, a_id, 2, 1).unwrap();
        insert_reference(&conn, b_sym, a_id, 3, 1).unwrap();
        insert_reference(&conn, c_sym, a_id, 4, 1).unwrap();

        recalculate_importance_scores(&conn).unwrap();

        let score = |sym: i64| -> f64 {
            conn.query_row(
                "SELECT importance_score FROM symbols WHERE id = ?1",
                params![sym],
                |r| r.get(0),
            )
            .unwrap()
        };
        assert!((score(b_sym) - 0.75).abs() < f64::EPSILON);
        assert!((score(c_sym) - 0.5).abs() < f64::EPSILON);
        assert_eq!(score(untouched), 0.0);
    }

    #[test]
    fn code_chunk_and_fts_inserts_persist() {
        let conn = temp_conn("chunks_fts");
        let file_id = insert_file(&conn, "src/x.ts", 10, 1, "ts").unwrap();
        let sym_id = add_symbol(&conn, file_id, "xf");

        let chunk_id = insert_code_chunk(
            &conn,
            file_id,
            Some(sym_id),
            "XModule",
            1,
            3,
            "fn xf() { aardvark }",
            "h1",
        )
        .unwrap();
        insert_fts_entry(&conn, "src/x.ts", "XModule", "xf", "fn xf() { aardvark }").unwrap();

        let (id, stored_file, stored_sym, content): (i64, i64, Option<i64>, String) = conn
            .query_row(
                "SELECT id, file_id, symbol_id, content FROM code_chunks WHERE id = ?1",
                params![chunk_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap();
        assert_eq!(id, chunk_id);
        assert_eq!(stored_file, file_id);
        assert_eq!(stored_sym, Some(sym_id));
        assert!(content.contains("aardvark"));

        let fts_path: String = conn
            .query_row(
                "SELECT path FROM code_fts WHERE path = ?1",
                params!["src/x.ts"],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(fts_path, "src/x.ts");
    }

    #[test]
    fn clear_file_index_removes_derived_rows() {
        let conn = temp_conn("clear_index");
        let file_id = insert_file(&conn, "src/y.ts", 10, 1, "ts").unwrap();
        let sym_id = add_symbol(&conn, file_id, "yf");
        insert_code_chunk(&conn, file_id, Some(sym_id), "", 1, 1, "fn yf() {}", "h2").unwrap();
        insert_fts_entry(&conn, "src/y.ts", "", "yf", "fn yf() {}").unwrap();
        insert_import(&conn, file_id, "./z", "z", Some("src/z.ts")).unwrap();
        insert_summary(&conn, file_id, "summary text").unwrap();

        clear_file_index(&conn, file_id).unwrap();

        let counts: (i64, i64, i64, i64) = conn
            .query_row(
                "SELECT (SELECT COUNT(*) FROM code_chunks),
                        (SELECT COUNT(*) FROM code_fts),
                        (SELECT COUNT(*) FROM imports),
                        (SELECT COUNT(*) FROM symbols)",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap();
        assert_eq!(counts, (0, 0, 0, 0));

        let files_left = get_file_count(&conn).unwrap();
        assert_eq!(files_left, 1);
    }
}
