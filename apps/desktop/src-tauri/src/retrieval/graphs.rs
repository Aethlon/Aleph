use rusqlite::Connection;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

pub struct DependencyGraph {
    pub imports: HashMap<String, HashSet<String>>, // file -> imported files (absolute)
    pub imported_by: HashMap<String, HashSet<String>>, // file -> importing files (absolute)
}

pub struct ReferenceGraph {
    pub file_to_symbols: HashMap<String, Vec<DbSymbol>>, // file_path -> symbols defined in it
    pub symbol_to_file: HashMap<String, String>,         // symbol_name -> file_path
    pub symbol_calls: HashMap<String, HashSet<String>>,  // symbol A -> symbols referenced inside A
    pub symbol_called_by: HashMap<String, HashSet<String>>, // symbol B -> symbols referencing B
}

#[derive(Clone, Debug)]
pub struct DbSymbol {
    pub id: i64,
    pub name: String,
    pub kind: String,
    pub line: usize,
    pub container: Option<String>,
}

impl DependencyGraph {
    pub fn build(conn: &Connection) -> Result<Self, String> {
        let mut imports = HashMap::new();
        let mut imported_by = HashMap::new();

        // 1. Fetch all files
        let mut stmt = conn
            .prepare("SELECT id, path FROM files")
            .map_err(|e| e.to_string())?;
        let file_rows = stmt
            .query_map([], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|e| e.to_string())?;

        let mut file_map = HashMap::new();
        for (id, path) in file_rows.flatten() {
            file_map.insert(id, path);
        }

        // 2. Fetch all imports
        let mut stmt = conn
            .prepare("SELECT file_id, source FROM imports")
            .map_err(|e| e.to_string())?;
        let mut rows = stmt.query([]).map_err(|e| e.to_string())?;

        while let Some(row) = rows.next().map_err(|e| e.to_string())? {
            let file_id: i64 = row.get(0).map_err(|e| e.to_string())?;
            let source: String = row.get(1).map_err(|e| e.to_string())?;

            if let Some(file_path) = file_map.get(&file_id) {
                // Resolve relative path imports to absolute path imports
                let resolved = resolve_import_path(file_path, &source);
                if resolved.exists() {
                    // Normalize to forward slashes: the DB stores normalized paths
                    // and callers query with them, so native separators would miss.
                    let resolved_str = resolved.to_string_lossy().replace('\\', "/");

                    imports
                        .entry(file_path.clone())
                        .or_insert_with(HashSet::new)
                        .insert(resolved_str.clone());

                    imported_by
                        .entry(resolved_str)
                        .or_insert_with(HashSet::new)
                        .insert(file_path.clone());
                }
            }
        }

        Ok(Self {
            imports,
            imported_by,
        })
    }

    /// Impact Analysis: traverses imports upwards to find all files affected
    /// by editing a given file, capped at the canonical blast-radius depth so
    /// it agrees with the symbol-level impact analyzer.
    pub fn find_all_dependents(&self, file_path: &str) -> Vec<String> {
        self.find_all_dependents_depth(file_path, crate::indexer::deps_traversal::MAX_IMPACT_DEPTH)
    }

    /// Depth-capped upward traversal over `imported_by` (canonical shared BFS).
    pub fn find_all_dependents_depth(&self, file_path: &str, max_depth: usize) -> Vec<String> {
        crate::indexer::deps_traversal::reverse_bfs(&file_path.to_string(), max_depth, |p| {
            self.imported_by
                .get(p)
                .map(|deps| deps.iter().cloned().collect())
                .unwrap_or_default()
        })
        .into_iter()
        .map(|(path, _)| path)
        .collect()
    }
}

impl ReferenceGraph {
    pub fn build(conn: &Connection) -> Result<Self, String> {
        let mut file_to_symbols = HashMap::new();
        let mut symbol_to_file = HashMap::new();
        let mut symbol_calls = HashMap::new();
        let mut symbol_called_by = HashMap::new();

        // 1. Fetch all symbols
        let mut stmt = conn.prepare(
            "SELECT s.id, s.name, s.kind, s.line, s.container, f.path FROM symbols s JOIN files f ON s.file_id = f.id"
        ).map_err(|e| e.to_string())?;

        let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
        while let Some(row) = rows.next().map_err(|e| e.to_string())? {
            let id: i64 = row.get(0).map_err(|e| e.to_string())?;
            let name: String = row.get(1).map_err(|e| e.to_string())?;
            let kind: String = row.get(2).map_err(|e| e.to_string())?;
            let line: i64 = row.get(3).map_err(|e| e.to_string())?;
            let container: Option<String> = row.get(4).map_err(|e| e.to_string())?;
            let file_path: String = row.get(5).map_err(|e| e.to_string())?;

            let sym = DbSymbol {
                id,
                name: name.clone(),
                kind,
                line: line as usize,
                container,
            };

            symbol_to_file.insert(name.clone(), file_path.clone());
            file_to_symbols
                .entry(file_path)
                .or_insert_with(Vec::new)
                .push(sym);
        }

        // Sort symbols in each file by line number for range calculations
        for symbols in file_to_symbols.values_mut() {
            symbols.sort_by_key(|s| s.line);
        }

        // 2. Fetch all references
        let mut stmt = conn.prepare(
            "SELECT r.symbol_id, r.line, f.path FROM references_table r JOIN files f ON r.file_id = f.id"
        ).map_err(|e| e.to_string())?;

        // Map symbol_id to its name
        let mut stmt_sym_map = conn
            .prepare("SELECT id, name FROM symbols")
            .map_err(|e| e.to_string())?;
        let sym_name_rows = stmt_sym_map
            .query_map([], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|e| e.to_string())?;

        let mut sym_id_to_name = HashMap::new();
        for (id, name) in sym_name_rows.flatten() {
            sym_id_to_name.insert(id, name);
        }

        let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
        while let Some(row) = rows.next().map_err(|e| e.to_string())? {
            let referenced_sym_id: i64 = row.get(0).map_err(|e| e.to_string())?;
            let ref_line: i64 = row.get(1).map_err(|e| e.to_string())?;
            let ref_file_path: String = row.get(2).map_err(|e| e.to_string())?;

            if let Some(referenced_sym_name) = sym_id_to_name.get(&referenced_sym_id) {
                // Find which symbol in ref_file_path spans the ref_line
                if let Some(symbols) = file_to_symbols.get(&ref_file_path) {
                    let mut caller_sym_name = None;

                    // The caller symbol is the symbol starting at or closest before the reference line
                    for (i, sym) in symbols.iter().enumerate() {
                        if sym.line <= ref_line as usize {
                            // Check if there is a next symbol in the file
                            let next_start =
                                symbols.get(i + 1).map(|s| s.line).unwrap_or(usize::MAX);
                            if (ref_line as usize) < next_start {
                                caller_sym_name = Some(&sym.name);
                                break;
                            }
                        }
                    }

                    if let Some(caller) = caller_sym_name {
                        if caller != referenced_sym_name {
                            symbol_calls
                                .entry(caller.clone())
                                .or_insert_with(HashSet::new)
                                .insert(referenced_sym_name.clone());

                            symbol_called_by
                                .entry(referenced_sym_name.clone())
                                .or_insert_with(HashSet::new)
                                .insert(caller.clone());
                        }
                    }
                }
            }
        }

        Ok(Self {
            file_to_symbols,
            symbol_to_file,
            symbol_calls,
            symbol_called_by,
        })
    }

    /// Relationship Traversal: find all symbols calling a specific symbol
    pub fn find_callers(&self, symbol: &str) -> Vec<String> {
        self.symbol_called_by
            .get(symbol)
            .map(|set| set.iter().cloned().collect())
            .unwrap_or_default()
    }

    /// Relationship Traversal: find all symbols called by a specific symbol
    pub fn find_callees(&self, symbol: &str) -> Vec<String> {
        self.symbol_calls
            .get(symbol)
            .map(|set| set.iter().cloned().collect())
            .unwrap_or_default()
    }
}

fn resolve_import_path(file_path: &str, source: &str) -> PathBuf {
    let parent = Path::new(file_path)
        .parent()
        .unwrap_or_else(|| Path::new(""));
    let resolved = parent.join(source);

    // If file exists as is, return it
    if resolved.exists() {
        return normalize_path(&resolved);
    }

    // Try standard code extensions
    for ext in &["ts", "tsx", "js", "jsx", "rs", "go", "py"] {
        let with_ext = resolved.with_extension(ext);
        if with_ext.exists() {
            return normalize_path(&with_ext);
        }
    }

    // Check if it's a directory containing an index file
    if resolved.is_dir() {
        for ext in &["ts", "tsx", "js", "jsx"] {
            let index_file = resolved.join("index").with_extension(ext);
            if index_file.exists() {
                return normalize_path(&index_file);
            }
        }
    }

    normalize_path(&resolved)
}

/// Collapses `.` and `..` path components so `src/./file.ts` becomes
/// `src/file.ts` — otherwise keys never match the normalized DB paths.
fn normalize_path(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for comp in path.components() {
        match comp {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                normalized.pop();
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    normalized
}
