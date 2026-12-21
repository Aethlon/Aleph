//! Reusable repo snapshot — built once, persisted in the unified project DB,
//! consumed by sub-agents and the context builder so the agent never needs to
//! re-explore the tree. Repo data rebuilds when stale or on explicit
//! `build_repo_snapshot`; instruction files are read again on a cache hit.

use rusqlite::params;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use tauri::AppHandle;

use crate::indexer::ignore_stack::{get_ignore_stack, IgnoreStack};

const SNAPSHOT_TTL_MS: i64 = 5 * 60 * 1000; // 5 minutes
const MAX_TREE_DEPTH: usize = 2;
const MAX_INSTRUCTION_CHARS: usize = 8 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RepoSnapshot {
    pub project_id: String,
    pub root: String,
    pub built_at: i64,
    pub file_count: usize,
    pub symbol_count: usize,
    pub tree: Vec<String>,
    pub key_files: Vec<SnapshotFile>,
    pub top_symbols: Vec<SnapshotSymbol>,
    pub instructions: Vec<SnapshotInstruction>,
    pub stack: Vec<StackDependency>,
    pub graph_summary: GraphSummary,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SnapshotFile {
    pub path: String,
    pub language: String,
    pub size_bytes: u64,
    pub symbol_count: usize,
    pub summary: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SnapshotSymbol {
    pub name: String,
    pub kind: String,
    pub file: String,
    pub line: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SnapshotInstruction {
    pub path: String,
    pub content: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StackDependency {
    pub name: String,
    pub version: Option<String>,
    pub kind: String, // npm | cargo | python
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GraphSummary {
    pub node_count: usize,
    pub edge_count: usize,
    pub groups: Vec<GroupSummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GroupSummary {
    pub label: String,
    pub member_count: usize,
}

fn project_id(dir: &str) -> String {
    crate::db::hash_path(dir)
}

fn read_truncated(path: &Path, max: usize) -> Option<String> {
    let content = fs::read_to_string(path).ok()?;
    let mut out = content;
    if out.len() > max {
        out.truncate(out.floor_char_boundary(max));
        out.push_str("\n...[truncated]...");
    }
    Some(out)
}

fn collect_instructions(dir: &str) -> Vec<SnapshotInstruction> {
    let mut out = Vec::new();
    let root = PathBuf::from(dir);

    // Project governance docs (.agents/*)
    for name in ["AGENTS.md", "DESIGN_SYSTEM.md", "PRODUCT_SPEC.md"] {
        let path = root.join(".agents").join(name);
        if let Some(content) = read_truncated(&path, MAX_INSTRUCTION_CHARS) {
            out.push(SnapshotInstruction {
                path: path.to_string_lossy().to_string(),
                content,
            });
        }
    }

    // AGENTS.md walk-up (cwd → git root, max 6 levels)
    let mut cur = Some(root.clone());
    let mut depth = 0;
    while let Some(p) = cur {
        let candidate = p.join("AGENTS.md");
        if candidate.exists() && !out.iter().any(|i| i.path == candidate.to_string_lossy()) {
            if let Some(content) = read_truncated(&candidate, MAX_INSTRUCTION_CHARS) {
                out.push(SnapshotInstruction {
                    path: candidate.to_string_lossy().to_string(),
                    content,
                });
            }
        }
        if p.join(".git").exists() {
            break;
        }
        depth += 1;
        if depth > 6 {
            break;
        }
        cur = p.parent().map(|x| x.to_path_buf());
    }

    // User-global instructions (~/.haru/AGENTS.md)
    if let Some(home) = dirs::home_dir() {
        let path = home.join(".haru").join("AGENTS.md");
        if path.exists() {
            if let Some(content) = read_truncated(&path, MAX_INSTRUCTION_CHARS) {
                out.push(SnapshotInstruction {
                    path: path.to_string_lossy().to_string(),
                    content,
                });
            }
        }
    }

    out
}

fn collect_tree(dir: &str) -> Vec<String> {
    let ignore = get_ignore_stack(dir);
    let mut entries = Vec::new();
    let root = PathBuf::from(dir);
    let mut stack = vec![(root.clone(), 0usize)];
    while let Some((cur, depth)) = stack.pop() {
        if depth > MAX_TREE_DEPTH {
            continue;
        }
        let Ok(read) = fs::read_dir(&cur) else {
            continue;
        };
        let mut children: Vec<PathBuf> = read
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| !is_ignored_dir(p, Some(&ignore)))
            .collect();
        children.sort();
        for child in children {
            let rel = child
                .strip_prefix(&root)
                .unwrap_or(&child)
                .to_string_lossy()
                .replace('\\', "/");
            if child.is_dir() {
                entries.push(format!("{}/", rel));
                stack.push((child, depth + 1));
            } else {
                entries.push(rel);
            }
        }
    }
    entries.sort();
    entries
}

fn is_ignored_dir(path: &Path, ignore: Option<&IgnoreStack>) -> bool {
    if let Some(stack) = ignore {
        if stack.is_ignored_typed(path, path.is_dir()) {
            return true;
        }
    }
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    name.starts_with('.')
        || matches!(
            name.as_str(),
            "node_modules" | "target" | "dist" | "build" | ".venv" | "venv" | "__pycache__"
        )
}

fn collect_stack(dir: &str) -> Vec<StackDependency> {
    let mut out = Vec::new();
    let root = PathBuf::from(dir);

    // package.json (npm / web)
    let pkg_path = root.join("package.json");
    if let Ok(text) = fs::read_to_string(&pkg_path) {
        if let Ok(pkg) = serde_json::from_str::<serde_json::Value>(&text) {
            for section in ["dependencies", "devDependencies", "peerDependencies"] {
                if let Some(deps) = pkg.get(section).and_then(|d| d.as_object()) {
                    for (name, ver) in deps {
                        out.push(StackDependency {
                            name: name.clone(),
                            version: ver.as_str().map(|v| v.to_string()),
                            kind: "npm".into(),
                        });
                    }
                }
            }
        }
    }

    // Cargo.toml
    let cargo_path = root.join("Cargo.toml");
    if let Ok(text) = fs::read_to_string(&cargo_path) {
        let mut in_deps = false;
        for line in text.lines() {
            let line = line.trim();
            if line.starts_with('[') {
                in_deps = line.starts_with("[dependencies")
                    || line.starts_with("[dev-dependencies")
                    || line.starts_with("[workspace.dependencies");
                continue;
            }
            if !in_deps || line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some((name, rest)) = line.split_once('=') {
                let name = name.trim();
                let version = rest
                    .split(',')
                    .next()
                    .map(|v| v.trim().trim_matches('"').to_string());
                out.push(StackDependency {
                    name: name.to_string(),
                    version,
                    kind: "cargo".into(),
                });
            }
        }
    }

    // requirements.txt
    let req_path = root.join("requirements.txt");
    if let Ok(text) = fs::read_to_string(&req_path) {
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let (name, version) = match line.split_once("==") {
                Some((n, v)) => (n.trim(), Some(v.trim().to_string())),
                None => (line, None),
            };
            out.push(StackDependency {
                name: name.to_string(),
                version,
                kind: "python".into(),
            });
        }
    }

    out.sort_by(|a, b| a.name.cmp(&b.name));
    out.dedup_by(|a, b| a.name == b.name && a.kind == b.kind);
    out.truncate(120);
    out
}

fn collect_graph_summary(app_handle: &AppHandle, dir: &str) -> GraphSummary {
    // `futures::executor::block_on` (not tokio's) so this is safe from both
    // sync threads and inside the tokio runtime (memory workers, harness).
    match futures::executor::block_on(crate::memory::graph_engine::get_memory_graph(
        app_handle.clone(),
        dir.to_string(),
        None,
        Some(2),
        Some("summary".into()),
        Some("directory".into()),
    )) {
        Ok(graph) => GraphSummary {
            node_count: graph.nodes.len(),
            edge_count: graph.edges.len(),
            groups: graph
                .groups
                .into_iter()
                .map(|g| GroupSummary {
                    label: g.label,
                    member_count: g.member_ids.len(),
                })
                .collect(),
        },
        Err(_) => GraphSummary {
            node_count: 0,
            edge_count: 0,
            groups: Vec::new(),
        },
    }
}

pub fn build_repo_snapshot(app_handle: &AppHandle, dir: &str) -> Result<RepoSnapshot, String> {
    let idx_conn = crate::indexer::db::get_db_connection(app_handle, dir)?;

    let file_count: i64 = idx_conn
        .query_row("SELECT COUNT(*) FROM files", [], |r| r.get(0))
        .unwrap_or(0);
    let symbol_count: i64 = idx_conn
        .query_row("SELECT COUNT(*) FROM symbols", [], |r| r.get(0))
        .unwrap_or(0);

    // Key files: largest with summaries, plus symbol-dense files.
    let mut key_files: Vec<SnapshotFile> = Vec::new();
    let mut stmt = idx_conn
        .prepare(
            "SELECT f.path, f.language, f.size,
                    (SELECT COUNT(*) FROM symbols s WHERE s.file_id = f.id) AS sym_count,
                    su.content
             FROM files f LEFT JOIN summaries su ON su.file_id = f.id
             ORDER BY f.size DESC LIMIT 40",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, u64>(2)?,
                row.get::<_, usize>(3)?,
                row.get::<_, Option<String>>(4)?,
            ))
        })
        .map_err(|e| e.to_string())?;
    for row in rows {
        let (path, language, size, sym_count, summary) = row.map_err(|e| e.to_string())?;
        let summary = summary
            .map(|s| {
                if s.len() > 600 {
                    format!("{}...[truncated]", &s[..600])
                } else {
                    s
                }
            })
            .filter(|s| !s.trim().is_empty());
        key_files.push(SnapshotFile {
            path,
            language,
            size_bytes: size,
            symbol_count: sym_count,
            summary,
        });
    }
    key_files.sort_by_key(|f| std::cmp::Reverse(f.symbol_count));
    key_files.truncate(25);

    // Top symbols by importance.
    let mut top_symbols: Vec<SnapshotSymbol> = Vec::new();
    if let Ok(mut stmt) = idx_conn.prepare(
        "SELECT s.name, s.kind, f.path, s.line
         FROM symbols s JOIN files f ON s.file_id = f.id
         ORDER BY s.importance_score DESC LIMIT 60",
    ) {
        let rows = stmt
            .query_map([], |row| {
                Ok(SnapshotSymbol {
                    name: row.get(0)?,
                    kind: row.get(1)?,
                    file: row.get(2)?,
                    line: row.get(3)?,
                })
            })
            .map_err(|e| e.to_string())?;
        for row in rows.flatten() {
            top_symbols.push(row);
        }
    }

    let snapshot = RepoSnapshot {
        project_id: project_id(dir),
        root: dir.to_string(),
        built_at: chrono::Utc::now().timestamp_millis(),
        file_count: file_count as usize,
        symbol_count: symbol_count as usize,
        tree: collect_tree(dir),
        key_files,
        top_symbols,
        instructions: collect_instructions(dir),
        stack: collect_stack(dir),
        graph_summary: collect_graph_summary(app_handle, dir),
    };

    persist_snapshot(app_handle, dir, &snapshot)?;
    Ok(snapshot)
}

fn persist_snapshot(
    app_handle: &AppHandle,
    dir: &str,
    snapshot: &RepoSnapshot,
) -> Result<(), String> {
    let conn = crate::db::get_db_connection(app_handle, dir)?;
    let payload = serde_json::to_string(snapshot).map_err(|e| e.to_string())?;
    conn.execute(
        "INSERT INTO repo_snapshots (project_id, built_at, file_count, symbol_count, payload_json)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(project_id) DO UPDATE SET
            built_at = excluded.built_at,
            file_count = excluded.file_count,
            symbol_count = excluded.symbol_count,
            payload_json = excluded.payload_json",
        params![
            snapshot.project_id,
            snapshot.built_at,
            snapshot.file_count as i64,
            snapshot.symbol_count as i64,
            payload
        ],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// Read the persisted snapshot, if present.
pub fn get_repo_snapshot(
    app_handle: &AppHandle,
    dir: &str,
) -> Result<Option<RepoSnapshot>, String> {
    let conn = crate::db::get_db_connection(app_handle, dir)?;
    let mut stmt = conn
        .prepare("SELECT built_at, payload_json FROM repo_snapshots WHERE project_id = ?1")
        .map_err(|e| e.to_string())?;
    let mut rows = stmt
        .query_map(params![project_id(dir)], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(|e| e.to_string())?;
    if let Some(row) = rows.next() {
        let (_built_at, payload) = row.map_err(|e| e.to_string())?;
        let snap: RepoSnapshot = serde_json::from_str(&payload).map_err(|e| e.to_string())?;
        Ok(Some(snap))
    } else {
        Ok(None)
    }
}

fn refresh_cached_snapshot(
    mut snapshot: RepoSnapshot,
    dir: &str,
    now: i64,
) -> Option<RepoSnapshot> {
    if now - snapshot.built_at >= SNAPSHOT_TTL_MS {
        return None;
    }
    // Guidance is live even when the more expensive repo data is still fresh.
    // Rediscover the sources so additions and removals are visible as well as edits.
    snapshot.instructions = collect_instructions(dir);
    Some(snapshot)
}

/// Cached get-or-build: keeps fresh repo data and reloads instruction files.
pub fn get_or_build_repo_snapshot(
    app_handle: &AppHandle,
    dir: &str,
) -> Result<RepoSnapshot, String> {
    if let Some(snap) = get_repo_snapshot(app_handle, dir)?.and_then(|snapshot| {
        refresh_cached_snapshot(snapshot, dir, chrono::Utc::now().timestamp_millis())
    }) {
        return Ok(snap);
    }
    build_repo_snapshot(app_handle, dir)
}

/// Drop the cached snapshot (e.g. after significant project changes).
pub fn invalidate_repo_snapshot(app_handle: &AppHandle, dir: &str) -> Result<(), String> {
    let conn = crate::db::get_db_connection(app_handle, dir)?;
    conn.execute(
        "DELETE FROM repo_snapshots WHERE project_id = ?1",
        params![project_id(dir)],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// Render the snapshot as a compact, prompt-friendly text block.
pub fn render_snapshot(snapshot: &RepoSnapshot, max_files: usize) -> String {
    let mut parts = Vec::new();
    parts.push(format!(
        "Repo: {} ({} files, {} symbols)",
        snapshot.root, snapshot.file_count, snapshot.symbol_count
    ));

    if !snapshot.tree.is_empty() {
        let shown: Vec<&str> = snapshot.tree.iter().take(200).map(|s| s.as_str()).collect();
        let tree_text = shown.join(", ");
        parts.push(format!(
            "Structure ({} entries): {}",
            shown.len(),
            tree_text
        ));
    }

    if !snapshot.stack.is_empty() {
        let deps: Vec<String> = snapshot
            .stack
            .iter()
            .map(|d| match &d.version {
                Some(v) => format!("{}{}", d.name, v),
                None => d.name.clone(),
            })
            .collect();
        parts.push(format!("Stack: {}", deps.join(", ")));
    }

    if snapshot.graph_summary.node_count > 0 {
        let groups: Vec<String> = snapshot
            .graph_summary
            .groups
            .iter()
            .map(|g| format!("{} ({} nodes)", g.label, g.member_count))
            .collect();
        parts.push(format!(
            "Knowledge graph: {} nodes, {} edges. Subsystems: {}",
            snapshot.graph_summary.node_count,
            snapshot.graph_summary.edge_count,
            groups.join(", ")
        ));
    }

    if !snapshot.key_files.is_empty() {
        let mut files_text = String::new();
        for f in snapshot.key_files.iter().take(max_files.max(1)) {
            files_text.push_str(&format!(
                "\n- {} [{}] ({} symbols)",
                f.path, f.language, f.symbol_count
            ));
            if let Some(sum) = &f.summary {
                files_text.push_str(&format!(" - {}", sum));
            }
        }
        parts.push(format!("Key files:{}", files_text));
    }

    if !snapshot.top_symbols.is_empty() {
        let syms: Vec<String> = snapshot
            .top_symbols
            .iter()
            .take(40)
            .map(|s| format!("{} ({}:{})", s.name, s.file, s.line))
            .collect();
        parts.push(format!("Top symbols: {}", syms.join(", ")));
    }

    parts.join("\n\n")
}

// ─── Tauri commands ──────────────────────────────────────────────────────────

#[tauri::command]
pub async fn build_repo_snapshot_cmd(
    app_handle: AppHandle,
    dir: String,
) -> Result<RepoSnapshot, String> {
    tauri::async_runtime::spawn_blocking(move || build_repo_snapshot(&app_handle, &dir))
        .await
        .map_err(|e| format!("build_repo_snapshot_cmd join failed: {}", e))?
}

#[tauri::command]
pub async fn get_repo_snapshot_cmd(
    app_handle: AppHandle,
    dir: String,
    rebuild_if_stale: Option<bool>,
) -> Result<RepoSnapshot, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let stale_ok = rebuild_if_stale.unwrap_or(true);
        if stale_ok {
            get_or_build_repo_snapshot(&app_handle, &dir)
        } else {
            get_repo_snapshot(&app_handle, &dir)?.ok_or_else(|| "No snapshot built yet".to_string())
        }
    })
    .await
    .map_err(|e| format!("get_repo_snapshot_cmd join failed: {}", e))?
}

#[tauri::command]
pub async fn invalidate_repo_snapshot_cmd(
    app_handle: AppHandle,
    dir: String,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || invalidate_repo_snapshot(&app_handle, &dir))
        .await
        .map_err(|e| format!("invalidate_repo_snapshot_cmd join failed: {}", e))?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_snapshot() -> RepoSnapshot {
        RepoSnapshot {
            project_id: "p1".to_string(),
            root: "C:/proj".to_string(),
            built_at: 1,
            file_count: 2,
            symbol_count: 3,
            tree: vec![
                "src/".to_string(),
                "src/main.rs".to_string(),
                "package.json".to_string(),
            ],
            key_files: vec![SnapshotFile {
                path: "src/main.rs".to_string(),
                language: "rust".to_string(),
                size_bytes: 100,
                symbol_count: 2,
                summary: Some("Main entry point".to_string()),
            }],
            top_symbols: vec![SnapshotSymbol {
                name: "main".to_string(),
                kind: "function".to_string(),
                file: "src/main.rs".to_string(),
                line: 1,
            }],
            instructions: vec![],
            stack: vec![StackDependency {
                name: "serde".to_string(),
                version: Some("1.0".to_string()),
                kind: "cargo".to_string(),
            }],
            graph_summary: GraphSummary {
                node_count: 5,
                edge_count: 4,
                groups: vec![GroupSummary {
                    label: "core".to_string(),
                    member_count: 3,
                }],
            },
        }
    }

    #[test]
    fn fresh_snapshot_reloads_instruction_edits_additions_and_removals() {
        let root = std::env::temp_dir().join(format!("haru-snapshot-{}", uuid::Uuid::new_v4()));
        let governance = root.join(".agents");
        fs::create_dir_all(&governance).unwrap();
        fs::create_dir(root.join(".git")).unwrap();
        let agents = root.join("AGENTS.md");
        let product_spec = governance.join("PRODUCT_SPEC.md");
        let design_system = governance.join("DESIGN_SYSTEM.md");
        fs::write(&agents, "Original guidance").unwrap();
        fs::write(&product_spec, "Removed guidance").unwrap();
        let dir = root.to_str().unwrap();
        let mut old = sample_snapshot();
        old.instructions = collect_instructions(dir);

        // Cut through a multibyte character at the existing byte limit.
        fs::write(
            &agents,
            format!("{}é", "a".repeat(MAX_INSTRUCTION_CHARS - 1)),
        )
        .unwrap();
        fs::remove_file(&product_spec).unwrap();
        fs::write(&design_system, "New guidance").unwrap();

        let refreshed = refresh_cached_snapshot(old.clone(), dir, old.built_at + 1).unwrap();
        assert!(
            refresh_cached_snapshot(old.clone(), dir, old.built_at + SNAPSHOT_TTL_MS).is_none()
        );
        fs::remove_dir_all(&root).unwrap();

        assert_eq!(render_snapshot(&refreshed, 10), render_snapshot(&old, 10));
        assert_eq!(refreshed.built_at, old.built_at);
        let instruction = |path: &Path| {
            refreshed
                .instructions
                .iter()
                .find(|doc| Path::new(&doc.path) == path)
                .map(|doc| doc.content.as_str())
        };
        assert_eq!(instruction(&design_system), Some("New guidance"));
        assert_eq!(instruction(&product_spec), None);
        let expected = format!(
            "{}\n...[truncated]...",
            "a".repeat(MAX_INSTRUCTION_CHARS - 1)
        );
        assert_eq!(instruction(&agents), Some(expected.as_str()));
    }

    #[test]
    fn render_snapshot_includes_all_sections() {
        let snap = sample_snapshot();
        let text = render_snapshot(&snap, 5);

        assert!(text.contains("Repo: C:/proj (2 files, 3 symbols)"));
        assert!(text.contains("Structure (3 entries)"));
        assert!(text.contains("Stack: serde1.0"));
        assert!(text.contains("Knowledge graph: 5 nodes, 4 edges. Subsystems: core (3 nodes)"));
        assert!(text.contains("src/main.rs [rust] (2 symbols) - Main entry point"));
        assert!(text.contains("Top symbols: main (src/main.rs:1)"));
    }

    #[test]
    fn render_snapshot_empty_sections_render_only_repo_line() {
        let snap = RepoSnapshot {
            project_id: "p1".to_string(),
            root: "C:/proj".to_string(),
            built_at: 1,
            file_count: 0,
            symbol_count: 0,
            tree: vec![],
            key_files: vec![],
            top_symbols: vec![],
            instructions: vec![],
            stack: vec![],
            graph_summary: GraphSummary {
                node_count: 0,
                edge_count: 0,
                groups: vec![],
            },
        };
        let text = render_snapshot(&snap, 5);

        assert!(text.contains("Repo: C:/proj (0 files, 0 symbols)"));
        assert!(!text.contains("Structure"));
        assert!(!text.contains("Stack:"));
        assert!(!text.contains("Knowledge graph:"));
        assert!(!text.contains("Key files:"));
        assert!(!text.contains("Top symbols:"));
    }

    #[test]
    fn render_snapshot_truncates_key_files_with_max_files() {
        let mut snap = sample_snapshot();
        snap.key_files.push(SnapshotFile {
            path: "src/lib.rs".to_string(),
            language: "rust".to_string(),
            size_bytes: 50,
            symbol_count: 1,
            summary: None,
        });
        let text = render_snapshot(&snap, 1);
        assert!(text.contains("src/main.rs [rust]"));
        assert!(!text.contains("src/lib.rs"));
    }
}
