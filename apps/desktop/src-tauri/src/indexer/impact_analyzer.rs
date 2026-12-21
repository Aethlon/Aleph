use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

use super::deps_traversal::{reverse_bfs, MAX_IMPACT_DEPTH};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImpactResult {
    pub direct_deps: Vec<SymbolRef>,
    pub dependents: Vec<SymbolRef>,
    pub transitive_impact: Vec<FileRef>,
    pub risk_score: f64,
    /// True when the symbol sits in a multi-member strongly-connected
    /// component (Tarjan SCC written by dependency_builder::update_cycles).
    pub in_cycle: bool,
    /// Other members of the same cycle (empty when `in_cycle` is false).
    pub cycle_members: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SymbolRef {
    pub name: String,
    pub file_path: String,
    pub kind: String,
    pub line: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileRef {
    pub path: String,
    pub affected_symbols: Vec<String>,
    pub depth: usize,
}

pub struct ImpactAnalyzer<'a> {
    conn: &'a Connection,
}

impl<'a> ImpactAnalyzer<'a> {
    pub fn new(conn: &'a Connection) -> Self {
        Self { conn }
    }

    pub fn get_impact(
        &self,
        symbol_name: &str,
        file_path: Option<&str>,
    ) -> Result<ImpactResult, String> {
        let symbol = self.find_symbol(symbol_name, file_path)?;
        let symbol_id = symbol.0;

        let direct_deps = self.get_direct_deps(symbol_id)?;
        let dependents = self.get_dependents(symbol_id)?;
        let transitive_impact = self.get_transitive_impact(symbol_id)?;

        let risk_score =
            self.calculate_risk_score(dependents.len(), &direct_deps, &transitive_impact);

        let (in_cycle, cycle_members) = self.get_cycle_info(symbol_id)?;

        Ok(ImpactResult {
            direct_deps,
            dependents,
            transitive_impact,
            risk_score,
            in_cycle,
            cycle_members,
        })
    }

    /// Read cycle membership from `graph_cycles` (written by the Tarjan SCC
    /// pass) and resolve the other member names.
    fn get_cycle_info(&self, symbol_id: i64) -> Result<(bool, Vec<String>), String> {
        let cycle_id: Option<i64> = self
            .conn
            .query_row(
                "SELECT cycle_id FROM graph_cycles WHERE symbol_id = ?1 LIMIT 1",
                params![symbol_id],
                |row| row.get(0),
            )
            .ok();
        let Some(cid) = cycle_id else {
            return Ok((false, Vec::new()));
        };
        let mut stmt = self
            .conn
            .prepare(
                "SELECT s.name FROM graph_cycles gc JOIN symbols s ON s.id = gc.symbol_id \
                 WHERE gc.cycle_id = ?1 AND gc.symbol_id != ?2 LIMIT 8",
            )
            .map_err(|e| e.to_string())?;
        let members: Vec<String> = stmt
            .query_map(params![cid, symbol_id], |row| row.get::<_, String>(0))
            .map_err(|e| e.to_string())?
            .filter_map(|r| r.ok())
            .collect();
        Ok((true, members))
    }

    pub fn get_dependency_map(&self, symbol_names: &[String]) -> Result<String, String> {
        let mut output = Vec::new();

        for name in symbol_names {
            let symbol = self.find_symbol(name, None);
            let symbol_id = match symbol {
                Ok((id, _, _)) => id,
                Err(_) => continue,
            };

            let file_path = self.get_symbol_file_path(symbol_id)?;
            let direct_deps = self.get_direct_deps(symbol_id)?;
            let dependents = self.get_dependents(symbol_id)?;

            let mut line = format!("{} [", file_path);

            let symbols_in_file: Vec<String> = self.get_symbols_in_file(&file_path)?;
            line.push_str(&symbols_in_file.join(", "));
            line.push(']');

            if !direct_deps.is_empty() {
                let dep_strs: Vec<String> = direct_deps
                    .iter()
                    .map(|d| format!("{} [{}]", d.file_path, d.name))
                    .collect();
                line.push_str(&format!("\n  -> depends on: {}", dep_strs.join(", ")));
            }

            if !dependents.is_empty() {
                let dep_strs: Vec<String> = dependents
                    .iter()
                    .map(|d| format!("{} [{}]", d.file_path, d.name))
                    .collect();
                line.push_str(&format!("\n  -> depended by: {}", dep_strs.join(", ")));
            }

            output.push(line);
        }

        Ok(output.join("\n\n"))
    }

    pub fn get_batch_impact(&self, symbol_names: &[String]) -> Result<Vec<ImpactResult>, String> {
        symbol_names
            .iter()
            .map(|s| self.get_impact(s, None))
            .collect()
    }

    /// Compact impact check for a set of file paths: finds the symbols each
    /// file declares, computes their impact, and renders an actionable
    /// warning block. Returns `Ok(None)` when there is nothing to warn about
    /// (no symbols indexed / no dependents) - callers should stay silent then.
    pub fn impact_summary_for_files(
        &self,
        file_paths: &[String],
    ) -> Result<Option<String>, String> {
        let mut hits: Vec<(String, ImpactResult)> = Vec::new();
        for path in file_paths {
            let symbols: Vec<(i64, String)> = {
                let mut stmt = self.conn.prepare(
                    "SELECT s.id, s.name FROM symbols s JOIN files f ON s.file_id = f.id WHERE f.path = ?1",
                ).map_err(|e| e.to_string())?;
                let rows = stmt
                    .query_map(params![path], |row| {
                        Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
                    })
                    .map_err(|e| e.to_string())?;
                rows.filter_map(|r| r.ok()).collect()
            };
            for (sym_id, name) in symbols {
                let deps = self.get_dependents(sym_id).unwrap_or_default();
                let transitive = self.get_transitive_impact(sym_id).unwrap_or_default();
                let (in_cycle, cycle_members) =
                    self.get_cycle_info(sym_id).unwrap_or((false, Vec::new()));
                if deps.is_empty() && transitive.is_empty() && !in_cycle {
                    continue;
                }
                let risk = self.calculate_risk_score(
                    deps.len(),
                    &self.get_direct_deps(sym_id).unwrap_or_default(),
                    &transitive,
                );
                hits.push((
                    name.clone(),
                    ImpactResult {
                        direct_deps: Vec::new(),
                        dependents: deps,
                        transitive_impact: transitive,
                        risk_score: risk,
                        in_cycle,
                        cycle_members,
                    },
                ));
            }
        }
        if hits.is_empty() {
            return Ok(None);
        }

        let mut out = String::from("? Impact Check - changes affect dependents:\n");
        for (name, impact) in hits {
            let top: Vec<String> = impact
                .transitive_impact
                .iter()
                .take(5)
                .map(|f| format!("  {} (depth {})", f.path, f.depth))
                .collect();
            out.push_str(&format!(
                "- {}: {} dependent(s), {} transitive file(s), risk {:.2}\n",
                name,
                impact.dependents.len(),
                impact.transitive_impact.len(),
                impact.risk_score
            ));
            if impact.in_cycle && !impact.cycle_members.is_empty() {
                out.push_str(&format!(
                    "  ? cyclic dependency cluster with: {}\n",
                    impact.cycle_members.join(", ")
                ));
            }
            out.push_str(&top.join("\n"));
            out.push('\n');
        }
        out.push_str("Verify dependents compile after editing (run the project's check command).");
        Ok(Some(out))
    }

    fn find_symbol(
        &self,
        name: &str,
        file_path: Option<&str>,
    ) -> Result<(i64, String, String), String> {
        if let Some(path) = file_path {
            let result = self.conn.query_row(
                "SELECT s.id, s.name, f.path FROM symbols s JOIN files f ON s.file_id = f.id WHERE s.name = ?1 AND f.path = ?2",
                params![name, path],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            );
            match result {
                Ok(row) => Ok(row),
                Err(_) => Err(format!("Symbol '{}' not found in '{}'", name, path)),
            }
        } else {
            let result = self.conn.query_row(
                "SELECT s.id, s.name, f.path FROM symbols s JOIN files f ON s.file_id = f.id WHERE s.name = ?1 LIMIT 1",
                params![name],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            );
            match result {
                Ok(row) => Ok(row),
                Err(_) => Err(format!("Symbol '{}' not found", name)),
            }
        }
    }

    fn get_direct_deps(&self, symbol_id: i64) -> Result<Vec<SymbolRef>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT s.name, f.path, s.kind, s.line \
                 FROM symbol_dependencies sd \
                 JOIN symbols s ON sd.target_symbol_id = s.id \
                 JOIN files f ON s.file_id = f.id \
                 WHERE sd.source_symbol_id = ?1",
            )
            .map_err(|e| e.to_string())?;

        let mut deps = Vec::new();
        let mut rows = stmt.query(params![symbol_id]).map_err(|e| e.to_string())?;

        while let Some(row) = rows.next().map_err(|e| e.to_string())? {
            deps.push(SymbolRef {
                name: row.get(0).map_err(|e| e.to_string())?,
                file_path: row.get(1).map_err(|e| e.to_string())?,
                kind: row.get(2).map_err(|e| e.to_string())?,
                line: row.get::<_, i64>(3).map_err(|e| e.to_string())? as usize,
            });
        }

        Ok(deps)
    }

    fn get_dependents(&self, symbol_id: i64) -> Result<Vec<SymbolRef>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT s.name, f.path, s.kind, s.line \
                 FROM symbol_dependencies sd \
                 JOIN symbols s ON sd.source_symbol_id = s.id \
                 JOIN files f ON s.file_id = f.id \
                 WHERE sd.target_symbol_id = ?1",
            )
            .map_err(|e| e.to_string())?;

        let mut deps = Vec::new();
        let mut rows = stmt.query(params![symbol_id]).map_err(|e| e.to_string())?;

        while let Some(row) = rows.next().map_err(|e| e.to_string())? {
            deps.push(SymbolRef {
                name: row.get(0).map_err(|e| e.to_string())?,
                file_path: row.get(1).map_err(|e| e.to_string())?,
                kind: row.get(2).map_err(|e| e.to_string())?,
                line: row.get::<_, i64>(3).map_err(|e| e.to_string())? as usize,
            });
        }

        Ok(deps)
    }

    fn get_transitive_impact(&self, symbol_id: i64) -> Result<Vec<FileRef>, String> {
        // Traverse reverse edges only for the requested symbol, capped at the
        // shared MAX_IMPACT_DEPTH. Persisting a full all-symbol impact closure
        // after every save made a one-file edit scale with the entire
        // workspace graph, so the traversal is on-demand.
        let mut reverse: HashMap<i64, Vec<i64>> = HashMap::new();
        let mut stmt = self
            .conn
            .prepare("SELECT source_symbol_id, target_symbol_id FROM symbol_dependencies")
            .map_err(|e| e.to_string())?;
        let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
        while let Some(row) = rows.next().map_err(|e| e.to_string())? {
            let source: i64 = row.get(0).map_err(|e| e.to_string())?;
            let target: i64 = row.get(1).map_err(|e| e.to_string())?;
            reverse.entry(target).or_default().push(source);
        }

        let mut file_depths: HashMap<String, usize> = HashMap::new();
        for (dependent, depth) in reverse_bfs(&symbol_id, MAX_IMPACT_DEPTH, |id| {
            reverse.get(id).cloned().unwrap_or_default()
        }) {
            let path = self.get_symbol_file_path(dependent)?;
            file_depths
                .entry(path)
                .and_modify(|d| *d = (*d).min(depth))
                .or_insert(depth);
        }

        let mut file_refs: Vec<FileRef> = file_depths
            .into_iter()
            .map(|(path, depth)| {
                Ok(FileRef {
                    affected_symbols: self.get_symbols_in_file(&path)?,
                    path,
                    depth,
                })
            })
            .collect::<Result<_, String>>()?;
        file_refs.sort_by(|a, b| a.depth.cmp(&b.depth).then_with(|| a.path.cmp(&b.path)));
        Ok(file_refs)
    }

    fn get_symbol_file_path(&self, symbol_id: i64) -> Result<String, String> {
        self.conn
            .query_row(
                "SELECT f.path FROM symbols s JOIN files f ON s.file_id = f.id WHERE s.id = ?1",
                params![symbol_id],
                |row| row.get(0),
            )
            .map_err(|e| e.to_string())
    }

    fn get_symbols_in_file(&self, file_path: &str) -> Result<Vec<String>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT s.name FROM symbols s JOIN files f ON s.file_id = f.id WHERE f.path = ?1",
            )
            .map_err(|e| e.to_string())?;

        let mut names = Vec::new();
        let mut rows = stmt.query(params![file_path]).map_err(|e| e.to_string())?;

        while let Some(row) = rows.next().map_err(|e| e.to_string())? {
            names.push(row.get(0).map_err(|e| e.to_string())?);
        }

        Ok(names)
    }

    fn calculate_risk_score(
        &self,
        dependent_count: usize,
        direct_deps: &[SymbolRef],
        transitive_impact: &[FileRef],
    ) -> f64 {
        let coupling_strength = (direct_deps.len() as f64 / 10.0).min(1.0);

        let max_depth = transitive_impact.iter().map(|f| f.depth).max().unwrap_or(0) as f64;

        let transitive_file_count = transitive_impact.len() as f64;

        (dependent_count as f64 * 0.3)
            + (coupling_strength * 0.3)
            + (max_depth * 0.2)
            + (transitive_file_count * 0.2)
    }
}
