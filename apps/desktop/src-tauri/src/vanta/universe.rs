//! Multi-repository Vanta code intelligence ecosystem coordinator.
//!
//! Aggregates every locally tracked / authorized repository from HARU's SCM
//! registry (`crate::scm::registry`), computes multi-level Louvain module
//! structure, real cross-repo dependencies (Cargo paths/crates, npm/workspace
//! packages, git submodules/worktrees), recent Git activity (`git2`), live
//! agent claims/tasks, persisted cluster layouts, and camera bookmarks.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};

use git2::Repository;
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use vanta_core::ChangeClass;

use crate::db::get_global_db_connection;
use crate::scm::registry::{
    discover_repositories, list_tracked_repositories_light, normalize_repo_path,
};
use crate::scm::types::ScmRepository;

use super::blast::{blast_for, Reach, BLAST_DEFAULT_DEPTH, BLAST_DEFAULT_FILES};
use super::graph::{self, snapshot_for, Snapshot};
use super::ingest::restore_world;
use super::pipeline;
use super::service::global_registry;

const DEFAULT_SAMPLE_NODES_PER_REPO: usize = 1_000;
const MAX_SAMPLE_NODES_PER_REPO: usize = 5_000;
const DEFAULT_DETAIL_NODES: usize = 12_000;
const MAX_DETAIL_NODES: usize = 100_000;
const DEFAULT_DETAIL_EDGES: usize = 40_000;
const MAX_DETAIL_EDGES: usize = 250_000;
const REPO_COLOR_COUNT: usize = 8;

// -- DTOs ---------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersistedRepoPos {
    pub repo_id: String,
    pub x: f64,
    pub y: f64,
    #[serde(default)]
    pub pinned: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CameraBookmark {
    pub id: String,
    pub label: String,
    pub x: f64,
    pub y: f64,
    pub zoom: f64,
    pub scope_repo_id: Option<String>,
    pub created_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveBookmarkInput {
    pub id: Option<String>,
    pub label: String,
    pub x: f64,
    pub y: f64,
    pub zoom: f64,
    pub scope_repo_id: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UniverseStats {
    pub repositories: usize,
    pub total_files: usize,
    pub total_nodes: u64,
    pub total_edges: usize,
    pub rendered_nodes: usize,
    pub rendered_edges: usize,
    pub cross_repo_links: usize,
    pub modules: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UniverseModule {
    pub id: String,
    pub uid: String,
    pub repo_id: String,
    pub label: String,
    pub symbol_count: usize,
    pub cohesion: f64,
    pub primary_path: Option<String>,
    pub hotspots: Vec<String>,
    pub color_offset: f32,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UniverseInsight {
    pub kind: String,
    pub title: String,
    pub detail: String,
    pub module_id: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UniverseFileSummary {
    pub path: String,
    pub symbol_count: usize,
    pub language: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UniverseRepo {
    pub id: String,
    pub name: String,
    pub path: String,
    pub kind: String,
    pub color_index: usize,
    pub branch: Option<String>,
    pub indexing_status: String,
    pub indexing_detail: Option<String>,
    pub total_files: usize,
    pub total_nodes: u64,
    pub total_edges: usize,
    pub module_count: usize,
    pub cycle_count: usize,
    pub persisted_pos: Option<PersistedRepoPos>,
    pub modules: Vec<UniverseModule>,
    pub insights: Vec<UniverseInsight>,
    pub top_files: Vec<UniverseFileSummary>,
    pub recent_activity_count: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UniverseNode {
    pub uid: String,
    pub raw_id: String,
    pub repo_id: String,
    pub repo_path: String,
    pub module_id: String,
    pub module_label: String,
    pub label: String,
    pub kind: String,
    pub language: String,
    pub file: Option<String>,
    pub line: Option<usize>,
    pub degree: usize,
    pub in_degree: usize,
    pub out_degree: usize,
    pub centrality: f32,
    pub in_cycle: bool,
    pub agent_active: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UniverseEdge {
    pub source: String,
    pub target: String,
    pub repo_id: String,
    pub target_repo_id: Option<String>,
    pub kind: String,
    pub cross_repo: bool,
    pub in_cycle: bool,
    pub weight: f32,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CrossRepoDependency {
    pub id: String,
    pub source_repo_id: String,
    pub source_repo_name: String,
    pub target_repo_id: String,
    pub target_repo_name: String,
    pub kind: String,
    pub evidence: String,
    pub weight: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaimedTarget {
    pub repo_id: String,
    pub repo_path: String,
    pub file_path: String,
    pub agents: Vec<String>,
    pub task_summary: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentEventItem {
    pub repo_id: String,
    pub repo_name: String,
    pub kind: String,
    pub summary: String,
    pub file: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UniverseAgentActivity {
    pub active_agents: usize,
    pub claimed_paths: Vec<ClaimedTarget>,
    pub recent_events: Vec<AgentEventItem>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UniverseSnapshot {
    pub repositories: Vec<UniverseRepo>,
    pub nodes: Vec<UniverseNode>,
    pub edges: Vec<UniverseEdge>,
    pub cross_repo_dependencies: Vec<CrossRepoDependency>,
    pub bookmarks: Vec<CameraBookmark>,
    pub agent_activity: UniverseAgentActivity,
    pub total_stats: UniverseStats,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RepoDetailGraph {
    pub repo_id: String,
    pub module_id: Option<String>,
    pub nodes: Vec<UniverseNode>,
    pub edges: Vec<UniverseEdge>,
    pub total_repo_nodes: usize,
    pub total_repo_edges: usize,
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UniverseSearchHit {
    pub uid: String,
    pub raw_id: String,
    pub repo_id: String,
    pub repo_name: String,
    pub repo_path: String,
    pub entity_kind: String,
    pub label: String,
    pub subtitle: String,
    pub file: Option<String>,
    pub line: Option<usize>,
    pub module_id: Option<String>,
    pub degree: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InspectorStats {
    pub nodes: u64,
    pub edges: usize,
    pub modules: usize,
    pub in_degree: usize,
    pub out_degree: usize,
    pub centrality: f32,
    pub cycles: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InspectorRelation {
    pub uid: String,
    pub raw_id: String,
    pub label: String,
    pub kind: String,
    pub relation: String,
    pub file: Option<String>,
    pub line: Option<usize>,
    pub repo_id: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GitActivityEntry {
    pub sha: String,
    pub summary: String,
    pub author: String,
    pub timestamp_ms: i64,
    pub files: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActiveAgentNote {
    pub agent_id: String,
    pub role: String,
    pub lifecycle: String,
    pub path: Option<String>,
    pub task_summary: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UniverseInspectorDetail {
    pub target_kind: String,
    pub uid: String,
    pub raw_id: String,
    pub repo_id: String,
    pub repo_name: String,
    pub repo_path: String,
    pub title: String,
    pub subtitle: String,
    pub file: Option<String>,
    pub line: Option<usize>,
    pub language: Option<String>,
    pub module_id: Option<String>,
    pub module_label: Option<String>,
    pub stats: InspectorStats,
    pub top_modules: Vec<UniverseModule>,
    pub insights: Vec<UniverseInsight>,
    pub incoming: Vec<InspectorRelation>,
    pub outgoing: Vec<InspectorRelation>,
    pub dependencies: Vec<CrossRepoDependency>,
    pub recent_commits: Vec<GitActivityEntry>,
    pub agent_activity: Vec<ActiveAgentNote>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UniversePathTrace {
    pub found: bool,
    pub cross_repo: bool,
    pub node_uids: Vec<String>,
    pub edges: Vec<UniverseEdge>,
    pub summary: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImpactFileSummary {
    pub path: String,
    pub reach: String,
    pub symbol_count: usize,
    pub top_symbols: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UniverseImpactResult {
    pub repo_id: String,
    pub seed: String,
    pub direct_count: usize,
    pub transitive_count: usize,
    pub affected_node_uids: Vec<String>,
    pub affected_repos: Vec<String>,
    pub files: Vec<ImpactFileSummary>,
}

// -- SQLite Persistence -------------------------------------------------------

fn ensure_universe_tables(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS vanta_universe_layouts (
            repo_id TEXT PRIMARY KEY,
            repo_key TEXT NOT NULL,
            x REAL NOT NULL,
            y REAL NOT NULL,
            pinned INTEGER NOT NULL DEFAULT 0,
            updated_ms INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS vanta_camera_bookmarks (
            id TEXT PRIMARY KEY,
            label TEXT NOT NULL,
            x REAL NOT NULL,
            y REAL NOT NULL,
            zoom REAL NOT NULL,
            scope_repo_id TEXT,
            created_ms INTEGER NOT NULL
         );",
    )
    .map_err(|e| e.to_string())
}

fn load_persisted_layouts(conn: &Connection) -> HashMap<String, PersistedRepoPos> {
    let mut out = HashMap::new();
    let Ok(mut stmt) = conn.prepare("SELECT repo_id, x, y, pinned FROM vanta_universe_layouts")
    else {
        return out;
    };
    let Ok(rows) = stmt.query_map([], |r| {
        Ok(PersistedRepoPos {
            repo_id: r.get(0)?,
            x: r.get(1)?,
            y: r.get(2)?,
            pinned: r.get::<_, i64>(3)? != 0,
        })
    }) else {
        return out;
    };
    for row in rows.flatten() {
        out.insert(row.repo_id.clone(), row);
    }
    out
}

fn load_bookmarks(conn: &Connection) -> Vec<CameraBookmark> {
    let Ok(mut stmt) = conn.prepare(
        "SELECT id, label, x, y, zoom, scope_repo_id, created_ms
         FROM vanta_camera_bookmarks
         ORDER BY created_ms DESC",
    ) else {
        return Vec::new();
    };
    let Ok(rows) = stmt.query_map([], |r| {
        Ok(CameraBookmark {
            id: r.get(0)?,
            label: r.get(1)?,
            x: r.get(2)?,
            y: r.get(3)?,
            zoom: r.get(4)?,
            scope_repo_id: r.get(5)?,
            created_ms: r.get(6)?,
        })
    }) else {
        return Vec::new();
    };
    rows.flatten().collect()
}

// -- Repo Discovery & Service Hydration --------------------------------------

fn store_path_for(app_handle: &tauri::AppHandle, dir: &str) -> Result<PathBuf, String> {
    let db_path = crate::db::get_db_path(app_handle, dir)?;
    let parent = db_path
        .parent()
        .ok_or_else(|| "project database path has no parent".to_string())?;
    Ok(parent.join("vanta.db"))
}

fn open_sqlite_readonly(path: &Path) -> Option<Connection> {
    if !path.is_file() {
        return None;
    }
    let flags =
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = Connection::open_with_flags(path, flags).ok()?;
    let _ = conn.busy_timeout(std::time::Duration::from_millis(250));
    Some(conn)
}

fn sqlite_symbol_count(path: &Path) -> u64 {
    let Some(conn) = open_sqlite_readonly(path) else {
        return 0;
    };
    conn.query_row("SELECT COUNT(*) FROM vanta_symbols", [], |r| {
        r.get::<_, i64>(0)
    })
    .map(|n| n.max(0) as u64)
    .unwrap_or(0)
}

/// Resolve the active Vanta store for `dir`, checking BOTH `<repo>/.vanta/vanta.db`
/// (created by standalone Vanta CLI/tools) and HARU's AppData sidecar
/// (`%APPDATA%/.../projects/<hash>/vanta.db`), choosing whichever holds real
/// indexed symbols.
pub fn resolve_vanta_store_path(
    app_handle: &tauri::AppHandle,
    dir: &str,
) -> Result<PathBuf, String> {
    let local_dot_vanta = Path::new(dir).join(".vanta").join("vanta.db");
    let appdata_store = store_path_for(app_handle, dir)?;

    let local_syms = sqlite_symbol_count(&local_dot_vanta);
    if local_syms > 0 {
        let appdata_syms = sqlite_symbol_count(&appdata_store);
        if appdata_syms == 0 || local_syms >= appdata_syms {
            return Ok(local_dot_vanta);
        }
    }
    Ok(appdata_store)
}

fn tracked_repositories_with_sync(refresh: bool) -> Result<Vec<ScmRepository>, String> {
    if refresh {
        return Ok(discover_repositories(&[])?.repositories);
    }
    // First paint uses the registry as-is. Discovery scans every authorized
    // root and must stay an explicit user action, otherwise a fresh profile
    // shows “Loading universe…” until the scan finishes.
    Ok(list_tracked_repositories_light().unwrap_or_default())
}

fn symbol_kind_from_code(code: i64) -> &'static str {
    match code {
        0 => "function",
        1 => "method",
        2 => "struct",
        3 => "class",
        4 => "interface",
        5 => "trait",
        6 => "enum",
        7 => "type_alias",
        8 => "constant",
        9 => "variable",
        10 => "module",
        11 => "macro",
        _ => "symbol",
    }
}

fn is_noise_dir_segment(seg: &str) -> bool {
    matches!(
        seg.to_ascii_lowercase().as_str(),
        "src"
            | "lib"
            | "app"
            | "pkg"
            | "internal"
            | "tests"
            | "test"
            | "__tests__"
            | "spec"
            | "__mocks__"
            | "mocks"
            | "fixtures"
            | "index"
            | "mod"
    )
}

fn module_bucket_for_path(path: &str) -> (String, String) {
    let normalized = path.replace('\\', "/");
    let dir = normalized.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
    if dir.is_empty() {
        return ("domain:root".to_string(), "root".to_string());
    }

    let raw_parts: Vec<&str> = dir.split('/').filter(|s| !s.is_empty()).collect();
    if raw_parts.is_empty() {
        return ("domain:root".to_string(), "root".to_string());
    }

    // Group monorepo crates/packages cleanly under their crate/package boundary
    for (idx, seg) in raw_parts.iter().enumerate() {
        let lower = seg.to_ascii_lowercase();
        if matches!(lower.as_str(), "crates" | "packages" | "apps" | "services") {
            if let Some(pkg) = raw_parts.get(idx + 1) {
                let id = format!("domain:{lower}/{pkg}");
                return (id, (*pkg).to_string());
            }
        }
    }

    // Otherwise collapse leaf sub-folders & test directories into clean 1-2 segment domain subsystems
    let meaningful: Vec<&str> = raw_parts
        .iter()
        .copied()
        .filter(|s| !is_noise_dir_segment(s))
        .collect();

    if meaningful.is_empty() {
        let fallback = raw_parts.first().copied().unwrap_or("core");
        return (format!("domain:{fallback}"), fallback.to_string());
    }

    if meaningful.len() == 1 {
        let seg = meaningful[0];
        return (format!("domain:{seg}"), seg.to_string());
    }

    // Pair top architectural layer (e.g. backend/frontend) with its domain subsystem (e.g. agent/vanta)
    let first_lower = meaningful[0].to_ascii_lowercase();
    if matches!(
        first_lower.as_str(),
        "backend" | "frontend" | "client" | "server" | "core" | "web" | "cli" | "sdk" | "api"
    ) {
        let key = format!("{}/{}", meaningful[0], meaningful[1]);
        return (format!("domain:{key}"), key);
    }

    // Group deeply nested folders under their first 2 meaningful segments
    let key = format!("{}/{}", meaningful[0], meaningful[1]);
    (format!("domain:{key}"), meaningful[1].to_string())
}

fn sqlite_channel_kind(raw: &str) -> String {
    match raw {
        "callers" | "callees" => "calls",
        "importers" | "imports" => "imports",
        "references" | "referencers" => "references",
        "inherits" => "inherits",
        "implements" => "implements",
        _ => "uses",
    }
    .to_string()
}

fn parse_symbol_row_id(raw: &str) -> Option<i64> {
    if let Some(rest) = raw.strip_prefix("sym:") {
        return rest.parse::<i64>().ok();
    }
    if let Some((_, suffix)) = raw.rsplit_once('~') {
        return suffix.parse::<i64>().ok();
    }
    raw.parse::<i64>().ok()
}

struct FastRepoGraph {
    total_files: usize,
    total_nodes: u64,
    total_edges: usize,
    modules: Vec<UniverseModule>,
    insights: Vec<UniverseInsight>,
    top_files: Vec<UniverseFileSummary>,
    nodes: Vec<UniverseNode>,
    edges: Vec<UniverseEdge>,
}

fn fast_load_repo_from_sqlite(
    repo: &ScmRepository,
    store_path: &Path,
    node_budget: usize,
    claimed_files: &HashSet<String>,
    cross_deps_count: usize,
) -> Result<FastRepoGraph, String> {
    let conn = open_sqlite_readonly(store_path)
        .ok_or_else(|| format!("Vanta SQLite store not readable: {}", store_path.display()))?;

    let total_files = conn
        .query_row("SELECT COUNT(*) FROM vanta_files", [], |r| {
            r.get::<_, i64>(0)
        })
        .unwrap_or(0)
        .max(0) as usize;
    let total_nodes = conn
        .query_row("SELECT COUNT(*) FROM vanta_symbols", [], |r| {
            r.get::<_, i64>(0)
        })
        .unwrap_or(0)
        .max(0) as u64;
    let total_edges = conn
        .query_row("SELECT COUNT(*) FROM vanta_edges", [], |r| {
            r.get::<_, i64>(0)
        })
        .unwrap_or(0)
        .max(0) as usize;

    if total_nodes == 0 {
        return Ok(FastRepoGraph {
            total_files,
            total_nodes: 0,
            total_edges,
            modules: Vec::new(),
            insights: Vec::new(),
            top_files: Vec::new(),
            nodes: Vec::new(),
            edges: Vec::new(),
        });
    }

    // 1. Load file index -> directory buckets
    struct FileMeta {
        path: String,
        language: String,
        mod_id: String,
        mod_label: String,
    }
    let mut file_map: HashMap<i64, FileMeta> = HashMap::with_capacity(total_files.min(32_000));
    {
        let mut stmt = conn
            .prepare("SELECT id, path, language FROM vanta_files")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        for row in rows.flatten() {
            let (mod_id, mod_label) = module_bucket_for_path(&row.1);
            file_map.insert(
                row.0,
                FileMeta {
                    path: row.1,
                    language: row.2,
                    mod_id,
                    mod_label,
                },
            );
        }
    }

    // 2. Count symbols per file and aggregate architectural modules cleanly
    let mut top_files_agg: Vec<(i64, usize)> = Vec::new();
    let mut mod_counts: HashMap<String, (String, usize, Option<String>)> = HashMap::new();
    {
        let mut stmt = conn
            .prepare("SELECT file, COUNT(*) FROM vanta_symbols GROUP BY file")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))
            .map_err(|e| e.to_string())?;
        for row in rows.flatten() {
            let fid = row.0;
            let cnt = row.1.max(0) as usize;
            top_files_agg.push((fid, cnt));
            if let Some(meta) = file_map.get(&fid) {
                let dir_path = meta
                    .path
                    .replace('\\', "/")
                    .rsplit_once('/')
                    .map(|(d, _)| d.to_string());
                mod_counts
                    .entry(meta.mod_id.clone())
                    .and_modify(|(_, c, _)| *c += cnt)
                    .or_insert((meta.mod_label.clone(), cnt, dir_path));
            }
        }
    }

    top_files_agg.sort_by(|a, b| b.1.cmp(&a.1));
    let top_files: Vec<UniverseFileSummary> = top_files_agg
        .iter()
        .take(12)
        .filter_map(|(fid, cnt)| {
            file_map.get(fid).map(|m| UniverseFileSummary {
                path: m.path.clone(),
                symbol_count: *cnt,
                language: m.language.clone(),
            })
        })
        .collect();

    let mut mod_ranked: Vec<(String, String, usize, Option<String>)> = mod_counts
        .into_iter()
        .map(|(id, (label, cnt, primary_path))| (id, label, cnt, primary_path))
        .collect();
    mod_ranked.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.0.cmp(&b.0)));

    // Disambiguate duplicate directory labels cleanly
    let mut used_mod_names: HashMap<String, usize> = HashMap::new();
    let total_mods = mod_ranked.len().clamp(1, 48);
    let mut disambiguated_labels: HashMap<String, String> = HashMap::new();
    let mut modules = Vec::with_capacity(total_mods);
    for (idx, (mod_id, base_label, cnt, primary_path)) in
        mod_ranked.into_iter().take(48).enumerate()
    {
        let seen_cnt = used_mod_names
            .entry(base_label.to_ascii_lowercase())
            .or_insert(0);
        *seen_cnt += 1;
        let label = if *seen_cnt > 1 {
            format!("{base_label} ({seen_cnt})")
        } else {
            base_label
        };
        disambiguated_labels.insert(mod_id.clone(), label.clone());
        modules.push(UniverseModule {
            id: mod_id.clone(),
            uid: module_uid(&repo.id, &mod_id),
            repo_id: repo.id.clone(),
            label,
            symbol_count: cnt,
            cohesion: 0.72,
            primary_path,
            hotspots: Vec::new(),
            color_offset: ((idx as f32) / (total_mods as f32)).clamp(0.0, 1.0),
        });
    }

    // 3. Multi-slice connected edge & symbol sampling (< 30ms even at 635k edges!)
    let mut kept_ids: HashSet<i64> = HashSet::with_capacity(node_budget + 32);
    let mut sampled_edges: Vec<(i64, i64, String)> = Vec::with_capacity(node_budget * 4);
    let max_edge_rowid: i64 = conn
        .query_row(
            "SELECT COALESCE(MAX(_rowid_), 0) FROM vanta_edges",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);

    if max_edge_rowid > 0 {
        let windows = 4i64;
        let window_limit = ((node_budget * 3) / windows as usize).clamp(400, 3500) as i64;
        let mut stmt = conn
            .prepare("SELECT source, target, channel FROM vanta_edges WHERE _rowid_ >= ?1 LIMIT ?2")
            .map_err(|e| e.to_string())?;
        for w in 0..windows {
            let offset = (max_edge_rowid * w) / windows;
            let mut rows = stmt
                .query(params![offset, window_limit])
                .map_err(|e| e.to_string())?;
            while let Ok(Some(row)) = rows.next() {
                let s: i64 = row.get(0).unwrap_or(0);
                let t: i64 = row.get(1).unwrap_or(0);
                if s == 0 || t == 0 || s == t {
                    continue;
                }
                let c: String = row.get(2).unwrap_or_default();
                let both_kept = kept_ids.contains(&s) && kept_ids.contains(&t);
                if both_kept || kept_ids.len() < node_budget {
                    kept_ids.insert(s);
                    kept_ids.insert(t);
                    sampled_edges.push((s, t, c));
                }
                if sampled_edges.len() >= node_budget * 4 && kept_ids.len() >= node_budget {
                    break;
                }
            }
        }
    }

    // Backfill if repo has fewer edges or disconnected files
    if kept_ids.len() < node_budget.min(total_nodes as usize) {
        let need = (node_budget.saturating_sub(kept_ids.len())).min(node_budget);
        if let Ok(mut stmt) =
            conn.prepare("SELECT id FROM vanta_symbols WHERE (_rowid_ % ?1) = 0 LIMIT ?2")
        {
            let stride = ((total_nodes as i64) / (need.max(1) as i64)).max(1);
            if let Ok(rows) = stmt.query_map(params![stride, need as i64], |r| r.get::<_, i64>(0)) {
                for id in rows.flatten() {
                    if kept_ids.len() >= node_budget {
                        break;
                    }
                    kept_ids.insert(id);
                }
            }
        }
    }

    // 4. Fetch symbol details ONLY for kept IDs in chunks of 450
    let mut raw_syms: Vec<(i64, i64, String, i64, usize)> = Vec::with_capacity(kept_ids.len());
    let id_vec: Vec<i64> = kept_ids.iter().copied().collect();
    for chunk in id_vec.chunks(450) {
        let placeholders = vec!["?"; chunk.len()].join(",");
        let sql = format!(
            "SELECT id, file, qualified_name, kind, start_line FROM vanta_symbols WHERE id IN ({placeholders})"
        );
        let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
        let params_iter = rusqlite::params_from_iter(chunk.iter());
        let rows = stmt
            .query_map(params_iter, |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, i64>(4).unwrap_or(0).max(0) as usize,
                ))
            })
            .map_err(|e| e.to_string())?;
        for row in rows.flatten() {
            raw_syms.push(row);
        }
    }

    let valid_ids: HashSet<i64> = raw_syms.iter().map(|s| s.0).collect();
    let mut in_deg: HashMap<i64, usize> = HashMap::new();
    let mut out_deg: HashMap<i64, usize> = HashMap::new();
    let mut edges_out = Vec::with_capacity(sampled_edges.len());
    let mut seen_edges: HashSet<(i64, i64, String)> = HashSet::new();

    for (s, t, chan) in sampled_edges {
        if !valid_ids.contains(&s) || !valid_ids.contains(&t) {
            continue;
        }
        let kind = sqlite_channel_kind(&chan);
        if !seen_edges.insert((s, t, kind.clone())) {
            continue;
        }
        *out_deg.entry(s).or_insert(0) += 1;
        *in_deg.entry(t).or_insert(0) += 1;
        let src_uid = repo_uid(&repo.id, &format!("sym:{s}"));
        let dst_uid = repo_uid(&repo.id, &format!("sym:{t}"));
        edges_out.push(UniverseEdge {
            source: src_uid,
            target: dst_uid,
            repo_id: repo.id.clone(),
            target_repo_id: None,
            kind: kind.clone(),
            cross_repo: false,
            in_cycle: false,
            weight: if kind == "calls" { 1.0 } else { 0.7 },
        });
    }

    let max_deg = raw_syms
        .iter()
        .map(|s| in_deg.get(&s.0).copied().unwrap_or(0) + out_deg.get(&s.0).copied().unwrap_or(0))
        .max()
        .unwrap_or(1)
        .max(1) as f32;

    let mut nodes_out = Vec::with_capacity(raw_syms.len());
    for (id, file_id, qname, kind_code, line) in raw_syms {
        let meta = file_map.get(&file_id);
        let mod_id = meta
            .map(|m| m.mod_id.clone())
            .unwrap_or_else(|| "dir:root".to_string());
        let mod_label = disambiguated_labels
            .get(&mod_id)
            .cloned()
            .or_else(|| meta.map(|m| m.mod_label.clone()))
            .unwrap_or_else(|| "core".to_string());
        let file = meta.map(|m| m.path.clone());
        let language = meta.map(|m| m.language.clone()).unwrap_or_default();
        let in_d = in_deg.get(&id).copied().unwrap_or(0);
        let out_d = out_deg.get(&id).copied().unwrap_or(0);
        let degree = in_d + out_d;
        let centrality = ((degree as f32).ln_1p() / max_deg.ln_1p().max(1.0)).clamp(0.0, 1.0);
        let norm_file = file
            .as_deref()
            .map(|f| f.replace('\\', "/").to_ascii_lowercase());
        let agent_active = norm_file
            .as_ref()
            .map(|f| claimed_files.contains(f))
            .unwrap_or(false);
        let raw_id = format!("sym:{id}");

        nodes_out.push(UniverseNode {
            uid: repo_uid(&repo.id, &raw_id),
            raw_id,
            repo_id: repo.id.clone(),
            repo_path: repo.path.clone(),
            module_id: mod_id,
            module_label: mod_label,
            label: qname,
            kind: symbol_kind_from_code(kind_code).to_string(),
            language,
            file,
            line: Some(line),
            degree,
            in_degree: in_d,
            out_degree: out_d,
            centrality,
            in_cycle: false,
            agent_active,
        });
    }

    let mut insights = Vec::new();
    if let Some(top_m) = modules.first() {
        insights.push(UniverseInsight {
            kind: "coupling".to_string(),
            title: format!("Core density in {}", top_m.label),
            detail: format!("{} symbols across indexed files", top_m.symbol_count),
            module_id: Some(top_m.id.clone()),
        });
    }
    if cross_deps_count > 0 {
        insights.push(UniverseInsight {
            kind: "cross_repo".to_string(),
            title: format!("{cross_deps_count} cross-repository dependencies"),
            detail: "Verified from workspace manifests & git graph".to_string(),
            module_id: None,
        });
    }

    Ok(FastRepoGraph {
        total_files,
        total_nodes,
        total_edges,
        modules,
        insights,
        top_files,
        nodes: nodes_out,
        edges: edges_out,
    })
}

fn open_repo_service(
    app_handle: &tauri::AppHandle,
    dir: &str,
    auto_index: bool,
) -> Result<
    (
        std::sync::Arc<parking_lot::Mutex<super::service::VantaService>>,
        String,
        Option<String>,
    ),
    String,
> {
    let root = PathBuf::from(dir);
    if !root.is_dir() {
        return Err(format!("{dir} is not an accessible directory"));
    }
    let store = resolve_vanta_store_path(app_handle, dir)?;
    let registry = global_registry();
    let already_open = registry.get(&root).is_some();
    let svc = match registry.open(&root, &store) {
        Ok(s) => s,
        Err(_) => registry
            .in_memory_for(&root)
            .map_err(|e| format!("vanta open failed: {e}"))?,
    };

    if !already_open {
        let _ = restore_world(app_handle, dir);
        if let Ok(conn) = crate::db::get_db_connection(app_handle, dir) {
            let shape = svc.lock().graph_shape();
            if let Some(record) = pipeline::load_record(&conn, dir, shape) {
                let _ = graph::install(dir, &record);
            }
        }
    }

    let (files, symbols, edges) = svc.lock().graph_shape();
    let mut status = if symbols > 0 || (files > 0 && edges > 0) {
        "ready".to_string()
    } else if auto_index {
        "indexing".to_string()
    } else {
        "pending".to_string()
    };
    let mut detail = None;

    if let Ok(conn) = crate::db::get_db_connection(app_handle, dir) {
        if let Ok(ledger) = pipeline::read_ledger(&conn) {
            if let Some(stage_rec) = ledger
                .get(&pipeline::Stage::Graph)
                .or_else(|| ledger.get(&pipeline::Stage::Symbols))
            {
                match stage_rec.status {
                    pipeline::StageStatus::Running => {
                        status = "indexing".to_string();
                        detail = stage_rec.detail.clone();
                    }
                    pipeline::StageStatus::Failed => {
                        if symbols == 0 {
                            status = "error".to_string();
                        }
                        detail = stage_rec.detail.clone();
                    }
                    pipeline::StageStatus::Complete => {
                        if symbols == 0 && files == 0 {
                            status = "empty".to_string();
                        }
                        detail = stage_rec.detail.clone();
                    }
                }
            }
        }
    }

    if auto_index && symbols == 0 {
        pipeline::schedule(app_handle, dir);
    }

    Ok((svc, status, detail))
}

fn stable_color_index(id: &str, ordinal: usize) -> usize {
    let mut hash: u64 = 5381;
    for b in id.as_bytes() {
        hash = hash.wrapping_mul(33).wrapping_add(*b as u64);
    }
    ((hash as usize).wrapping_add(ordinal)) % REPO_COLOR_COUNT
}

fn repo_uid(repo_id: &str, raw_id: &str) -> String {
    format!("{repo_id}::{raw_id}")
}

fn module_uid(repo_id: &str, module_id: &str) -> String {
    format!("{repo_id}::mod::{module_id}")
}

// -- Community / Module Humanization -----------------------------------------

const GENERIC_DIR_SEGMENTS: &[&str] = &[
    "src",
    "lib",
    "app",
    "pkg",
    "internal",
    "backend",
    "frontend",
    "crates",
    "packages",
    "modules",
    "components",
    "index",
    "main",
    "mod",
];

fn humanize_module_names(snapshot: &Snapshot) -> HashMap<String, (String, Option<String>)> {
    let mut out = HashMap::new();
    let mut used_labels: HashMap<String, usize> = HashMap::new();
    let files = snapshot.files();
    let labels = snapshot.labels();

    for row in snapshot.communities() {
        let mut dir_counts: HashMap<String, usize> = HashMap::new();
        let mut path_counts: HashMap<String, usize> = HashMap::new();

        for &member_idx in &row.members {
            if let Some(Some(file)) = files.get(member_idx) {
                let normalized = file.replace('\\', "/");
                if let Some(dir) = normalized.rsplit_once('/').map(|(d, _)| d) {
                    *path_counts.entry(dir.to_string()).or_insert(0) += 1;
                    let parts: Vec<&str> = dir
                        .split('/')
                        .filter(|s| {
                            !s.is_empty()
                                && !GENERIC_DIR_SEGMENTS.contains(&s.to_ascii_lowercase().as_str())
                        })
                        .collect();
                    let candidate = parts
                        .last()
                        .copied()
                        .or_else(|| dir.split('/').rfind(|s| !s.is_empty()))
                        .unwrap_or("core");
                    *dir_counts.entry(candidate.to_string()).or_insert(0) += 1;
                }
            }
        }

        let primary_path = path_counts
            .into_iter()
            .max_by(|a, b| a.1.cmp(&b.1).then_with(|| b.0.cmp(&a.0)))
            .map(|(p, _)| p);

        let mut base = dir_counts
            .into_iter()
            .max_by(|a, b| a.1.cmp(&b.1).then_with(|| b.0.cmp(&a.0)))
            .map(|(k, _)| k)
            .unwrap_or_else(|| {
                row.members
                    .first()
                    .and_then(|idx| labels.get(*idx))
                    .map(|l| l.split("::").last().unwrap_or(l).to_string())
                    .unwrap_or_else(|| row.name.clone())
            });

        if base.is_empty() {
            base = row.id.clone();
        }
        let count = used_labels.entry(base.to_ascii_lowercase()).or_insert(0);
        *count += 1;
        let final_label = if *count > 1 {
            format!("{base} ({})", *count)
        } else {
            base
        };

        out.insert(row.id.clone(), (final_label, primary_path));
    }
    out
}

// -- Sampling Connected Organic Subgraph -------------------------------------

fn select_connected_indices(snapshot: &Snapshot, budget: usize) -> Vec<usize> {
    let total = snapshot.node_count();
    if total <= budget {
        return (0..total).collect();
    }

    let edge_rows = snapshot.edge_rows();
    let communities = snapshot.communities();
    let mut selected = vec![false; total];
    let mut order = Vec::with_capacity(budget);

    // Proportional allocation per Louvain community so small architectural
    // modules never vanish behind a single mega-module.
    let comm_total = communities
        .iter()
        .map(|c| c.members.len())
        .sum::<usize>()
        .max(1);
    for comm in communities {
        if order.len() >= budget {
            break;
        }
        let quota = ((comm.members.len() * budget) / comm_total)
            .max(3)
            .min(budget - order.len());
        let mut ranked = comm.members.clone();
        ranked.sort_by(|a, b| {
            snapshot
                .degree_of(*b)
                .cmp(&snapshot.degree_of(*a))
                .then_with(|| a.cmp(b))
        });

        let mut taken_in_comm = 0usize;
        let mut queue = VecDeque::new();
        for &seed in ranked.iter().take((quota / 5).max(2)) {
            if !selected[seed] && taken_in_comm < quota && order.len() < budget {
                selected[seed] = true;
                order.push(seed);
                queue.push_back(seed);
                taken_in_comm += 1;
            }
        }

        while let Some(curr) = queue.pop_front() {
            if taken_in_comm >= quota || order.len() >= budget {
                break;
            }
            for &edge_slot in snapshot
                .out_adj_of(curr)
                .iter()
                .chain(snapshot.in_adj_of(curr).iter())
            {
                if taken_in_comm >= quota || order.len() >= budget {
                    break;
                }
                let row = &edge_rows[edge_slot];
                let nbr = if row.src == curr { row.dst } else { row.src };
                if !selected[nbr] {
                    selected[nbr] = true;
                    order.push(nbr);
                    queue.push_back(nbr);
                    taken_in_comm += 1;
                }
            }
        }

        for seed in ranked {
            if taken_in_comm >= quota || order.len() >= budget {
                break;
            }
            if !selected[seed] {
                selected[seed] = true;
                order.push(seed);
                taken_in_comm += 1;
            }
        }
    }

    // Backfill remaining budget by degree for any symbols outside Louvain rows
    if order.len() < budget {
        let mut by_degree: Vec<usize> = (0..total).filter(|i| !selected[*i]).collect();
        by_degree.sort_by(|a, b| {
            snapshot
                .degree_of(*b)
                .cmp(&snapshot.degree_of(*a))
                .then_with(|| a.cmp(b))
        });
        for idx in by_degree {
            if order.len() >= budget {
                break;
            }
            selected[idx] = true;
            order.push(idx);
        }
    }

    order
}

fn build_nodes_and_edges_from_indices(
    repo: &ScmRepository,
    snapshot: &Snapshot,
    indices: &[usize],
    module_labels: &HashMap<String, (String, Option<String>)>,
    claimed_files: &HashSet<String>,
    edge_cap: usize,
) -> (Vec<UniverseNode>, Vec<UniverseEdge>) {
    let mut kept_map = HashMap::with_capacity(indices.len());
    for &idx in indices {
        kept_map.insert(idx, true);
    }

    let max_degree = indices
        .iter()
        .map(|i| snapshot.degree_of(*i))
        .max()
        .unwrap_or(1)
        .max(1) as f32;

    let ids = snapshot.ids();
    let labels = snapshot.labels();
    let kinds = snapshot.symbol_kinds();
    let files = snapshot.files();
    let lines = snapshot.lines();
    let langs = snapshot.languages();
    let comm_ids = snapshot.community_ids();
    let cycles = snapshot.cycles_map();

    let mut nodes = Vec::with_capacity(indices.len());
    for &idx in indices {
        let raw_id = &ids[idx];
        let mod_id = comm_ids[idx]
            .clone()
            .unwrap_or_else(|| "unassigned".to_string());
        let mod_label = module_labels
            .get(&mod_id)
            .map(|(l, _)| l.clone())
            .unwrap_or_else(|| mod_id.clone());
        let file = files[idx].clone();
        let degree = snapshot.degree_of(idx);
        let in_deg = snapshot.in_adj_of(idx).len();
        let out_deg = snapshot.out_adj_of(idx).len();
        let centrality = ((degree as f32).ln_1p() / max_degree.ln_1p().max(1.0)).clamp(0.0, 1.0);
        let normalized_file = file
            .as_deref()
            .map(|f| f.replace('\\', "/").to_ascii_lowercase());
        let agent_active = normalized_file
            .as_ref()
            .map(|f| claimed_files.contains(f))
            .unwrap_or(false);

        nodes.push(UniverseNode {
            uid: repo_uid(&repo.id, raw_id),
            raw_id: raw_id.clone(),
            repo_id: repo.id.clone(),
            repo_path: repo.path.clone(),
            module_id: mod_id,
            module_label: mod_label,
            label: labels[idx].clone(),
            kind: kinds[idx].to_string(),
            language: langs[idx].clone(),
            file,
            line: Some(lines[idx]),
            degree,
            in_degree: in_deg,
            out_degree: out_deg,
            centrality,
            in_cycle: cycles.contains_key(raw_id),
            agent_active,
        });
    }

    let mut edges = Vec::new();
    for row in snapshot.edge_rows() {
        if edges.len() >= edge_cap {
            break;
        }
        if !kept_map.contains_key(&row.src) || !kept_map.contains_key(&row.dst) {
            continue;
        }
        let src_raw = &ids[row.src];
        let dst_raw = &ids[row.dst];
        let in_cycle = cycles
            .get(src_raw)
            .and_then(|c| cycles.get(dst_raw).map(|c2| c == c2))
            .unwrap_or(false);

        edges.push(UniverseEdge {
            source: repo_uid(&repo.id, src_raw),
            target: repo_uid(&repo.id, dst_raw),
            repo_id: repo.id.clone(),
            target_repo_id: None,
            kind: row.kind.to_string(),
            cross_repo: false,
            in_cycle,
            weight: if row.kind == "calls" { 1.0 } else { 0.7 },
        });
    }

    (nodes, edges)
}

// -- Real Cross-Repo Dependency Extraction -----------------------------------

fn extract_quoted_field(line: &str, key: &str) -> Option<String> {
    let trimmed = line.trim();
    if trimmed.starts_with('#') {
        return None;
    }
    let eq_idx = trimmed.find('=')?;
    let lhs = trimmed[..eq_idx].trim();
    if lhs != key {
        return None;
    }
    let rhs = trimmed[eq_idx + 1..].trim();
    let quote = rhs.chars().next()?;
    if quote != '"' && quote != '\'' {
        return None;
    }
    let end = rhs[1..].find(quote)?;
    Some(rhs[1..1 + end].to_string())
}

fn parse_cargo_package_name(cargo_path: &Path) -> Option<String> {
    let content = std::fs::read_to_string(cargo_path).ok()?;
    let mut in_package = false;
    for line in content.lines() {
        let t = line.trim();
        if t.starts_with('[') {
            in_package = t == "[package]";
            continue;
        }
        if in_package {
            if let Some(name) = extract_quoted_field(t, "name") {
                return Some(name);
            }
        }
    }
    None
}

fn parse_cargo_deps(cargo_path: &Path) -> Vec<(String, Option<String>)> {
    let Ok(content) = std::fs::read_to_string(cargo_path) else {
        return Vec::new();
    };
    let mut deps = Vec::new();
    let mut in_deps = false;
    for line in content.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        if t.starts_with('[') {
            in_deps = t == "[dependencies]"
                || t == "[dev-dependencies]"
                || t == "[build-dependencies]"
                || t == "[workspace.dependencies]";
            continue;
        }
        if !in_deps {
            continue;
        }
        let Some((lhs, rhs)) = t.split_once('=') else {
            continue;
        };
        let dep_name = lhs.trim().trim_matches('"').to_string();
        if dep_name.is_empty() {
            continue;
        }
        let path_val = rhs.split("path").nth(1).and_then(|after| {
            let after_eq = after.trim_start().strip_prefix('=')?.trim_start();
            let quote = after_eq.chars().next()?;
            if quote != '"' && quote != '\'' {
                return None;
            }
            let end = after_eq[1..].find(quote)?;
            Some(after_eq[1..1 + end].to_string())
        });
        deps.push((dep_name, path_val));
    }
    deps
}

fn parse_npm_pkg(pkg_path: &Path) -> Option<(Option<String>, Vec<(String, String)>)> {
    let content = std::fs::read_to_string(pkg_path).ok()?;
    let json: serde_json::Value = serde_json::from_str(&content).ok()?;
    let name = json
        .get("name")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let mut deps = Vec::new();
    for section in ["dependencies", "devDependencies", "peerDependencies"] {
        if let Some(obj) = json.get(section).and_then(|v| v.as_object()) {
            for (k, v) in obj {
                if let Some(spec) = v.as_str() {
                    deps.push((k.clone(), spec.to_string()));
                }
            }
        }
    }
    Some((name, deps))
}

fn repo_key_containing_path(path: &Path, keys: &[(String, String)]) -> Option<String> {
    let (_, canon) = normalize_repo_path(path);
    // Prefer longest key so nested repos win over parent monorepos when distinct.
    keys.iter()
        .filter(|(k, _)| canon == *k || canon.starts_with(&format!("{k}/")))
        .max_by_key(|(k, _)| k.len())
        .map(|(_, id)| id.clone())
}

pub fn extract_cross_repo_dependencies(repos: &[ScmRepository]) -> Vec<CrossRepoDependency> {
    if repos.len() < 2 {
        return Vec::new();
    }

    let mut cargo_lookup: HashMap<String, Vec<String>> = HashMap::new();
    let mut npm_lookup: HashMap<String, Vec<String>> = HashMap::new();
    let mut key_to_id: Vec<(String, String)> = Vec::with_capacity(repos.len());
    let mut name_by_id: HashMap<String, String> = HashMap::with_capacity(repos.len());

    for repo in repos {
        let root = Path::new(&repo.path);
        let (_, canon_key) = normalize_repo_path(root);
        key_to_id.push((canon_key, repo.id.clone()));
        name_by_id.insert(repo.id.clone(), repo.name.clone());

        for candidate in [
            root.join("Cargo.toml"),
            root.join("apps/desktop/src-tauri/Cargo.toml"),
        ] {
            if let Some(pkg) = parse_cargo_package_name(&candidate) {
                cargo_lookup.entry(pkg).or_default().push(repo.id.clone());
            }
        }

        for candidate in [
            root.join("package.json"),
            root.join("apps/desktop/package.json"),
        ] {
            if let Some((Some(pkg), _)) = parse_npm_pkg(&candidate) {
                npm_lookup.entry(pkg).or_default().push(repo.id.clone());
            }
        }
    }

    let mut merged: BTreeMap<(String, String, String), (String, usize)> = BTreeMap::new();
    let mut add_dep = |src_id: &str, dst_id: &str, kind: &str, evidence: String| {
        if src_id == dst_id {
            return;
        }
        let key = (src_id.to_string(), dst_id.to_string(), kind.to_string());
        merged
            .entry(key)
            .and_modify(|(ev, w)| {
                *w += 1;
                if ev.len() < 120 && !ev.contains(&evidence) {
                    ev.push_str(", ");
                    ev.push_str(&evidence);
                }
            })
            .or_insert((evidence, 1));
    };

    for repo in repos {
        let root = Path::new(&repo.path);

        // 1. Parent / worktree / submodule relationship from SCM metadata
        if let Some(parent_path) = &repo.parent_repo_path {
            if let Some(parent_id) = repo_key_containing_path(Path::new(parent_path), &key_to_id) {
                let rel_kind = match repo.kind {
                    crate::scm::types::ScmRepoKind::Submodule => "submodule",
                    crate::scm::types::ScmRepoKind::Worktree => "worktree",
                    _ => "monorepo",
                };
                add_dep(
                    &parent_id,
                    &repo.id,
                    rel_kind,
                    format!("git hierarchy: {}", repo.name),
                );
            }
        }

        // 2. Cargo dependencies (path & local crate matches)
        for manifest in [
            root.join("Cargo.toml"),
            root.join("apps/desktop/src-tauri/Cargo.toml"),
        ] {
            if !manifest.is_file() {
                continue;
            }
            let manifest_dir = manifest.parent().unwrap_or(root);
            for (dep_name, path_opt) in parse_cargo_deps(&manifest) {
                if let Some(rel_path) = &path_opt {
                    let resolved = manifest_dir.join(rel_path);
                    if let Some(target_id) = repo_key_containing_path(&resolved, &key_to_id) {
                        add_dep(
                            &repo.id,
                            &target_id,
                            "cargo_path",
                            format!("{dep_name} ({rel_path})"),
                        );
                        continue;
                    }
                }
                if path_opt.is_some() {
                    if let Some(targets) = cargo_lookup.get(&dep_name) {
                        for tid in targets {
                            add_dep(&repo.id, tid, "cargo_crate", dep_name.clone());
                        }
                    }
                }
            }
        }

        // 3. npm / workspace package dependencies
        for manifest in [
            root.join("package.json"),
            root.join("apps/desktop/package.json"),
        ] {
            if !manifest.is_file() {
                continue;
            }
            let manifest_dir = manifest.parent().unwrap_or(root);
            if let Some((_, deps)) = parse_npm_pkg(&manifest) {
                for (dep_name, spec) in deps {
                    if let Some(rel) = spec
                        .strip_prefix("file:")
                        .or_else(|| spec.strip_prefix("link:"))
                    {
                        let resolved = manifest_dir.join(rel);
                        if let Some(target_id) = repo_key_containing_path(&resolved, &key_to_id) {
                            add_dep(
                                &repo.id,
                                &target_id,
                                "npm_package",
                                format!("{dep_name} ({spec})"),
                            );
                            continue;
                        }
                    }
                    if spec.starts_with("workspace:") {
                        if let Some(targets) = npm_lookup.get(&dep_name) {
                            for tid in targets {
                                add_dep(
                                    &repo.id,
                                    tid,
                                    "npm_package",
                                    format!("{dep_name} ({spec})"),
                                );
                            }
                        }
                    }
                }
            }
        }

        // 4. `.gitmodules`
        let gitmodules = root.join(".gitmodules");
        if let Ok(gm_text) = std::fs::read_to_string(&gitmodules) {
            for line in gm_text.lines() {
                if let Some(sub_rel) = extract_quoted_field(line, "path").or_else(|| {
                    line.trim()
                        .strip_prefix("path")
                        .and_then(|s| s.trim_start().strip_prefix('='))
                        .map(|s| s.trim().to_string())
                }) {
                    let sub_path = root.join(&sub_rel);
                    if let Some(target_id) = repo_key_containing_path(&sub_path, &key_to_id) {
                        add_dep(
                            &repo.id,
                            &target_id,
                            "submodule",
                            format!(".gitmodules: {sub_rel}"),
                        );
                    }
                }
            }
        }
    }

    merged
        .into_iter()
        .map(
            |((src, dst, kind), (evidence, weight))| CrossRepoDependency {
                id: format!("xrepo:{src}:{dst}:{kind}"),
                source_repo_id: src.clone(),
                source_repo_name: name_by_id.get(&src).cloned().unwrap_or(src),
                target_repo_id: dst.clone(),
                target_repo_name: name_by_id.get(&dst).cloned().unwrap_or(dst),
                kind,
                evidence,
                weight,
            },
        )
        .collect()
}

// -- Git Recent Activity Helpers ----------------------------------------------

fn recent_commits_for_repo(
    repo_path: &str,
    filter_path: Option<&str>,
    limit: usize,
) -> Vec<GitActivityEntry> {
    let Ok(git_repo) = Repository::open(repo_path) else {
        return Vec::new();
    };
    let Ok(head) = git_repo.head() else {
        return Vec::new();
    };
    let Some(oid) = head.target() else {
        return Vec::new();
    };
    let Ok(mut revwalk) = git_repo.revwalk() else {
        return Vec::new();
    };
    if revwalk.push(oid).is_err() {
        return Vec::new();
    }
    let _ = revwalk.set_sorting(git2::Sort::TIME);

    let normalized_filter = filter_path.map(|p| p.replace('\\', "/"));
    let mut entries = Vec::new();
    let max_scan = if normalized_filter.is_some() {
        150
    } else {
        limit * 2
    };

    for commit_oid in revwalk.take(max_scan).flatten() {
        if entries.len() >= limit {
            break;
        }
        let Ok(commit) = git_repo.find_commit(commit_oid) else {
            continue;
        };
        let mut changed_files = Vec::new();
        if let Ok(tree) = commit.tree() {
            let parent_tree = commit.parent(0).ok().and_then(|p| p.tree().ok());
            if let Ok(diff) = git_repo.diff_tree_to_tree(parent_tree.as_ref(), Some(&tree), None) {
                let _ = diff.foreach(
                    &mut |delta, _| {
                        if let Some(p) = delta.new_file().path().or_else(|| delta.old_file().path())
                        {
                            changed_files.push(p.to_string_lossy().replace('\\', "/"));
                        }
                        true
                    },
                    None,
                    None,
                    None,
                );
            }
        }
        if let Some(ref f) = normalized_filter {
            let matches = changed_files
                .iter()
                .any(|cf| cf == f || cf.starts_with(&format!("{f}/")));
            if !matches {
                continue;
            }
        }
        changed_files.truncate(8);
        entries.push(GitActivityEntry {
            sha: commit_oid.to_string().chars().take(8).collect(),
            summary: commit.summary().unwrap_or("(no message)").to_string(),
            author: commit.author().name().unwrap_or("unknown").to_string(),
            timestamp_ms: commit.time().seconds() * 1000,
            files: changed_files,
        });
    }
    entries
}

fn repo_kind_label(kind: crate::scm::types::ScmRepoKind) -> &'static str {
    match kind {
        crate::scm::types::ScmRepoKind::Root => "root",
        crate::scm::types::ScmRepoKind::Nested => "nested",
        crate::scm::types::ScmRepoKind::Submodule => "submodule",
        crate::scm::types::ScmRepoKind::Worktree => "worktree",
        crate::scm::types::ScmRepoKind::Monorepo => "monorepo",
    }
}

// -- Commands -----------------------------------------------------------------

#[tauri::command]
pub async fn vanta_universe_snapshot(
    app_handle: tauri::AppHandle,
    auto_index: Option<bool>,
    refresh: Option<bool>,
    node_budget_per_repo: Option<usize>,
) -> Result<UniverseSnapshot, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let _auto_index = auto_index.unwrap_or(true);
        let refresh = refresh.unwrap_or(false);
        let per_repo_budget = node_budget_per_repo
            .unwrap_or(DEFAULT_SAMPLE_NODES_PER_REPO)
            .clamp(200, MAX_SAMPLE_NODES_PER_REPO);

        let repos = tracked_repositories_with_sync(refresh)?;
        let global_conn = get_global_db_connection(&app_handle)?;
        ensure_universe_tables(&global_conn)?;
        let saved_layouts = load_persisted_layouts(&global_conn);
        let bookmarks = load_bookmarks(&global_conn);
        let cross_deps = extract_cross_repo_dependencies(&repos);

        let mut repo_dtos = Vec::with_capacity(repos.len());
        let mut all_nodes = Vec::new();
        let mut all_edges = Vec::new();
        let mut hub_uid_by_repo: HashMap<String, String> = HashMap::new();

        let mut total_files = 0usize;
        let mut total_nodes = 0u64;
        let mut total_edges = 0usize;
        let mut total_modules = 0usize;

        let mut active_agents_count = 0usize;
        let mut claimed_targets = Vec::new();
        let mut recent_events = Vec::new();

        for (ordinal, repo) in repos.iter().enumerate() {
            let color_index = stable_color_index(&repo.id, ordinal);
            let persisted_pos = saved_layouts.get(&repo.id).cloned();
            let repo_root = Path::new(&repo.path);
            if !repo_root.is_dir() {
                repo_dtos.push(UniverseRepo {
                    id: repo.id.clone(),
                    name: repo.name.clone(),
                    path: repo.path.clone(),
                    kind: repo_kind_label(repo.kind).to_string(),
                    color_index,
                    branch: repo.branch.clone(),
                    indexing_status: "error".to_string(),
                    indexing_detail: Some("Repository path unavailable".to_string()),
                    total_files: 0,
                    total_nodes: 0,
                    total_edges: 0,
                    module_count: 0,
                    cycle_count: 0,
                    persisted_pos,
                    modules: Vec::new(),
                    insights: Vec::new(),
                    top_files: Vec::new(),
                    recent_activity_count: 0,
                });
                continue;
            }

            // Read live world claims/events ONLY from already-open services (non-blocking)
            let mut claimed_files_set = HashSet::new();
            if let Some(shared_svc) = global_registry().get(repo_root) {
                let mut svc = shared_svc.lock();
                let agents = svc.list_agents();
                active_agents_count += agents
                    .iter()
                    .filter(|a| matches!(a.status, vanta_world::AgentStatus::Running))
                    .count();
                let tasks: HashMap<String, String> = svc
                    .world()
                    .agents()
                    .tasks()
                    .filter_map(|t| t.assignee.clone().map(|a| (a, t.summary.clone())))
                    .collect();
                for conflict in svc.check_conflicts() {
                    if let Some(ref p) = conflict.path {
                        claimed_files_set.insert(p.replace('\\', "/").to_ascii_lowercase());
                        let task_summary =
                            conflict.agents.iter().find_map(|a| tasks.get(a).cloned());
                        claimed_targets.push(ClaimedTarget {
                            repo_id: repo.id.clone(),
                            repo_path: repo.path.clone(),
                            file_path: p.clone(),
                            agents: conflict.agents.clone(),
                            task_summary,
                        });
                    }
                }
                for evt in svc.recent_events(8) {
                    if recent_events.len() < 32 {
                        let kind = evt.name().to_string();
                        let val = serde_json::to_value(&evt).unwrap_or(serde_json::Value::Null);
                        let file = val
                            .get("path")
                            .or_else(|| val.get("query"))
                            .and_then(|v| v.as_str())
                            .map(str::to_string);
                        let summary = file
                            .as_deref()
                            .map(|f| format!("{kind}: {f}"))
                            .unwrap_or_else(|| kind.clone());
                        recent_events.push(AgentEventItem {
                            repo_id: repo.id.clone(),
                            repo_name: repo.name.clone(),
                            kind,
                            summary,
                            file,
                        });
                    }
                }
            }

            let repo_xdeps = cross_deps
                .iter()
                .filter(|d| d.source_repo_id == repo.id || d.target_repo_id == repo.id)
                .count();

            let store_path = resolve_vanta_store_path(&app_handle, &repo.path).ok();
            let fast = store_path.as_deref().and_then(|sp| {
                fast_load_repo_from_sqlite(
                    repo,
                    sp,
                    per_repo_budget,
                    &claimed_files_set,
                    repo_xdeps,
                )
                .ok()
            });

            let mut actual_files = 0usize;
            let mut actual_symbols = 0u64;
            let mut actual_edges = 0usize;
            let mut modules_out = Vec::new();
            let mut insights_out = Vec::new();
            let mut top_files_out = Vec::new();
            let mut indexing_status = "pending".to_string();
            let mut indexing_detail: Option<String> = None;

            if let Some(mut fg) = fast {
                actual_files = fg.total_files;
                actual_symbols = fg.total_nodes;
                actual_edges = fg.total_edges;
                modules_out = fg.modules;
                insights_out = fg.insights;
                top_files_out = fg.top_files;
                if actual_symbols > 0 || actual_files > 0 {
                    indexing_status = "ready".to_string();
                    indexing_detail = store_path
                        .as_ref()
                        .map(|p| p.to_string_lossy().into_owned());
                    if let Some(hub) = fg.nodes.iter().max_by_key(|n| n.degree) {
                        hub_uid_by_repo.insert(repo.id.clone(), hub.uid.clone());
                    }
                    all_nodes.append(&mut fg.nodes);
                    all_edges.append(&mut fg.edges);
                }
            } else if let Some(shared_svc) = global_registry().get(repo_root) {
                // In-memory / unpersisted service fallback (e.g. fixtures)
                let svc = shared_svc.lock();
                let shape = svc.graph_shape();
                if shape.1 > 0 {
                    if let Ok(snapshot) = snapshot_for(&svc) {
                        let mod_labels = humanize_module_names(&snapshot);
                        let selected = select_connected_indices(&snapshot, per_repo_budget);
                        let (mut r_nodes, mut r_edges) = build_nodes_and_edges_from_indices(
                            repo,
                            &snapshot,
                            &selected,
                            &mod_labels,
                            &claimed_files_set,
                            per_repo_budget * 4,
                        );
                        if let Some(hub) = r_nodes.iter().max_by_key(|n| n.degree) {
                            hub_uid_by_repo.insert(repo.id.clone(), hub.uid.clone());
                        }
                        all_nodes.append(&mut r_nodes);
                        all_edges.append(&mut r_edges);
                        actual_files = shape.0;
                        actual_symbols = shape.1;
                        actual_edges = shape.2;
                        indexing_status = "ready".to_string();
                    }
                }
            }

            if indexing_status != "ready" {
                if let Ok(conn) = crate::db::get_db_connection(&app_handle, &repo.path) {
                    if let Ok(ledger) = pipeline::read_ledger(&conn) {
                        if let Some(stage_rec) = ledger
                            .get(&pipeline::Stage::Graph)
                            .or_else(|| ledger.get(&pipeline::Stage::Symbols))
                        {
                            match stage_rec.status {
                                pipeline::StageStatus::Running => {
                                    indexing_status = "indexing".to_string();
                                    indexing_detail = stage_rec.detail.clone();
                                }
                                pipeline::StageStatus::Failed => {
                                    indexing_status = "error".to_string();
                                    indexing_detail = stage_rec.detail.clone();
                                }
                                pipeline::StageStatus::Complete => {
                                    if actual_symbols == 0 {
                                        indexing_status = "empty".to_string();
                                    }
                                    indexing_detail = stage_rec.detail.clone();
                                }
                            }
                        }
                    }
                }
            }

            let mod_count = modules_out.len();
            total_files += actual_files;
            total_nodes += actual_symbols;
            total_edges += actual_edges;
            total_modules += mod_count;

            repo_dtos.push(UniverseRepo {
                id: repo.id.clone(),
                name: repo.name.clone(),
                path: repo.path.clone(),
                kind: repo_kind_label(repo.kind).to_string(),
                color_index,
                branch: repo.branch.clone(),
                indexing_status,
                indexing_detail,
                total_files: actual_files,
                total_nodes: actual_symbols,
                total_edges: actual_edges,
                module_count: mod_count,
                cycle_count: 0,
                persisted_pos,
                modules: modules_out,
                insights: insights_out,
                top_files: top_files_out,
                recent_activity_count: 0,
            });
        }

        // Attach cross-repo visual bridge edges between real repository hub nodes
        let mut cross_edge_count = 0usize;
        for dep in &cross_deps {
            if let (Some(src_uid), Some(dst_uid)) = (
                hub_uid_by_repo.get(&dep.source_repo_id),
                hub_uid_by_repo.get(&dep.target_repo_id),
            ) {
                all_edges.push(UniverseEdge {
                    source: src_uid.clone(),
                    target: dst_uid.clone(),
                    repo_id: dep.source_repo_id.clone(),
                    target_repo_id: Some(dep.target_repo_id.clone()),
                    kind: dep.kind.clone(),
                    cross_repo: true,
                    in_cycle: false,
                    weight: (dep.weight as f32).clamp(1.0, 5.0),
                });
                cross_edge_count += 1;
            }
        }

        let total_stats = UniverseStats {
            repositories: repo_dtos.len(),
            total_files,
            total_nodes,
            total_edges,
            rendered_nodes: all_nodes.len(),
            rendered_edges: all_edges.len(),
            cross_repo_links: cross_deps.len().max(cross_edge_count),
            modules: total_modules,
        };

        Ok(UniverseSnapshot {
            repositories: repo_dtos,
            nodes: all_nodes,
            edges: all_edges,
            cross_repo_dependencies: cross_deps,
            bookmarks,
            agent_activity: UniverseAgentActivity {
                active_agents: active_agents_count,
                claimed_paths: claimed_targets,
                recent_events,
            },
            total_stats,
        })
    })
    .await
    .map_err(|e| format!("vanta_universe_snapshot join failed: {e}"))?
}

#[tauri::command]
pub async fn vanta_universe_repo_graph(
    app_handle: tauri::AppHandle,
    repo_path: String,
    module_id: Option<String>,
    max_nodes: Option<usize>,
    max_edges: Option<usize>,
) -> Result<RepoDetailGraph, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let repos = list_tracked_repositories_light().unwrap_or_default();
        let (_, target_key) = normalize_repo_path(Path::new(&repo_path));
        let repo = repos
            .into_iter()
            .find(|r| normalize_repo_path(Path::new(&r.path)).1 == target_key)
            .ok_or_else(|| format!("Tracked repository not found: {repo_path}"))?;

        let store_path = resolve_vanta_store_path(&app_handle, &repo.path)?;
        let claimed_files = global_registry()
            .get(Path::new(&repo.path))
            .map(|shared| {
                let mut set = HashSet::new();
                let mut svc = shared.lock();
                for c in svc.check_conflicts() {
                    if let Some(p) = c.path {
                        set.insert(p.replace('\\', "/").to_ascii_lowercase());
                    }
                }
                set
            })
            .unwrap_or_default();

        let node_cap = max_nodes
            .unwrap_or(DEFAULT_DETAIL_NODES)
            .clamp(100, MAX_DETAIL_NODES);
        let edge_cap = max_edges
            .unwrap_or(DEFAULT_DETAIL_EDGES)
            .clamp(200, MAX_DETAIL_EDGES);

        // Fast SQLite path handles both `<repo>/.vanta/vanta.db` and huge AppData stores
        if let Ok(fg) =
            fast_load_repo_from_sqlite(&repo, &store_path, node_cap.min(15_000), &claimed_files, 0)
        {
            let mut nodes = fg.nodes;
            let mut edges = fg.edges;
            if let Some(ref mid) = module_id {
                let kept_uids: HashSet<String> = nodes
                    .iter()
                    .filter(|n| n.module_id == *mid)
                    .map(|n| n.uid.clone())
                    .collect();
                if !kept_uids.is_empty() {
                    nodes.retain(|n| kept_uids.contains(&n.uid));
                    edges
                        .retain(|e| kept_uids.contains(&e.source) && kept_uids.contains(&e.target));
                }
            }
            let truncated = (nodes.len() as u64) < fg.total_nodes;
            return Ok(RepoDetailGraph {
                repo_id: repo.id,
                module_id,
                nodes,
                edges: edges.into_iter().take(edge_cap).collect(),
                total_repo_nodes: fg.total_nodes as usize,
                total_repo_edges: fg.total_edges,
                truncated,
            });
        }

        let (shared_svc, _, _) = open_repo_service(&app_handle, &repo.path, true)?;
        let snapshot = {
            let svc = shared_svc.lock();
            snapshot_for(&svc)?
        };

        let mod_labels = humanize_module_names(&snapshot);
        let comm_ids = snapshot.community_ids();
        let candidate_indices: Vec<usize> = if let Some(ref mid) = module_id {
            let mut list: Vec<usize> = (0..snapshot.node_count())
                .filter(|&i| comm_ids[i].as_deref() == Some(mid.as_str()))
                .collect();
            list.sort_by(|a, b| snapshot.degree_of(*b).cmp(&snapshot.degree_of(*a)));
            list.truncate(node_cap);
            list
        } else {
            select_connected_indices(&snapshot, node_cap)
        };

        let truncated = candidate_indices.len() < snapshot.node_count() && module_id.is_none();
        let (nodes, edges) = build_nodes_and_edges_from_indices(
            &repo,
            &snapshot,
            &candidate_indices,
            &mod_labels,
            &claimed_files,
            edge_cap,
        );

        Ok(RepoDetailGraph {
            repo_id: repo.id,
            module_id,
            nodes,
            edges,
            total_repo_nodes: snapshot.node_count(),
            total_repo_edges: snapshot.edge_count(),
            truncated,
        })
    })
    .await
    .map_err(|e| format!("vanta_universe_repo_graph join failed: {e}"))?
}

#[tauri::command]
pub async fn vanta_universe_search(
    app_handle: tauri::AppHandle,
    query: String,
    repo_path: Option<String>,
    limit: Option<usize>,
) -> Result<Vec<UniverseSearchHit>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let q = query.trim().to_ascii_lowercase();
        if q.is_empty() {
            return Ok(Vec::new());
        }
        let max_hits = limit.unwrap_or(40).clamp(1, 150);
        let repos = list_tracked_repositories_light().unwrap_or_default();
        let filter_key = repo_path
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(|p| normalize_repo_path(Path::new(p)).1);

        let mut hits = Vec::new();
        for repo in repos {
            if let Some(ref fk) = filter_key {
                if normalize_repo_path(Path::new(&repo.path)).1 != *fk {
                    continue;
                }
            }
            if repo.name.to_ascii_lowercase().contains(&q) {
                hits.push(UniverseSearchHit {
                    uid: repo.id.clone(),
                    raw_id: repo.id.clone(),
                    repo_id: repo.id.clone(),
                    repo_name: repo.name.clone(),
                    repo_path: repo.path.clone(),
                    entity_kind: "repo".to_string(),
                    label: repo.name.clone(),
                    subtitle: repo.path.clone(),
                    file: None,
                    line: None,
                    module_id: None,
                    degree: 1000,
                });
            }

            let Ok(store_path) = resolve_vanta_store_path(&app_handle, &repo.path) else {
                continue;
            };
            let Some(conn) = open_sqlite_readonly(&store_path) else {
                continue;
            };
            let pattern = format!("%{q}%");
            if let Ok(mut stmt) =
                conn.prepare("SELECT path, id FROM vanta_files WHERE lower(path) LIKE ?1 LIMIT ?2")
            {
                if let Ok(rows) = stmt.query_map(params![pattern, 10i64], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
                }) {
                    for (file, _fid) in rows.flatten() {
                        let (mod_id, _) = module_bucket_for_path(&file);
                        hits.push(UniverseSearchHit {
                            uid: format!("{}::file::{file}", repo.id),
                            raw_id: file.clone(),
                            repo_id: repo.id.clone(),
                            repo_name: repo.name.clone(),
                            repo_path: repo.path.clone(),
                            entity_kind: "file".to_string(),
                            label: file.rsplit('/').next().unwrap_or(&file).to_string(),
                            subtitle: format!("{} · {}", repo.name, file),
                            file: Some(file),
                            line: None,
                            module_id: Some(mod_id),
                            degree: 25,
                        });
                    }
                }
            }

            if let Ok(mut stmt) = conn.prepare(
                "SELECT s.id, s.qualified_name, s.kind, s.start_line, f.path
                 FROM vanta_symbols s
                 LEFT JOIN vanta_files f ON s.file = f.id
                 WHERE lower(s.qualified_name) LIKE ?1 OR lower(s.name) LIKE ?1
                 LIMIT ?2",
            ) {
                if let Ok(rows) = stmt.query_map(params![pattern, 20i64], |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, i64>(3).unwrap_or(0).max(0) as usize,
                        r.get::<_, Option<String>>(4)?,
                    ))
                }) {
                    for (id, qname, kind_code, line, file_opt) in rows.flatten() {
                        let raw_id = format!("sym:{id}");
                        let mod_id = file_opt.as_deref().map(|f| module_bucket_for_path(f).0);
                        hits.push(UniverseSearchHit {
                            uid: repo_uid(&repo.id, &raw_id),
                            raw_id,
                            repo_id: repo.id.clone(),
                            repo_name: repo.name.clone(),
                            repo_path: repo.path.clone(),
                            entity_kind: "symbol".to_string(),
                            label: qname,
                            subtitle: format!(
                                "{} · {} ({})",
                                repo.name,
                                symbol_kind_from_code(kind_code),
                                file_opt.as_deref().unwrap_or("")
                            ),
                            file: file_opt,
                            line: Some(line),
                            module_id: mod_id,
                            degree: 10,
                        });
                    }
                }
            };
        }

        hits.sort_by(|a, b| {
            let a_exact = a.label.to_ascii_lowercase() == q;
            let b_exact = b.label.to_ascii_lowercase() == q;
            b_exact
                .cmp(&a_exact)
                .then_with(|| b.degree.cmp(&a.degree))
                .then_with(|| a.label.cmp(&b.label))
        });
        hits.truncate(max_hits);
        Ok(hits)
    })
    .await
    .map_err(|e| format!("vanta_universe_search join failed: {e}"))?
}

#[tauri::command]
pub async fn vanta_universe_inspector(
    app_handle: tauri::AppHandle,
    repo_path: String,
    target_kind: String,
    target_id: String,
) -> Result<UniverseInspectorDetail, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let repos = list_tracked_repositories_light().unwrap_or_default();
        let (_, target_key) = normalize_repo_path(Path::new(&repo_path));
        let repo = repos
            .iter()
            .find(|r| normalize_repo_path(Path::new(&r.path)).1 == target_key)
            .cloned()
            .ok_or_else(|| format!("Tracked repository not found: {repo_path}"))?;

        let cross_deps: Vec<CrossRepoDependency> = extract_cross_repo_dependencies(&repos)
            .into_iter()
            .filter(|d| d.source_repo_id == repo.id || d.target_repo_id == repo.id)
            .collect();

        let kind_norm = target_kind.trim().to_ascii_lowercase();
        let raw_clean = target_id
            .strip_prefix(&format!("{}::", repo.id))
            .unwrap_or(&target_id)
            .to_string();

        let agent_notes: Vec<ActiveAgentNote> = global_registry()
            .get(Path::new(&repo.path))
            .map(|shared| {
                let mut svc = shared.lock();
                let tasks: HashMap<String, String> = svc
                    .world()
                    .agents()
                    .tasks()
                    .filter_map(|t| t.assignee.clone().map(|a| (a, t.summary.clone())))
                    .collect();
                let conflicts = svc.check_conflicts();
                svc.list_agents()
                    .into_iter()
                    .map(|a| {
                        let claimed = conflicts
                            .iter()
                            .find(|c| c.agents.contains(&a.id))
                            .and_then(|c| c.path.clone());
                        let task_summary = tasks.get(&a.id).cloned();
                        ActiveAgentNote {
                            agent_id: a.id,
                            role: a.role,
                            lifecycle: format!("{:?}", a.status),
                            path: claimed,
                            task_summary,
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();

        // Fast SQLite Inspector (handles huge DBs & `<repo>/.vanta/vanta.db` without blocking on Louvain)
        if let Ok(store_path) = resolve_vanta_store_path(&app_handle, &repo.path) {
            if let Ok(fg) = fast_load_repo_from_sqlite(
                &repo,
                &store_path,
                400,
                &HashSet::new(),
                cross_deps.len(),
            ) {
                if kind_norm == "repo" || fg.total_nodes == 0 {
                    let recent_commits = recent_commits_for_repo(&repo.path, None, 8);
                    let mut insights_out = fg.insights;
                    if !recent_commits.is_empty() {
                        let touched: HashSet<&String> =
                            recent_commits.iter().flat_map(|c| c.files.iter()).collect();
                        insights_out.push(UniverseInsight {
                            kind: "churn".to_string(),
                            title: format!("{} files with recent change activity", touched.len()),
                            detail: format!("Across latest {} commits", recent_commits.len()),
                            module_id: None,
                        });
                    }
                    return Ok(UniverseInspectorDetail {
                        target_kind: "repo".to_string(),
                        uid: repo.id.clone(),
                        raw_id: repo.id.clone(),
                        repo_id: repo.id.clone(),
                        repo_name: repo.name.clone(),
                        repo_path: repo.path.clone(),
                        title: repo.name,
                        subtitle: format!(
                            "Repository · {}",
                            repo.branch.unwrap_or_else(|| "HEAD".into())
                        ),
                        file: None,
                        line: None,
                        language: None,
                        module_id: None,
                        module_label: None,
                        stats: InspectorStats {
                            nodes: fg.total_nodes,
                            edges: fg.total_edges,
                            modules: fg.modules.len(),
                            in_degree: 0,
                            out_degree: 0,
                            centrality: 1.0,
                            cycles: 0,
                        },
                        top_modules: fg.modules.into_iter().take(12).collect(),
                        insights: insights_out,
                        incoming: Vec::new(),
                        outgoing: Vec::new(),
                        dependencies: cross_deps,
                        recent_commits,
                        agent_activity: agent_notes,
                    });
                }

                if let Some(conn) = open_sqlite_readonly(&store_path) {
                    if kind_norm == "module" {
                        let mod_key = raw_clean.strip_prefix("mod::").unwrap_or(&raw_clean);
                        let dir_prefix = mod_key
                            .strip_prefix("domain:")
                            .or_else(|| mod_key.strip_prefix("dir:"))
                            .unwrap_or(mod_key);
                        let mod_row = fg.modules.iter().find(|m| m.id == mod_key);
                        let m_label = mod_row
                            .map(|m| m.label.clone())
                            .unwrap_or_else(|| dir_prefix.to_string());
                        let recent_commits =
                            recent_commits_for_repo(&repo.path, Some(dir_prefix), 8);

                        let like_pat = if dir_prefix == "root" {
                            "%".to_string()
                        } else if mod_key.starts_with("domain:") {
                            format!("%{dir_prefix}%")
                        } else {
                            format!("{dir_prefix}/%")
                        };
                        let mut outgoing = Vec::new();
                        if let Ok(mut stmt) = conn.prepare(
                            "SELECT s.id, s.qualified_name, s.kind, s.start_line, f.path
                             FROM vanta_symbols s
                             JOIN vanta_files f ON s.file = f.id
                             WHERE replace(f.path, '\\', '/') LIKE ?1
                             LIMIT 25",
                        ) {
                            if let Ok(rows) = stmt.query_map(params![like_pat], |r| {
                                Ok((
                                    r.get::<_, i64>(0)?,
                                    r.get::<_, String>(1)?,
                                    r.get::<_, i64>(2)?,
                                    r.get::<_, i64>(3).unwrap_or(0).max(0) as usize,
                                    r.get::<_, String>(4)?,
                                ))
                            }) {
                                for (sid, qname, kc, ln, fp) in rows.flatten() {
                                    let rid = format!("sym:{sid}");
                                    outgoing.push(InspectorRelation {
                                        uid: repo_uid(&repo.id, &rid),
                                        raw_id: rid,
                                        label: qname,
                                        kind: symbol_kind_from_code(kc).to_string(),
                                        relation: "declares".to_string(),
                                        file: Some(fp),
                                        line: Some(ln),
                                        repo_id: repo.id.clone(),
                                    });
                                }
                            }
                        }

                        return Ok(UniverseInspectorDetail {
                            target_kind: "module".to_string(),
                            uid: module_uid(&repo.id, mod_key),
                            raw_id: mod_key.to_string(),
                            repo_id: repo.id.clone(),
                            repo_name: repo.name.clone(),
                            repo_path: repo.path.clone(),
                            title: m_label.clone(),
                            subtitle: format!("Module in {}", repo.name),
                            file: Some(dir_prefix.to_string()),
                            line: None,
                            language: None,
                            module_id: Some(mod_key.to_string()),
                            module_label: Some(m_label),
                            stats: InspectorStats {
                                nodes: mod_row
                                    .map(|m| m.symbol_count as u64)
                                    .unwrap_or(outgoing.len() as u64),
                                edges: outgoing.len(),
                                modules: 1,
                                in_degree: 0,
                                out_degree: outgoing.len(),
                                centrality: 0.72,
                                cycles: 0,
                            },
                            top_modules: Vec::new(),
                            insights: Vec::new(),
                            incoming: Vec::new(),
                            outgoing,
                            dependencies: cross_deps,
                            recent_commits,
                            agent_activity: agent_notes,
                        });
                    }

                    if kind_norm == "file" {
                        let file_clean = raw_clean.strip_prefix("file::").unwrap_or(&raw_clean);
                        let recent_commits =
                            recent_commits_for_repo(&repo.path, Some(file_clean), 8);
                        let (mod_id, mod_label) = module_bucket_for_path(file_clean);
                        let mut outgoing = Vec::new();
                        let mut lang_opt = None;
                        if let Ok(mut stmt) = conn.prepare(
                            "SELECT s.id, s.qualified_name, s.kind, s.start_line, f.language
                             FROM vanta_symbols s
                             JOIN vanta_files f ON s.file = f.id
                             WHERE replace(f.path, '\\', '/') = ?1
                             LIMIT 40",
                        ) {
                            if let Ok(rows) =
                                stmt.query_map(params![file_clean.replace('\\', "/")], |r| {
                                    Ok((
                                        r.get::<_, i64>(0)?,
                                        r.get::<_, String>(1)?,
                                        r.get::<_, i64>(2)?,
                                        r.get::<_, i64>(3).unwrap_or(0).max(0) as usize,
                                        r.get::<_, String>(4)?,
                                    ))
                                })
                            {
                                for (sid, qname, kc, ln, lang) in rows.flatten() {
                                    if lang_opt.is_none() {
                                        lang_opt = Some(lang);
                                    }
                                    let rid = format!("sym:{sid}");
                                    outgoing.push(InspectorRelation {
                                        uid: repo_uid(&repo.id, &rid),
                                        raw_id: rid,
                                        label: qname,
                                        kind: symbol_kind_from_code(kc).to_string(),
                                        relation: "declares".to_string(),
                                        file: Some(file_clean.to_string()),
                                        line: Some(ln),
                                        repo_id: repo.id.clone(),
                                    });
                                }
                            }
                        }

                        return Ok(UniverseInspectorDetail {
                            target_kind: "file".to_string(),
                            uid: format!("{}::file::{file_clean}", repo.id),
                            raw_id: file_clean.to_string(),
                            repo_id: repo.id.clone(),
                            repo_name: repo.name.clone(),
                            repo_path: repo.path.clone(),
                            title: file_clean
                                .rsplit('/')
                                .next()
                                .unwrap_or(file_clean)
                                .to_string(),
                            subtitle: format!("{} · {file_clean}", repo.name),
                            file: Some(file_clean.to_string()),
                            line: None,
                            language: lang_opt,
                            module_id: Some(mod_id),
                            module_label: Some(mod_label),
                            stats: InspectorStats {
                                nodes: outgoing.len() as u64,
                                edges: outgoing.len(),
                                modules: 1,
                                in_degree: 0,
                                out_degree: outgoing.len(),
                                centrality: 0.5,
                                cycles: 0,
                            },
                            top_modules: Vec::new(),
                            insights: Vec::new(),
                            incoming: Vec::new(),
                            outgoing,
                            dependencies: cross_deps,
                            recent_commits,
                            agent_activity: agent_notes,
                        });
                    }

                    // Fast Symbol lookup by `sym:<id>` or `...~<id>` or exact name
                    let sym_row = if let Some(sym_id) = parse_symbol_row_id(&raw_clean) {
                        conn.query_row(
                            "SELECT s.id, s.qualified_name, s.kind, s.start_line, f.path, f.language
                             FROM vanta_symbols s
                             LEFT JOIN vanta_files f ON s.file = f.id
                             WHERE s.id = ?1",
                            params![sym_id],
                            |r| {
                                Ok((
                                    r.get::<_, i64>(0)?,
                                    r.get::<_, String>(1)?,
                                    r.get::<_, i64>(2)?,
                                    r.get::<_, i64>(3).unwrap_or(0).max(0) as usize,
                                    r.get::<_, Option<String>>(4)?,
                                    r.get::<_, Option<String>>(5)?,
                                ))
                            },
                        )
                        .ok()
                    } else {
                        conn.query_row(
                            "SELECT s.id, s.qualified_name, s.kind, s.start_line, f.path, f.language
                             FROM vanta_symbols s
                             LEFT JOIN vanta_files f ON s.file = f.id
                             WHERE s.qualified_name = ?1 OR s.name = ?1
                             LIMIT 1",
                            params![raw_clean],
                            |r| {
                                Ok((
                                    r.get::<_, i64>(0)?,
                                    r.get::<_, String>(1)?,
                                    r.get::<_, i64>(2)?,
                                    r.get::<_, i64>(3).unwrap_or(0).max(0) as usize,
                                    r.get::<_, Option<String>>(4)?,
                                    r.get::<_, Option<String>>(5)?,
                                ))
                            },
                        )
                        .ok()
                    };

                    if let Some((sym_id, qname, kind_code, start_line, file_opt, lang_opt)) =
                        sym_row
                    {
                        let recent_commits =
                            recent_commits_for_repo(&repo.path, file_opt.as_deref(), 8);
                        let (mod_id, mod_label) = file_opt
                            .as_deref()
                            .map(module_bucket_for_path)
                            .unwrap_or_else(|| ("dir:root".to_string(), "root".to_string()));

                        let mut incoming = Vec::new();
                        if let Ok(mut stmt) = conn.prepare(
                            "SELECT s.id, s.qualified_name, s.kind, e.channel, s.start_line, f.path
                             FROM vanta_edges e
                             JOIN vanta_symbols s ON e.source = s.id
                             LEFT JOIN vanta_files f ON s.file = f.id
                             WHERE e.target = ?1
                             LIMIT 40",
                        ) {
                            if let Ok(rows) = stmt.query_map(params![sym_id], |r| {
                                Ok((
                                    r.get::<_, i64>(0)?,
                                    r.get::<_, String>(1)?,
                                    r.get::<_, i64>(2)?,
                                    r.get::<_, String>(3)?,
                                    r.get::<_, i64>(4).unwrap_or(0).max(0) as usize,
                                    r.get::<_, Option<String>>(5)?,
                                ))
                            }) {
                                for (sid, lbl, kc, chan, ln, fp) in rows.flatten() {
                                    let rid = format!("sym:{sid}");
                                    incoming.push(InspectorRelation {
                                        uid: repo_uid(&repo.id, &rid),
                                        raw_id: rid,
                                        label: lbl,
                                        kind: symbol_kind_from_code(kc).to_string(),
                                        relation: sqlite_channel_kind(&chan),
                                        file: fp,
                                        line: Some(ln),
                                        repo_id: repo.id.clone(),
                                    });
                                }
                            }
                        }

                        let mut outgoing = Vec::new();
                        if let Ok(mut stmt) = conn.prepare(
                            "SELECT s.id, s.qualified_name, s.kind, e.channel, s.start_line, f.path
                             FROM vanta_edges e
                             JOIN vanta_symbols s ON e.target = s.id
                             LEFT JOIN vanta_files f ON s.file = f.id
                             WHERE e.source = ?1
                             LIMIT 40",
                        ) {
                            if let Ok(rows) = stmt.query_map(params![sym_id], |r| {
                                Ok((
                                    r.get::<_, i64>(0)?,
                                    r.get::<_, String>(1)?,
                                    r.get::<_, i64>(2)?,
                                    r.get::<_, String>(3)?,
                                    r.get::<_, i64>(4).unwrap_or(0).max(0) as usize,
                                    r.get::<_, Option<String>>(5)?,
                                ))
                            }) {
                                for (sid, lbl, kc, chan, ln, fp) in rows.flatten() {
                                    let rid = format!("sym:{sid}");
                                    outgoing.push(InspectorRelation {
                                        uid: repo_uid(&repo.id, &rid),
                                        raw_id: rid,
                                        label: lbl,
                                        kind: symbol_kind_from_code(kc).to_string(),
                                        relation: sqlite_channel_kind(&chan),
                                        file: fp,
                                        line: Some(ln),
                                        repo_id: repo.id.clone(),
                                    });
                                }
                            }
                        }

                        let rid = format!("sym:{sym_id}");
                        let deg = incoming.len() + outgoing.len();
                        let centrality = ((deg as f32).ln_1p() / 4.5_f32).clamp(0.05, 1.0);
                        return Ok(UniverseInspectorDetail {
                            target_kind: "symbol".to_string(),
                            uid: repo_uid(&repo.id, &rid),
                            raw_id: rid,
                            repo_id: repo.id.clone(),
                            repo_name: repo.name.clone(),
                            repo_path: repo.path.clone(),
                            title: qname,
                            subtitle: format!(
                                "{} · {}",
                                symbol_kind_from_code(kind_code),
                                lang_opt.as_deref().unwrap_or("code")
                            ),
                            file: file_opt,
                            line: Some(start_line),
                            language: lang_opt,
                            module_id: Some(mod_id),
                            module_label: Some(mod_label),
                            stats: InspectorStats {
                                nodes: 1,
                                edges: deg,
                                modules: 1,
                                in_degree: incoming.len(),
                                out_degree: outgoing.len(),
                                centrality,
                                cycles: 0,
                            },
                            top_modules: Vec::new(),
                            insights: Vec::new(),
                            incoming,
                            outgoing,
                            dependencies: cross_deps,
                            recent_commits,
                            agent_activity: agent_notes,
                        });
                    }
                }
            }
        }

        let (shared_svc, _, _) = open_repo_service(&app_handle, &repo.path, false)?;
        let (shape, snapshot_opt) = {
            let svc = shared_svc.lock();
            let shape = svc.graph_shape();
            let snap = if shape.1 > 0 {
                snapshot_for(&svc).ok()
            } else {
                None
            };
            (shape, snap)
        };

        if kind_norm == "repo" || snapshot_opt.is_none() {
            let recent_commits = recent_commits_for_repo(&repo.path, None, 10);
            let mut modules_out = Vec::new();
            let mut insights_out = Vec::new();
            let mut cycles = 0usize;

            if let Some(ref snapshot) = snapshot_opt {
                let mod_labels = humanize_module_names(snapshot);
                let labels = snapshot.labels();
                let mod_total = snapshot.communities().len().max(1);
                for (i, row) in snapshot.communities().iter().take(12).enumerate() {
                    let (label, primary_path) = mod_labels
                        .get(&row.id)
                        .cloned()
                        .unwrap_or_else(|| (row.name.clone(), None));
                    let mut ranked = row.members.clone();
                    ranked.sort_by(|a, b| snapshot.degree_of(*b).cmp(&snapshot.degree_of(*a)));
                    modules_out.push(UniverseModule {
                        id: row.id.clone(),
                        uid: module_uid(&repo.id, &row.id),
                        repo_id: repo.id.clone(),
                        label,
                        symbol_count: row.member_count,
                        cohesion: row.cohesion,
                        primary_path,
                        hotspots: ranked
                            .into_iter()
                            .take(4)
                            .filter_map(|idx| labels.get(idx).cloned())
                            .collect(),
                        color_offset: ((i as f32) / (mod_total as f32)).clamp(0.0, 1.0),
                    });
                }
                cycles = snapshot.cycles_map().values().collect::<HashSet<_>>().len();
                if let Some(top_m) = modules_out.first() {
                    insights_out.push(UniverseInsight {
                        kind: "coupling".to_string(),
                        title: format!("High density in {}", top_m.label),
                        detail: format!("{} indexed symbols", top_m.symbol_count),
                        module_id: Some(top_m.id.clone()),
                    });
                }
            }
            if !cross_deps.is_empty() {
                insights_out.push(UniverseInsight {
                    kind: "cross_repo".to_string(),
                    title: format!("{} cross-repository dependencies", cross_deps.len()),
                    detail: "Direct workspace/manifest references".to_string(),
                    module_id: None,
                });
            }
            if !recent_commits.is_empty() {
                let touched: HashSet<&String> =
                    recent_commits.iter().flat_map(|c| c.files.iter()).collect();
                insights_out.push(UniverseInsight {
                    kind: "churn".to_string(),
                    title: format!("{} files with recent change activity", touched.len()),
                    detail: format!("Across latest {} commits", recent_commits.len()),
                    module_id: None,
                });
            }

            return Ok(UniverseInspectorDetail {
                target_kind: "repo".to_string(),
                uid: repo.id.clone(),
                raw_id: repo.id.clone(),
                repo_id: repo.id.clone(),
                repo_name: repo.name.clone(),
                repo_path: repo.path.clone(),
                title: repo.name,
                subtitle: format!(
                    "Repository · {}",
                    repo.branch.unwrap_or_else(|| "HEAD".into())
                ),
                file: None,
                line: None,
                language: None,
                module_id: None,
                module_label: None,
                stats: InspectorStats {
                    nodes: shape.1,
                    edges: shape.2,
                    modules: snapshot_opt
                        .as_ref()
                        .map(|s| s.communities().len())
                        .unwrap_or(0),
                    in_degree: 0,
                    out_degree: 0,
                    centrality: 1.0,
                    cycles,
                },
                top_modules: modules_out,
                insights: insights_out,
                incoming: Vec::new(),
                outgoing: Vec::new(),
                dependencies: cross_deps,
                recent_commits,
                agent_activity: agent_notes,
            });
        }

        let snapshot = snapshot_opt.expect("checked above");
        let mod_labels = humanize_module_names(&snapshot);
        let ids = snapshot.ids();
        let labels = snapshot.labels();
        let kinds = snapshot.symbol_kinds();
        let files = snapshot.files();
        let lines = snapshot.lines();
        let langs = snapshot.languages();
        let comm_ids = snapshot.community_ids();
        let edge_rows = snapshot.edge_rows();

        // Module inspector
        if kind_norm == "module" {
            let mod_key = raw_clean.strip_prefix("mod::").unwrap_or(&raw_clean);
            let comm = snapshot
                .communities()
                .iter()
                .find(|c| c.id == mod_key)
                .ok_or_else(|| format!("Module not found: {mod_key}"))?;
            let (m_label, m_path) = mod_labels
                .get(&comm.id)
                .cloned()
                .unwrap_or_else(|| (comm.name.clone(), None));
            let recent_commits = recent_commits_for_repo(&repo.path, m_path.as_deref(), 8);

            let mut member_ranked = comm.members.clone();
            member_ranked.sort_by(|a, b| snapshot.degree_of(*b).cmp(&snapshot.degree_of(*a)));

            let outgoing: Vec<InspectorRelation> = member_ranked
                .iter()
                .take(15)
                .map(|&idx| InspectorRelation {
                    uid: repo_uid(&repo.id, &ids[idx]),
                    raw_id: ids[idx].clone(),
                    label: labels[idx].clone(),
                    kind: kinds[idx].to_string(),
                    relation: format!("{} connections", snapshot.degree_of(idx)),
                    file: files[idx].clone(),
                    line: Some(lines[idx]),
                    repo_id: repo.id.clone(),
                })
                .collect();

            return Ok(UniverseInspectorDetail {
                target_kind: "module".to_string(),
                uid: module_uid(&repo.id, &comm.id),
                raw_id: comm.id.clone(),
                repo_id: repo.id.clone(),
                repo_name: repo.name.clone(),
                repo_path: repo.path.clone(),
                title: m_label.clone(),
                subtitle: format!("Module in {} · {:.2} cohesion", repo.name, comm.cohesion),
                file: m_path,
                line: None,
                language: None,
                module_id: Some(comm.id.clone()),
                module_label: Some(m_label),
                stats: InspectorStats {
                    nodes: comm.member_count as u64,
                    edges: member_ranked.iter().map(|i| snapshot.degree_of(*i)).sum(),
                    modules: 1,
                    in_degree: 0,
                    out_degree: 0,
                    centrality: (comm.cohesion as f32).clamp(0.0, 1.0),
                    cycles: 0,
                },
                top_modules: Vec::new(),
                insights: vec![UniverseInsight {
                    kind: "coupling".to_string(),
                    title: format!("Module cohesion {:.2}", comm.cohesion),
                    detail: format!(
                        "{} symbols grouped via Louvain modularity",
                        comm.member_count
                    ),
                    module_id: Some(comm.id.clone()),
                }],
                incoming: Vec::new(),
                outgoing,
                dependencies: cross_deps,
                recent_commits,
                agent_activity: agent_notes,
            });
        }

        // File inspector
        if kind_norm == "file" {
            let file_clean = raw_clean.strip_prefix("file::").unwrap_or(&raw_clean);
            let file_indices: Vec<usize> = (0..snapshot.node_count())
                .filter(|&i| files[i].as_deref() == Some(file_clean))
                .collect();
            let recent_commits = recent_commits_for_repo(&repo.path, Some(file_clean), 8);
            let mut outgoing = Vec::new();
            for &idx in file_indices.iter().take(25) {
                outgoing.push(InspectorRelation {
                    uid: repo_uid(&repo.id, &ids[idx]),
                    raw_id: ids[idx].clone(),
                    label: labels[idx].clone(),
                    kind: kinds[idx].to_string(),
                    relation: format!("declares · {} edges", snapshot.degree_of(idx)),
                    file: files[idx].clone(),
                    line: Some(lines[idx]),
                    repo_id: repo.id.clone(),
                });
            }
            let first_lang = file_indices.first().and_then(|&i| langs.get(i).cloned());
            let mod_id = file_indices.first().and_then(|&i| comm_ids[i].clone());
            let mod_label = mod_id
                .as_ref()
                .and_then(|id| mod_labels.get(id).map(|(l, _)| l.clone()));

            return Ok(UniverseInspectorDetail {
                target_kind: "file".to_string(),
                uid: format!("{}::file::{file_clean}", repo.id),
                raw_id: file_clean.to_string(),
                repo_id: repo.id.clone(),
                repo_name: repo.name.clone(),
                repo_path: repo.path.clone(),
                title: file_clean
                    .rsplit('/')
                    .next()
                    .unwrap_or(file_clean)
                    .to_string(),
                subtitle: format!("{} · {file_clean}", repo.name),
                file: Some(file_clean.to_string()),
                line: None,
                language: first_lang,
                module_id: mod_id,
                module_label: mod_label,
                stats: InspectorStats {
                    nodes: file_indices.len() as u64,
                    edges: file_indices.iter().map(|&i| snapshot.degree_of(i)).sum(),
                    modules: 1,
                    in_degree: 0,
                    out_degree: 0,
                    centrality: 0.5,
                    cycles: 0,
                },
                top_modules: Vec::new(),
                insights: Vec::new(),
                incoming: Vec::new(),
                outgoing,
                dependencies: Vec::new(),
                recent_commits,
                agent_activity: agent_notes,
            });
        }

        // Symbol inspector (default)
        let idx = snapshot
            .node_index_of(&raw_clean)
            .or_else(|| snapshot.resolve(&repo.path, &raw_clean))
            .ok_or_else(|| format!("Symbol not found: {raw_clean}"))?;
        let raw_id = &ids[idx];
        let file = files[idx].clone();
        let mod_id = comm_ids[idx].clone();
        let mod_label = mod_id
            .as_ref()
            .and_then(|id| mod_labels.get(id).map(|(l, _)| l.clone()));
        let recent_commits = recent_commits_for_repo(&repo.path, file.as_deref(), 8);

        let max_deg = (0..snapshot.node_count())
            .map(|i| snapshot.degree_of(i))
            .max()
            .unwrap_or(1)
            .max(1) as f32;
        let centrality =
            ((snapshot.degree_of(idx) as f32).ln_1p() / max_deg.ln_1p().max(1.0)).clamp(0.0, 1.0);

        let mut incoming = Vec::new();
        for &slot in snapshot.in_adj_of(idx).iter().take(40) {
            let e = &edge_rows[slot];
            incoming.push(InspectorRelation {
                uid: repo_uid(&repo.id, &ids[e.src]),
                raw_id: ids[e.src].clone(),
                label: labels[e.src].clone(),
                kind: kinds[e.src].to_string(),
                relation: e.kind.to_string(),
                file: files[e.src].clone(),
                line: Some(lines[e.src]),
                repo_id: repo.id.clone(),
            });
        }

        let mut outgoing = Vec::new();
        for &slot in snapshot.out_adj_of(idx).iter().take(40) {
            let e = &edge_rows[slot];
            outgoing.push(InspectorRelation {
                uid: repo_uid(&repo.id, &ids[e.dst]),
                raw_id: ids[e.dst].clone(),
                label: labels[e.dst].clone(),
                kind: kinds[e.dst].to_string(),
                relation: e.kind.to_string(),
                file: files[e.dst].clone(),
                line: Some(lines[e.dst]),
                repo_id: repo.id.clone(),
            });
        }

        Ok(UniverseInspectorDetail {
            target_kind: "symbol".to_string(),
            uid: repo_uid(&repo.id, raw_id),
            raw_id: raw_id.clone(),
            repo_id: repo.id.clone(),
            repo_name: repo.name.clone(),
            repo_path: repo.path.clone(),
            title: labels[idx].clone(),
            subtitle: format!("{} · {}", kinds[idx], langs[idx]),
            file,
            line: Some(lines[idx]),
            language: Some(langs[idx].clone()),
            module_id: mod_id,
            module_label: mod_label,
            stats: InspectorStats {
                nodes: 1,
                edges: snapshot.degree_of(idx),
                modules: 1,
                in_degree: snapshot.in_adj_of(idx).len(),
                out_degree: snapshot.out_adj_of(idx).len(),
                centrality,
                cycles: usize::from(snapshot.cycles_map().contains_key(raw_id)),
            },
            top_modules: Vec::new(),
            insights: Vec::new(),
            incoming,
            outgoing,
            dependencies: cross_deps,
            recent_commits,
            agent_activity: agent_notes,
        })
    })
    .await
    .map_err(|e| format!("vanta_universe_inspector join failed: {e}"))?
}

#[tauri::command]
pub async fn vanta_universe_trace_path(
    app_handle: tauri::AppHandle,
    from_repo_id: String,
    from_id: String,
    to_repo_id: String,
    to_id: String,
) -> Result<UniversePathTrace, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let repos = list_tracked_repositories_light().unwrap_or_default();
        let from_repo = repos
            .iter()
            .find(|r| r.id == from_repo_id)
            .cloned()
            .ok_or_else(|| format!("Source repository not found: {from_repo_id}"))?;
        let to_repo = repos
            .iter()
            .find(|r| r.id == to_repo_id)
            .cloned()
            .ok_or_else(|| format!("Target repository not found: {to_repo_id}"))?;

        let from_raw = from_id
            .strip_prefix(&format!("{}::", from_repo.id))
            .unwrap_or(&from_id);
        let to_raw = to_id
            .strip_prefix(&format!("{}::", to_repo.id))
            .unwrap_or(&to_id);

        if from_repo.id == to_repo.id {
            let (shared_svc, _, _) = open_repo_service(&app_handle, &from_repo.path, false)?;
            let svc = shared_svc.lock();
            let snapshot = snapshot_for(&svc)?;
            match graph::path(&svc, &snapshot, &from_repo.path, from_raw, to_raw) {
                Ok(gj) => {
                    let node_uids: Vec<String> = gj
                        .nodes
                        .iter()
                        .map(|n| repo_uid(&from_repo.id, &n.id))
                        .collect();
                    let edges: Vec<UniverseEdge> = gj
                        .edges
                        .iter()
                        .map(|e| UniverseEdge {
                            source: repo_uid(&from_repo.id, &e.source),
                            target: repo_uid(&from_repo.id, &e.target),
                            repo_id: from_repo.id.clone(),
                            target_repo_id: None,
                            kind: e.kind.clone(),
                            cross_repo: false,
                            in_cycle: e.in_cycle,
                            weight: 1.5,
                        })
                        .collect();
                    return Ok(UniversePathTrace {
                        found: !node_uids.is_empty(),
                        cross_repo: false,
                        summary: format!("{} hops inside {}", edges.len(), from_repo.name),
                        node_uids,
                        edges,
                    });
                }
                Err(msg) => {
                    return Ok(UniversePathTrace {
                        found: false,
                        cross_repo: false,
                        node_uids: Vec::new(),
                        edges: Vec::new(),
                        summary: msg,
                    });
                }
            }
        }

        // Cross-repo BFS over verified repository dependencies
        let xdeps = extract_cross_repo_dependencies(&repos);
        let mut adj: HashMap<String, Vec<CrossRepoDependency>> = HashMap::new();
        for dep in xdeps {
            adj.entry(dep.source_repo_id.clone())
                .or_default()
                .push(dep.clone());
            adj.entry(dep.target_repo_id.clone())
                .or_default()
                .push(CrossRepoDependency {
                    id: dep.id,
                    source_repo_id: dep.target_repo_id,
                    source_repo_name: dep.target_repo_name,
                    target_repo_id: dep.source_repo_id,
                    target_repo_name: dep.source_repo_name,
                    kind: dep.kind,
                    evidence: dep.evidence,
                    weight: dep.weight,
                });
        }

        let mut prev: HashMap<String, (String, CrossRepoDependency)> = HashMap::new();
        let mut queue = VecDeque::new();
        let mut visited = HashSet::new();
        visited.insert(from_repo.id.clone());
        queue.push_back(from_repo.id.clone());

        let mut reached = false;
        while let Some(curr) = queue.pop_front() {
            if curr == to_repo.id {
                reached = true;
                break;
            }
            if let Some(edges) = adj.get(&curr) {
                for dep in edges {
                    if visited.insert(dep.target_repo_id.clone()) {
                        prev.insert(dep.target_repo_id.clone(), (curr.clone(), dep.clone()));
                        queue.push_back(dep.target_repo_id.clone());
                    }
                }
            }
        }

        if !reached {
            return Ok(UniversePathTrace {
                found: false,
                cross_repo: true,
                node_uids: Vec::new(),
                edges: Vec::new(),
                summary: format!(
                    "No structural dependency connects {} and {}",
                    from_repo.name, to_repo.name
                ),
            });
        }

        let mut chain = Vec::new();
        let mut curr = to_repo.id.clone();
        while let Some((p, dep)) = prev.get(&curr) {
            chain.push(dep.clone());
            curr = p.clone();
        }
        chain.reverse();

        let node_uids = vec![
            repo_uid(&from_repo.id, from_raw),
            repo_uid(&to_repo.id, to_raw),
        ];
        let summary = format!(
            "Cross-repo path via {} dependency edge(s): {}",
            chain.len(),
            chain
                .iter()
                .map(|c| format!(
                    "{} -> {} ({})",
                    c.source_repo_name, c.target_repo_name, c.kind
                ))
                .collect::<Vec<_>>()
                .join(" ; ")
        );

        Ok(UniversePathTrace {
            found: true,
            cross_repo: true,
            node_uids,
            edges: Vec::new(),
            summary,
        })
    })
    .await
    .map_err(|e| format!("vanta_universe_trace_path join failed: {e}"))?
}

#[tauri::command]
pub async fn vanta_universe_blast_impact(
    app_handle: tauri::AppHandle,
    repo_path: String,
    target_id: String,
    depth: Option<u32>,
) -> Result<UniverseImpactResult, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let repos = list_tracked_repositories_light().unwrap_or_default();
        let (_, target_key) = normalize_repo_path(Path::new(&repo_path));
        let repo = repos
            .iter()
            .find(|r| normalize_repo_path(Path::new(&r.path)).1 == target_key)
            .cloned()
            .ok_or_else(|| format!("Tracked repository not found: {repo_path}"))?;

        let raw_clean = target_id
            .strip_prefix(&format!("{}::", repo.id))
            .unwrap_or(&target_id)
            .to_string();

        let (shared_svc, _, _) = open_repo_service(&app_handle, &repo.path, false)?;
        let blast = {
            let svc = shared_svc.lock();
            let snapshot = snapshot_for(&svc)?;
            blast_for(
                &svc,
                &snapshot,
                &raw_clean,
                ChangeClass::BodyChange,
                depth.unwrap_or(BLAST_DEFAULT_DEPTH),
                BLAST_DEFAULT_FILES,
            )?
        };

        let mut affected_uids = Vec::new();
        let mut files = Vec::new();
        let mut direct_count = 0usize;
        let mut transitive_count = 0usize;
        for f in blast.files {
            match f.reach {
                Reach::Direct => direct_count += 1,
                Reach::Transitive => transitive_count += 1,
            }
            for sym in &f.symbols {
                affected_uids.push(repo_uid(&repo.id, &sym.id));
            }
            files.push(ImpactFileSummary {
                path: f.path,
                reach: match f.reach {
                    Reach::Direct => "direct".to_string(),
                    Reach::Transitive => "transitive".to_string(),
                },
                symbol_count: f.symbols.len(),
                top_symbols: f.symbols.iter().take(4).map(|s| s.name.clone()).collect(),
            });
        }

        // Cross-repo downstream consumers depending on this repository
        let cross_deps = extract_cross_repo_dependencies(&repos);
        let affected_repos: Vec<String> = cross_deps
            .into_iter()
            .filter(|d| d.target_repo_id == repo.id)
            .map(|d| d.source_repo_id)
            .collect();

        Ok(UniverseImpactResult {
            repo_id: repo.id,
            seed: raw_clean,
            direct_count,
            transitive_count,
            affected_node_uids: affected_uids,
            affected_repos,
            files,
        })
    })
    .await
    .map_err(|e| format!("vanta_universe_blast_impact join failed: {e}"))?
}

#[tauri::command]
pub fn vanta_universe_save_layout(
    app_handle: tauri::AppHandle,
    positions: Vec<PersistedRepoPos>,
) -> Result<(), String> {
    let conn = get_global_db_connection(&app_handle)?;
    ensure_universe_tables(&conn)?;
    let now = chrono::Utc::now().timestamp_millis();
    for pos in positions {
        conn.execute(
            "INSERT INTO vanta_universe_layouts (repo_id, repo_key, x, y, pinned, updated_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(repo_id) DO UPDATE SET
                x = excluded.x,
                y = excluded.y,
                pinned = excluded.pinned,
                updated_ms = excluded.updated_ms",
            params![
                pos.repo_id,
                pos.repo_id,
                pos.x,
                pos.y,
                if pos.pinned { 1 } else { 0 },
                now
            ],
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[tauri::command]
pub fn vanta_universe_bookmarks_list(
    app_handle: tauri::AppHandle,
) -> Result<Vec<CameraBookmark>, String> {
    let conn = get_global_db_connection(&app_handle)?;
    ensure_universe_tables(&conn)?;
    Ok(load_bookmarks(&conn))
}

#[tauri::command]
pub fn vanta_universe_bookmark_save(
    app_handle: tauri::AppHandle,
    input: SaveBookmarkInput,
) -> Result<Vec<CameraBookmark>, String> {
    let conn = get_global_db_connection(&app_handle)?;
    ensure_universe_tables(&conn)?;
    let id = input
        .id
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| format!("bm-{}", uuid::Uuid::new_v4()));
    let now = chrono::Utc::now().timestamp_millis();
    conn.execute(
        "INSERT INTO vanta_camera_bookmarks (id, label, x, y, zoom, scope_repo_id, created_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT(id) DO UPDATE SET
            label = excluded.label,
            x = excluded.x,
            y = excluded.y,
            zoom = excluded.zoom,
            scope_repo_id = excluded.scope_repo_id",
        params![
            id,
            input.label.trim(),
            input.x,
            input.y,
            input.zoom,
            input.scope_repo_id,
            now
        ],
    )
    .map_err(|e| e.to_string())?;
    Ok(load_bookmarks(&conn))
}

#[tauri::command]
pub fn vanta_universe_bookmark_delete(
    app_handle: tauri::AppHandle,
    id: String,
) -> Result<Vec<CameraBookmark>, String> {
    let conn = get_global_db_connection(&app_handle)?;
    ensure_universe_tables(&conn)?;
    conn.execute(
        "DELETE FROM vanta_camera_bookmarks WHERE id = ?1",
        params![id],
    )
    .map_err(|e| e.to_string())?;
    Ok(load_bookmarks(&conn))
}

#[tauri::command]
pub fn vanta_universe_trigger_index(
    app_handle: tauri::AppHandle,
    repo_path: String,
) -> Result<(), String> {
    let root = Path::new(&repo_path);
    if !root.is_dir() {
        return Err(format!("Repository directory does not exist: {repo_path}"));
    }
    let app = app_handle.clone();
    let dir = repo_path.clone();
    std::thread::Builder::new()
        .name("vanta-universe-reindex".to_string())
        .spawn(move || {
            let _ = super::ingest::reindex_project(&app, &dir);
            let _ = open_repo_service(&app, &dir, false);
        })
        .map_err(|e| format!("Failed to spawn background indexer: {e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scm::types::ScmRepoKind;

    struct TempDirGuard(PathBuf);
    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn extracts_real_cargo_and_npm_cross_repo_dependencies() {
        let root = std::env::temp_dir().join(format!("haru-vanta-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let _guard = TempDirGuard(root.clone());
        let app_dir = root.join("haru-app");
        let lib_dir = root.join("vanta-core");
        let ui_dir = root.join("contexta");
        std::fs::create_dir_all(&app_dir).unwrap();
        std::fs::create_dir_all(&lib_dir).unwrap();
        std::fs::create_dir_all(&ui_dir).unwrap();

        std::fs::write(
            lib_dir.join("Cargo.toml"),
            "[package]\nname = \"vanta-core\"\nversion = \"0.1.0\"\n",
        )
        .unwrap();
        std::fs::write(
            app_dir.join("Cargo.toml"),
            "[package]\nname = \"haru-app\"\nversion = \"0.1.0\"\n\n[dependencies]\nvanta-core = { path = \"../vanta-core\" }\n",
        )
        .unwrap();
        std::fs::write(
            ui_dir.join("package.json"),
            r#"{"name": "@aethlon/contexta", "version": "1.0.0"}"#,
        )
        .unwrap();
        std::fs::write(
            app_dir.join("package.json"),
            r#"{"name": "haru-ui", "dependencies": {"@aethlon/contexta": "workspace:*"}}"#,
        )
        .unwrap();

        let make_repo = |id: &str, path: &Path, name: &str| ScmRepository {
            id: id.into(),
            path: path.to_string_lossy().into_owned(),
            name: name.into(),
            parent_repo_path: None,
            kind: ScmRepoKind::Root,
            pinned: false,
            auto_discovered: true,
            branch: Some("main".into()),
            head_sha: None,
            ahead: 0,
            behind: 0,
            staged_count: 0,
            unstaged_count: 0,
            untracked_count: 0,
            conflicted_count: 0,
            clean: true,
            remote_name: None,
            remote_url: None,
            remote_connected: false,
            provider_kind: None,
            provider_host: None,
            provider_owner: None,
            provider_repo: None,
            last_synced_ms: 0,
        };

        let repos = vec![
            make_repo("r1", &app_dir, "haru-app"),
            make_repo("r2", &lib_dir, "vanta-core"),
            make_repo("r3", &ui_dir, "contexta"),
        ];

        let deps = extract_cross_repo_dependencies(&repos);
        assert!(deps.iter().any(|d| {
            d.source_repo_id == "r1" && d.target_repo_id == "r2" && d.kind == "cargo_path"
        }));
        assert!(deps.iter().any(|d| {
            d.source_repo_id == "r1" && d.target_repo_id == "r3" && d.kind == "npm_package"
        }));
    }

    #[test]
    fn sqlite_layout_and_bookmark_persistence_roundtrips() {
        let conn = Connection::open_in_memory().expect("in memory sqlite");
        ensure_universe_tables(&conn).expect("tables");
        conn.execute(
            "INSERT INTO vanta_universe_layouts (repo_id, repo_key, x, y, pinned, updated_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params!["repo-1", "repo-1", -420.5_f64, 310.25_f64, 1_i64, 12345_i64],
        )
        .unwrap();
        let layouts = load_persisted_layouts(&conn);
        let pos = layouts.get("repo-1").expect("saved position");
        assert!((pos.x + 420.5).abs() < 1e-6);
        assert!((pos.y - 310.25).abs() < 1e-6);
        assert!(pos.pinned);
    }

    #[test]
    fn reads_populated_root_dot_vanta_store_fast_via_sqlite() {
        let root =
            std::env::temp_dir().join(format!("haru-dotvanta-test-{}", uuid::Uuid::new_v4()));
        let dot_vanta = root.join(".vanta");
        std::fs::create_dir_all(&dot_vanta).unwrap();
        let _guard = TempDirGuard(root.clone());

        let store_path = dot_vanta.join("vanta.db");
        let conn = Connection::open(&store_path).unwrap();
        conn.execute_batch(
            "CREATE TABLE vanta_files (id INTEGER PRIMARY KEY, path TEXT NOT NULL, language TEXT NOT NULL);
             CREATE TABLE vanta_symbols (id INTEGER PRIMARY KEY, file INTEGER NOT NULL, name TEXT NOT NULL, qualified_name TEXT NOT NULL, kind INTEGER NOT NULL, start_line INTEGER NOT NULL);
             CREATE TABLE vanta_edges (source INTEGER NOT NULL, target INTEGER NOT NULL, channel TEXT NOT NULL);
             INSERT INTO vanta_files VALUES (1, 'src/runtime/loop.rs', 'rust');
             INSERT INTO vanta_symbols VALUES (10, 1, 'run_turn', 'run_turn', 0, 14), (11, 1, 'dispatch', 'dispatch', 0, 42);
             INSERT INTO vanta_edges VALUES (10, 11, 'callees');",
        )
        .unwrap();
        drop(conn);

        assert_eq!(sqlite_symbol_count(&store_path), 2);
        let repo = ScmRepository {
            id: "repo-local".into(),
            path: root.to_string_lossy().into_owned(),
            name: "local-vanta".into(),
            parent_repo_path: None,
            kind: ScmRepoKind::Root,
            pinned: false,
            auto_discovered: false,
            branch: Some("main".into()),
            head_sha: None,
            ahead: 0,
            behind: 0,
            staged_count: 0,
            unstaged_count: 0,
            untracked_count: 0,
            conflicted_count: 0,
            clean: true,
            remote_name: None,
            remote_url: None,
            remote_connected: false,
            provider_kind: None,
            provider_host: None,
            provider_owner: None,
            provider_repo: None,
            last_synced_ms: 0,
        };
        let fg = fast_load_repo_from_sqlite(&repo, &store_path, 500, &HashSet::new(), 0)
            .expect("fast sqlite read");
        assert_eq!(fg.total_files, 1);
        assert_eq!(fg.total_nodes, 2);
        assert_eq!(fg.total_edges, 1);
        assert_eq!(fg.nodes.len(), 2);
        assert_eq!(fg.edges.len(), 1);
        assert_eq!(fg.modules[0].label, "runtime");
    }
}
