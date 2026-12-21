use crate::retrieval::evidence_node::{EdgeType, EvidenceKind, EvidenceNode};
use crate::retrieval::graphs::ReferenceGraph;
use rusqlite::{params, Connection};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::retrieval::evidence_ranker::EvidenceRanker;

#[derive(Debug, Clone)]
pub struct EvidenceGraph {
    pub nodes: HashMap<String, EvidenceNode>,
    pub edges: HashMap<String, Vec<(String, EdgeType)>>,
}

impl EvidenceGraph {
    pub fn new() -> Self {
        Self {
            nodes: HashMap::new(),
            edges: HashMap::new(),
        }
    }
}

impl Default for EvidenceGraph {
    fn default() -> Self {
        Self::new()
    }
}

impl EvidenceGraph {
    pub fn add_node(&mut self, node: EvidenceNode) {
        self.nodes.insert(node.id.clone(), node);
    }

    pub fn add_edge(&mut self, from: &str, to: &str, edge_type: EdgeType) {
        if self.nodes.contains_key(from) && self.nodes.contains_key(to) {
            self.edges
                .entry(from.to_string())
                .or_default()
                .push((to.to_string(), edge_type));
        }
    }
}

pub struct EvidenceGraphBuilder {
    pub max_depth: usize,
    pub max_nodes: usize,
    pub max_expansions: usize,
}

impl EvidenceGraphBuilder {
    pub fn new(max_depth: usize, max_nodes: usize, max_expansions: usize) -> Self {
        Self {
            max_depth,
            max_nodes,
            max_expansions,
        }
    }

    pub fn build(
        &self,
        conn: &Connection,
        seed_symbols: &[String],
        seed_files: &[String],
        provenance: &str,
        ranker: &EvidenceRanker,
    ) -> Result<EvidenceGraph, String> {
        let mut graph = EvidenceGraph::new();
        let mut visited = HashSet::new();
        let mut queue = Vec::new(); // queue item: (id, depth)

        let ref_graph = ReferenceGraph::build(conn)?;

        // 1. Gather all candidate seed files and symbols
        let mut candidate_seeds = Vec::new();
        for file in seed_files {
            if let Some(node) = fetch_file_node(conn, file, provenance)? {
                candidate_seeds.push(node);
            }
        }
        for sym_name in seed_symbols {
            let syms = fetch_symbols_by_name(conn, sym_name, provenance)?;
            for node in syms {
                candidate_seeds.push(node);
            }
        }

        // 2. Rank candidate seeds before building the graph to filter out noise
        ranker.rank_nodes(&mut candidate_seeds);

        // 3. Add ranked seeds to graph and visited queue (filtering noise below 0.05 score)
        for node in candidate_seeds {
            if node.importance_score < 0.05 {
                continue;
            }
            let id = node.id.clone();
            if !visited.contains(&id) {
                if node.kind != EvidenceKind::File && node.kind != EvidenceKind::Unknown {
                    let file_node_id = format!("file:{}", node.file_path);
                    if !visited.contains(&file_node_id) {
                        if let Some(file_node) = fetch_file_node(conn, &node.file_path, provenance)?
                        {
                            graph.add_node(file_node);
                            visited.insert(file_node_id.clone());
                        }
                    }
                    graph.add_edge(&file_node_id, &id, EdgeType::Provides);
                }
                graph.add_node(node);
                visited.insert(id.clone());
                queue.push((id, 0));
            }
        }

        // 3. BFS Traversal
        let mut expansion_count = 0;

        // Use standard BFS queue style (reversing vector for FIFO)
        while !queue.is_empty() {
            if depth_or_node_limit_reached(
                &graph,
                queue.first().map(|q| q.1).unwrap_or(0),
                self.max_depth,
                self.max_nodes,
                expansion_count,
                self.max_expansions,
            ) {
                break;
            }

            let (current_id, depth) = queue.remove(0);
            expansion_count += 1;

            if current_id.starts_with("file:") {
                let file_path = current_id.trim_start_matches("file:");
                let mut stmt = conn.prepare("SELECT source FROM imports WHERE file_id = (SELECT id FROM files WHERE path = ?1)")
                    .map_err(|e| e.to_string())?;
                let mut rows = stmt.query(params![file_path]).map_err(|e| e.to_string())?;
                while let Some(row) = rows.next().map_err(|e| e.to_string())? {
                    let source: String = row.get(0).map_err(|e| e.to_string())?;
                    let resolved = resolve_import_path(file_path, &source);
                    if resolved.exists() {
                        let resolved_str = resolved.to_string_lossy().replace('\\', "/");
                        let target_node_id = format!("file:{}", resolved_str);

                        if !visited.contains(&target_node_id) && graph.nodes.len() < self.max_nodes
                        {
                            if let Some(target_node) =
                                fetch_file_node(conn, &resolved_str, provenance)?
                            {
                                graph.add_node(target_node);
                                visited.insert(target_node_id.clone());
                                queue.push((target_node_id.clone(), depth + 1));
                            }
                        }
                        graph.add_edge(&current_id, &target_node_id, EdgeType::Import);
                    }
                }
            } else if current_id.starts_with("symbol:") {
                let parts: Vec<&str> = current_id.split(':').collect();
                if parts.len() >= 3 {
                    // symbol:path:name (path could have colons on Windows, so rejoin parts[1..parts.len()-1] or get last)
                    let sym_name = parts.last().unwrap_or(&"");

                    let callees = ref_graph.find_callees(sym_name);
                    for callee_name in callees {
                        let target_symbols = fetch_symbols_by_name(conn, &callee_name, provenance)?;
                        for target_node in target_symbols {
                            if !visited.contains(&target_node.id)
                                && graph.nodes.len() < self.max_nodes
                            {
                                graph.add_node(target_node.clone());
                                visited.insert(target_node.id.clone());
                                queue.push((target_node.id.clone(), depth + 1));
                            }
                            graph.add_edge(&current_id, &target_node.id, EdgeType::Call);
                        }
                    }

                    let callers = ref_graph.find_callers(sym_name);
                    for caller_name in callers {
                        let target_symbols = fetch_symbols_by_name(conn, &caller_name, provenance)?;
                        for target_node in target_symbols {
                            if !visited.contains(&target_node.id)
                                && graph.nodes.len() < self.max_nodes
                            {
                                graph.add_node(target_node.clone());
                                visited.insert(target_node.id.clone());
                                queue.push((target_node.id.clone(), depth + 1));
                            }
                            graph.add_edge(&target_node.id, &current_id, EdgeType::Call);
                        }
                    }
                }
            }
        }

        Ok(graph)
    }
}

fn depth_or_node_limit_reached(
    graph: &EvidenceGraph,
    current_depth: usize,
    max_depth: usize,
    max_nodes: usize,
    exp_count: usize,
    max_exp: usize,
) -> bool {
    current_depth >= max_depth || graph.nodes.len() >= max_nodes || exp_count >= max_exp
}

pub fn fetch_file_node(
    conn: &Connection,
    path: &str,
    provenance: &str,
) -> Result<Option<EvidenceNode>, String> {
    let mut stmt = conn
        .prepare("SELECT id, size, modified, language FROM files WHERE path = ?1")
        .map_err(|e| e.to_string())?;
    let mut rows = stmt.query(params![path]).map_err(|e| e.to_string())?;

    if let Some(row) = rows.next().map_err(|e| e.to_string())? {
        let file_id: i64 = row.get(0).map_err(|e| e.to_string())?;
        let _size: i64 = row.get(1).map_err(|e| e.to_string())?;
        let mut sum_stmt = conn
            .prepare("SELECT content FROM summaries WHERE file_id = ?1")
            .map_err(|e| e.to_string())?;
        let summary: Option<String> = sum_stmt.query_row(params![file_id], |r| r.get(0)).ok();

        let filename = Path::new(path)
            .file_name()
            .map(|f| f.to_string_lossy().to_string())
            .unwrap_or_default();

        Ok(Some(EvidenceNode {
            id: format!("file:{}", path),
            name: filename,
            kind: EvidenceKind::File,
            file_path: path.to_string(),
            line_start: 1,
            line_end: 1,
            col_start: 1,
            col_end: 1,
            importance_score: 0.1,
            content: summary,
            provenance: provenance.to_string(),
        }))
    } else {
        Ok(None)
    }
}

pub fn fetch_symbols_by_name(
    conn: &Connection,
    name: &str,
    provenance: &str,
) -> Result<Vec<EvidenceNode>, String> {
    let mut stmt = conn.prepare(
        "SELECT s.id, s.name, s.kind, s.line, s.col, s.end_line, s.end_col, s.ast_kind, s.importance_score, f.path 
         FROM symbols s JOIN files f ON s.file_id = f.id WHERE s.name = ?1"
    ).map_err(|e| e.to_string())?;

    let mut rows = stmt.query(params![name]).map_err(|e| e.to_string())?;
    let mut results = Vec::new();
    while let Some(row) = rows.next().map_err(|e| e.to_string())? {
        let name: String = row.get(1).map_err(|e| e.to_string())?;
        let kind_str: String = row.get(2).map_err(|e| e.to_string())?;
        let line_start: i64 = row.get(3).map_err(|e| e.to_string())?;
        let col_start: i64 = row.get(4).map_err(|e| e.to_string())?;
        let line_end: i64 = row.get(5).map_err(|e| e.to_string())?;
        let col_end: i64 = row.get(6).map_err(|e| e.to_string())?;
        let _ast_kind_str: String = row.get(7).map_err(|e| e.to_string())?;
        let importance_score: f64 = row.get(8).map_err(|e| e.to_string())?;
        let file_path: String = row.get(9).map_err(|e| e.to_string())?;

        let content = if line_start > 0 && line_end >= line_start {
            read_code_range(&file_path, line_start as usize, line_end as usize)
        } else {
            None
        };

        results.push(EvidenceNode {
            id: format!("symbol:{}:{}", file_path, name),
            name,
            kind: EvidenceKind::from_string(&kind_str),
            file_path,
            line_start: line_start as usize,
            line_end: line_end as usize,
            col_start: col_start as usize,
            col_end: col_end as usize,
            importance_score: importance_score as f32,
            content,
            provenance: provenance.to_string(),
        });
    }

    Ok(results)
}

fn read_code_range(file_path: &str, line_start: usize, line_end: usize) -> Option<String> {
    if let Ok(content) = std::fs::read_to_string(file_path) {
        let lines: Vec<&str> = content.lines().collect();
        if line_start <= lines.len() {
            let end = line_end.min(lines.len());
            let slice = &lines[line_start - 1..end];
            return Some(slice.join("\n"));
        }
    }
    None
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

pub fn query_files_by_name(conn: &Connection, term: &str) -> Result<Vec<String>, String> {
    let mut stmt = conn
        .prepare("SELECT path FROM files WHERE lower(path) LIKE ?1")
        .map_err(|e| e.to_string())?;
    let like_query = format!("%{}%", term.to_lowercase());
    let mut rows = stmt.query(params![like_query]).map_err(|e| e.to_string())?;
    let mut paths = Vec::new();
    while let Some(row) = rows.next().map_err(|e| e.to_string())? {
        let path: String = row.get(0).map_err(|e| e.to_string())?;
        paths.push(path);
    }
    Ok(paths)
}
