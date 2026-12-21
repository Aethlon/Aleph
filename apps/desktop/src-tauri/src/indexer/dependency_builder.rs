use rusqlite::{params, Connection};
use std::collections::{HashMap, HashSet};

pub struct DependencyBuilder<'a> {
    conn: &'a Connection,
}

#[derive(Debug, Clone)]
pub struct SymbolDep {
    pub source_name: String,
    pub source_file: String,
    pub target_name: String,
    pub target_file: String,
    pub relation: String,
    pub strength: f64,
    pub confidence: f64,
}

#[derive(Debug, Clone)]
pub struct ImpactEntry {
    pub symbol_name: String,
    pub file_path: String,
    pub impact_type: String,
    pub depth: usize,
}

impl<'a> DependencyBuilder<'a> {
    pub fn new(conn: &'a Connection) -> Self {
        Self { conn }
    }

    pub fn build_all(&self) -> Result<usize, String> {
        self.clear_all()?;

        let mut deps = Vec::new();

        let import_deps = self.resolve_imports()?;
        deps.extend(import_deps);

        let ref_deps = self.build_call_references()?;
        deps.extend(ref_deps);

        let mut count = 0;
        for dep in &deps {
            self.insert_dependency(dep)?;
            count += 1;
        }

        // Cycle annotation (Tarjan SCC) is cheap and keeps [IMPACT] honest.
        self.update_cycles()?;

        Ok(count)
    }

    /// Update the graph rows invalidated by changed files. Import edges are
    /// rebuilt both for the changed importer and for every importer targeting a
    /// changed module, so renames/removals cannot leave stale reverse edges.
    pub fn update_files(&self, paths: &[String]) -> Result<usize, String> {
        if paths.is_empty() {
            return Ok(0);
        }

        if paths.len() > 50 {
            // Bulk update: rebuild import symbol dependencies in 1 single query.
            // Gated and atomic, like every other graph write.
            return super::write_txn::with_write_txn(self.conn, |txn| {
                txn.execute(
                    "DELETE FROM symbol_dependencies WHERE relation = 'imports'",
                    [],
                )
                .map_err(|e| e.to_string())?;

                let count = txn
                    .execute(
                        "INSERT OR IGNORE INTO symbol_dependencies
                        (source_symbol_id, target_symbol_id, source_file_id, target_file_id, relation, strength)
                     SELECT src.id, tgt.id, src.file_id, tgt.file_id, 'imports', 1.0
                     FROM imports i
                     JOIN files target_file ON target_file.path = i.resolved_path
                     JOIN symbols src ON src.file_id = i.file_id
                     JOIN symbols tgt ON tgt.file_id = target_file.id AND tgt.name = i.name
                     WHERE src.id != tgt.id",
                        [],
                    )
                    .map_err(|e| e.to_string())?;

                txn.execute("DELETE FROM impact_map", [])
                    .map_err(|e| e.to_string())?;
                Ok(count)
            });
        }

        // `BEGIN IMMEDIATE` + the in-process gate: a deferred transaction here
        // would read `files` and then write, which fails outright with
        // SQLITE_BUSY_SNAPSHOT the moment a parse worker commits.
        let count = super::write_txn::with_write_txn(self.conn, |txn| {
            let mut count = 0usize;
            for path in paths {
                txn.execute(
                    "DELETE FROM symbol_dependencies
                 WHERE source_file_id = (SELECT id FROM files WHERE path = ?1)
                    OR target_file_id = (SELECT id FROM files WHERE path = ?1)",
                    params![path],
                )
                .map_err(|e| e.to_string())?;

                count += txn
                    .execute(
                        "INSERT OR IGNORE INTO symbol_dependencies
                        (source_symbol_id, target_symbol_id, source_file_id, target_file_id, relation, strength)
                     SELECT src.id, tgt.id, src.file_id, tgt.file_id, 'imports', 1.0
                     FROM imports i
                     JOIN files target_file ON target_file.path = i.resolved_path
                     JOIN symbols src ON src.file_id = i.file_id
                     JOIN symbols tgt ON tgt.file_id = target_file.id AND tgt.name = i.name
                     WHERE (i.file_id = (SELECT id FROM files WHERE path = ?1) OR i.resolved_path = ?1)
                       AND src.id != tgt.id",
                        params![path],
                    )
                    .map_err(|e| e.to_string())?;
            }
            Ok(count)
        })?;

        self.update_cycles()?;
        Ok(count)
    }

    pub fn update_file(&self, file_path: &str) -> Result<usize, String> {
        self.conn
            .execute(
                "DELETE FROM symbol_dependencies WHERE source_file_id IN (SELECT id FROM files WHERE path = ?1) OR target_file_id IN (SELECT id FROM files WHERE path = ?1)",
                params![file_path],
            )
            .map_err(|e| e.to_string())?;

        let mut count = 0;

        let file_id: Option<i64> = self
            .conn
            .query_row(
                "SELECT id FROM files WHERE path = ?1",
                params![file_path],
                |row| row.get(0),
            )
            .ok();

        if let Some(fid) = file_id {
            let imports = self.resolve_imports_for_file(fid)?;
            for dep in &imports {
                self.insert_dependency(dep)?;
                count += 1;
            }

            let refs = self.build_references_for_file(fid)?;
            for dep in &refs {
                self.insert_dependency(dep)?;
                count += 1;
            }
        }

        self.update_cycles()?;

        Ok(count)
    }

    pub fn clear_all(&self) -> Result<(), String> {
        self.conn
            .execute("DELETE FROM symbol_dependencies", [])
            .map_err(|e| e.to_string())?;
        self.conn
            .execute("DELETE FROM graph_cycles", [])
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    fn resolve_imports(&self) -> Result<Vec<SymbolDep>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT i.source, i.name, f.path, s.name, tf.path \
                 FROM imports i \
                 JOIN files f ON i.file_id = f.id \
                 JOIN symbols s ON s.name = i.name \
                 JOIN files tf ON s.file_id = tf.id \
                 WHERE tf.path LIKE '%' || i.source || '%'",
            )
            .map_err(|e| e.to_string())?;

        let mut deps = Vec::new();
        let mut rows = stmt.query([]).map_err(|e| e.to_string())?;

        while let Some(row) = rows.next().map_err(|e| e.to_string())? {
            let source_file: String = row.get(2).map_err(|e| e.to_string())?;
            let target_name: String = row.get(3).map_err(|e| e.to_string())?;
            let target_file: String = row.get(4).map_err(|e| e.to_string())?;

            deps.push(SymbolDep {
                source_name: row.get(1).map_err(|e| e.to_string())?,
                source_file,
                target_name,
                target_file,
                relation: "imports".to_string(),
                strength: 1.0,
                confidence: 1.0,
            });
        }

        Ok(deps)
    }

    fn resolve_imports_for_file(&self, file_id: i64) -> Result<Vec<SymbolDep>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT i.source, i.name, f.path, s.name, tf.path \
                 FROM imports i \
                 JOIN files f ON i.file_id = f.id \
                 JOIN symbols s ON s.name = i.name \
                 JOIN files tf ON s.file_id = tf.id \
                 WHERE i.file_id = ?1 AND tf.path LIKE '%' || i.source || '%'",
            )
            .map_err(|e| e.to_string())?;

        let mut deps = Vec::new();
        let mut rows = stmt.query(params![file_id]).map_err(|e| e.to_string())?;

        while let Some(row) = rows.next().map_err(|e| e.to_string())? {
            let source_file: String = row.get(2).map_err(|e| e.to_string())?;
            let target_name: String = row.get(3).map_err(|e| e.to_string())?;
            let target_file: String = row.get(4).map_err(|e| e.to_string())?;

            deps.push(SymbolDep {
                source_name: row.get(1).map_err(|e| e.to_string())?,
                source_file,
                target_name,
                target_file,
                relation: "imports".to_string(),
                strength: 1.0,
                confidence: 1.0,
            });
        }

        Ok(deps)
    }

    fn build_call_references(&self) -> Result<Vec<SymbolDep>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT src_s.name, src_f.path, tgt_s.name, tgt_f.path, COUNT(*) as ref_count \
                 FROM references_table r \
                 JOIN symbols tgt_s ON r.symbol_id = tgt_s.id \
                 JOIN files tgt_f ON tgt_s.file_id = tgt_f.id \
                 JOIN symbols src_s ON src_s.file_id = r.file_id \
                    AND r.line >= src_s.line AND r.line <= src_s.end_line \
                 JOIN files src_f ON src_s.file_id = src_f.id \
                 WHERE src_s.id != tgt_s.id AND src_f.path != tgt_f.path \
                 GROUP BY src_s.name, src_f.path, tgt_s.name, tgt_f.path",
            )
            .map_err(|e| e.to_string())?;

        let mut deps = Vec::new();
        let mut rows = stmt.query([]).map_err(|e| e.to_string())?;

        while let Some(row) = rows.next().map_err(|e| e.to_string())? {
            let ref_count: i64 = row.get(4).map_err(|e| e.to_string())?;
            let strength = 1.0 - 1.0 / (1.0 + ref_count as f64);

            deps.push(SymbolDep {
                source_name: row.get(0).map_err(|e| e.to_string())?,
                source_file: row.get(1).map_err(|e| e.to_string())?,
                target_name: row.get(2).map_err(|e| e.to_string())?,
                target_file: row.get(3).map_err(|e| e.to_string())?,
                relation: "uses".to_string(),
                strength,
                // "uses" edges come from references_table rows that fall inside
                // the containing symbol's span - an inferred (not explicit)
                // attribution, so it carries a confidence flag.
                confidence: 0.85,
            });
        }

        Ok(deps)
    }

    fn build_references_for_file(&self, file_id: i64) -> Result<Vec<SymbolDep>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT src_s.name, src_f.path, tgt_s.name, tgt_f.path, COUNT(*) as ref_count \
                 FROM references_table r \
                 JOIN symbols tgt_s ON r.symbol_id = tgt_s.id \
                 JOIN files tgt_f ON tgt_s.file_id = tgt_f.id \
                 JOIN symbols src_s ON src_s.file_id = r.file_id \
                    AND r.line >= src_s.line AND r.line <= src_s.end_line \
                 JOIN files src_f ON src_s.file_id = src_f.id \
                 WHERE src_s.id != tgt_s.id AND src_f.path != tgt_f.path \
                   AND (src_s.file_id = ?1 OR tgt_s.file_id = ?1) \
                 GROUP BY src_s.name, src_f.path, tgt_s.name, tgt_f.path",
            )
            .map_err(|e| e.to_string())?;

        let mut deps = Vec::new();
        let mut rows = stmt.query(params![file_id]).map_err(|e| e.to_string())?;

        while let Some(row) = rows.next().map_err(|e| e.to_string())? {
            let ref_count: i64 = row.get(4).map_err(|e| e.to_string())?;
            let strength = 1.0 - 1.0 / (1.0 + ref_count as f64);

            deps.push(SymbolDep {
                source_name: row.get(0).map_err(|e| e.to_string())?,
                source_file: row.get(1).map_err(|e| e.to_string())?,
                target_name: row.get(2).map_err(|e| e.to_string())?,
                target_file: row.get(3).map_err(|e| e.to_string())?,
                relation: "uses".to_string(),
                strength,
                confidence: 0.85,
            });
        }

        Ok(deps)
    }

    fn insert_dependency(&self, dep: &SymbolDep) -> Result<(), String> {
        self.conn.execute(
            "INSERT OR IGNORE INTO symbol_dependencies (source_symbol_id, target_symbol_id, source_file_id, target_file_id, relation, strength, confidence) \
             SELECT src.id, tgt.id, src.file_id, tgt.file_id, ?1, ?2, ?7 \
             FROM symbols src, symbols tgt \
             WHERE src.name = ?3 AND src.file_id = (SELECT id FROM files WHERE path = ?4 LIMIT 1) \
               AND tgt.name = ?5 AND tgt.file_id = (SELECT id FROM files WHERE path = ?6 LIMIT 1)",
            params![
                dep.relation,
                dep.strength,
                dep.source_name,
                dep.source_file,
                dep.target_name,
                dep.target_file,
                dep.confidence,
            ],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Recompute strongly-connected components (Tarjan SCC) over the symbol
    /// dependency graph and write them to `graph_cycles`. A symbol in a
    /// multi-member SCC is "cyclic" — edits there ripple in loops, which the
    /// impact analysis surfaces as a warning.
    fn update_cycles(&self) -> Result<(), String> {
        self.conn
            .execute("DELETE FROM graph_cycles", [])
            .map_err(|e| e.to_string())?;

        let mut adj: HashMap<i64, Vec<i64>> = HashMap::new();
        let mut nodes: HashSet<i64> = HashSet::new();
        {
            let mut stmt = self
                .conn
                .prepare("SELECT source_symbol_id, target_symbol_id FROM symbol_dependencies")
                .map_err(|e| e.to_string())?;
            let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
            while let Some(row) = rows.next().map_err(|e| e.to_string())? {
                let src: i64 = row.get(0).map_err(|e| e.to_string())?;
                let tgt: i64 = row.get(1).map_err(|e| e.to_string())?;
                adj.entry(src).or_default().push(tgt);
                nodes.insert(src);
                nodes.insert(tgt);
            }
        }

        // Iterative Tarjan (avoids stack overflows on deep graphs).
        let mut index = 0i64;
        let mut indices: HashMap<i64, i64> = HashMap::new();
        let mut lowlink: HashMap<i64, i64> = HashMap::new();
        let mut on_stack: HashSet<i64> = HashSet::new();
        let mut stack: Vec<i64> = Vec::new();
        let mut cycle_id = 0i64;

        for start in nodes {
            if indices.contains_key(&start) {
                continue;
            }
            // (node, next_child_pos) work stack.
            let mut work: Vec<(i64, usize)> = vec![(start, 0)];
            indices.insert(start, index);
            lowlink.insert(start, index);
            index += 1;
            stack.push(start);
            on_stack.insert(start);

            while let Some((node, pos)) = work.last().copied() {
                let children = adj.get(&node).cloned().unwrap_or_default();
                if pos < children.len() {
                    let child = children[pos];
                    work.last_mut().unwrap().1 += 1;
                    let is_new = !indices.contains_key(&child);
                    indices.insert(child, index);
                    lowlink.insert(child, index);
                    if is_new {
                        index += 1;
                        stack.push(child);
                        on_stack.insert(child);
                        work.push((child, 0));
                    } else if on_stack.contains(&child) {
                        let child_ll = *lowlink.get(&child).unwrap_or(&index);
                        let cur = lowlink.get_mut(&node).unwrap();
                        *cur = (*cur).min(child_ll);
                    }
                } else {
                    work.pop();
                    if let Some(&parent) = work.last().map(|(p, _)| p) {
                        let node_ll = *lowlink.get(&node).unwrap_or(&index);
                        let parent_ll = lowlink.get_mut(&parent).unwrap();
                        *parent_ll = (*parent_ll).min(node_ll);
                    }
                    if lowlink.get(&node).copied().unwrap_or(index)
                        == *indices.get(&node).unwrap_or(&index)
                    {
                        // Root of an SCC - pop the stack.
                        let mut component: Vec<i64> = Vec::new();
                        loop {
                            let w = stack.pop().unwrap_or_default();
                            on_stack.remove(&w);
                            component.push(w);
                            if w == node {
                                break;
                            }
                        }
                        if component.len() > 1 {
                            cycle_id += 1;
                            for member in component {
                                self.conn.execute(
                                    "INSERT OR IGNORE INTO graph_cycles (symbol_id, cycle_id) VALUES (?1, ?2)",
                                    params![member, cycle_id],
                                )
                                .map_err(|e| e.to_string())?;
                            }
                        }
                    }
                }
            }
        }

        Ok(())
    }
}
