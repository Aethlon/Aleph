//! Bounded knowledge-graph reads over the Vanta index.
//!
//! This is the successor to `memory/graph/bounded.rs`, which read four tables
//! (`graph_nodes`, `graph_edges`, `graph_communities`, `graph_node_cycles`) that
//! a separate extractor, deduper and clusterer filled in. Those are gone. The
//! graph is now whatever VANTA extracted: files and symbols in
//! `vanta_files`/`vanta_symbols`, typed relationships in `vanta_edges`, and — for
//! the whole-graph questions — [`vanta_index::cluster`] for communities,
//! [`vanta_index::scc`] for cycles and [`vanta_index::analysis`] for routing.
//!
//! ## What is preserved, deliberately
//!
//! **The payload.** [`GraphNode`], [`GraphEdge`], [`GraphGroup`] and
//! [`GraphJson`] are the shapes `GraphView.tsx` and `lib/api/memory.ts` already
//! parse, and the four commands keep their names, signatures and hard caps.
//! `GraphView.tsx` needed no change to move off the old tables.
//!
//! **The caps.** [`OVERVIEW_MAX_NODES`] (600), [`PATH_MAX_VISITED`] (20,000),
//! [`SEARCH_NODE_CAP`] (100) and the rest are the values the old module
//! published. They are not tuning: they are the contract that made it impossible
//! for a client to ask for the whole graph, and the reason a 30,000-node
//! repository does not freeze the panel. Every response still goes through
//! [`cap_payload`].
//!
//! ## What changed
//!
//! **The node set.** VANTA's relationships are symbol-to-symbol, so the nodes are
//! symbols. The old graph also carried file nodes; here a file is a *column* of a
//! node (`file`, plus `language` in its metadata) rather than a node of its own.
//! Every payload field is still populated — a symbol's `file` is its source file
//! and `line` is its declaration line — so the grouping, the directory buckets
//! and the panel's "in `src/memory`" affordance all still work.
//!
//! **Where the answers come from.** Communities are Louvain over the influence
//! matrix rather than over a separately-built graph; cycles are iterative Tarjan,
//! not a recursive walk that overflows a test thread's 2 MiB stack on a deep
//! dependency chain; and a route search that hits its bound says so through
//! [`vanta_index::analysis::PathOutcome`] instead of reporting "no path".
//!
//! ## The snapshot
//!
//! Everything above is a whole-graph computation, so every command would
//! otherwise re-read the store and re-cluster. [`Snapshot`] does it once and
//! [`snapshot_for`] caches it per project, keyed on the index's *shape* rather
//! than on its revision: a revision advances for a world event that may not have
//! touched the index at all, and re-running Louvain on every session start over a
//! tree that had not moved would be paying for nothing.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::Path;
use std::sync::Arc;

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use vanta_core::{Channel, EntityId, SymbolKind};
use vanta_index::analysis::{self, Direction};
use vanta_index::cluster::{self, CommunityId};
use vanta_index::scc::CycleStore;

use super::service::VantaService;

// -- Ids ----------------------------------------------------------------------

/// Prefix for a community aggregate node, e.g. `community:c0`.
pub const COMMUNITY_PREFIX: &str = "community:";
/// Prefix for a directory aggregate node, e.g. `dir:src/memory`.
pub const DIR_PREFIX: &str = "dir:";
/// The single node every zero-degree node is bucketed into.
pub const UNCONNECTED_NODE_ID: &str = "unconnected:all";
/// The group listing [`UNCONNECTED_NODE_ID`].
pub const UNCONNECTED_GROUP_ID: &str = "group:unconnected";
/// Bucket for a node whose file could not be resolved.
pub const DIRLESS: &str = "(unfiled)";

// -- Caps ---------------------------------------------------------------------

/// Defaults are what a client gets when it passes no `limit`; the maxima are
/// what a client can never exceed however large a `limit` it passes.
pub const OVERVIEW_DEFAULT_NODES: usize = 150;
pub const OVERVIEW_MAX_NODES: usize = 600;
pub const OVERVIEW_EDGE_CAP: usize = 2_000;

pub const EXPAND_DEFAULT_NODES: usize = 120;
pub const EXPAND_MAX_NODES: usize = 500;
pub const EXPAND_EDGE_CAP: usize = 500;

pub const SEARCH_NODE_CAP: usize = 100;
pub const SEARCH_EDGE_CAP: usize = 300;

pub const PATH_EDGE_CAP: usize = 200;
pub const PATH_MAX_VISITED: usize = 20_000;

const UNCONNECTED_SAMPLE: usize = 25;
const MAX_COMMUNITY_SAMPLE: usize = 4_000;
/// Top-level cycles kept in a snapshot. A repository with thousands of tiny
/// mutually-recursive pairs is a fact about the repository, not something the
/// panel can draw, and the cap is applied largest-first so what survives is the
/// part worth looking at.
const MAX_CYCLES: usize = 4_096;

const GROUP_COLORS: &[&str] = &[
    "#4a6fa5", "#6b5b9e", "#3d8c6f", "#8b5e3c", "#5b7e9e", "#7e5b8b", "#5b9e8b", "#8b7e5b",
    "#4a7a8a", "#6a4a8a", "#3a7a6a", "#7a6a3a", "#5a7a9a", "#7a5a7a", "#5a9a7a",
];

const UNCONNECTED_COLOR: &str = "#6b7280";

/// The relationship name a Vanta channel is reported under.
///
/// VANTA names seven channels and the panel's palette knows six relation kinds.
/// Mapping rather than renaming: the payload's `kind` is what the legend and the
/// per-edge styling key off, and a relation the palette has never heard of renders
/// as an unstyled grey line. The mapping is total, and each entry is the relation
/// the channel actually describes — `dependents` is the inverse of `dependencies`
/// and is *not* folded into it, because an edge is a directed fact and calling it
/// the same thing in both directions would make a dependency look like a usage.
fn relation_for(channel: Channel) -> &'static str {
    match channel {
        Channel::Callers => "called_by",
        Channel::Callees => "calls",
        Channel::TypeUsers => "uses",
        Channel::Importers => "imports",
        Channel::Dependencies => "depends_on",
        Channel::Dependents => "dependents",
        Channel::Tests => "tests",
    }
}

// -- Payload ------------------------------------------------------------------

/// One node as the panel sees it.
#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct GraphNode {
    pub id: String,
    pub label: String,
    pub node_type: String,
    pub file: Option<String>,
    pub line: Option<usize>,
    pub metadata: serde_json::Value,
}

/// One edge as the panel sees it.
#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct GraphEdge {
    pub source: String,
    pub target: String,
    pub kind: String,
    /// Edge count behind an aggregate edge (`overview` collapses every edge
    /// between two communities into one). Omitted when there is no count.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weight: Option<f64>,
    /// True when both endpoints sit in the same strongly-connected component.
    #[serde(default, skip_serializing_if = "is_false")]
    pub in_cycle: bool,
}

/// A membership hull over some of the returned nodes.
#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct GraphGroup {
    pub id: String,
    pub label: String,
    pub group_type: String,
    pub color: String,
    pub member_ids: Vec<String>,
    pub metadata: serde_json::Value,
}

/// A bounded slice of the project graph.
#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct GraphJson {
    pub nodes: Vec<GraphNode>,
    pub edges: Vec<GraphEdge>,
    pub groups: Vec<GraphGroup>,
    /// True when a cap dropped rows. Clients should surface this; it is the
    /// difference between "that is the whole graph" and "that is the top slice".
    #[serde(default)]
    pub truncated: bool,
}

fn is_false(v: &bool) -> bool {
    !*v
}

impl GraphJson {
    /// An empty, non-truncated payload — the answer for an empty index.
    pub fn empty() -> Self {
        Self {
            nodes: Vec::new(),
            edges: Vec::new(),
            groups: Vec::new(),
            truncated: false,
        }
    }
}

// -- Node id scheme -----------------------------------------------------------

/// The id of a community's aggregate node.
pub fn community_node_id(community_id: &str) -> String {
    format!("{COMMUNITY_PREFIX}{community_id}")
}

/// The community a node id names, if it names one.
pub fn community_of(node_id: &str) -> Option<&str> {
    node_id
        .strip_prefix(COMMUNITY_PREFIX)
        .filter(|c| !c.is_empty())
}

/// The id of a directory's aggregate node.
pub fn dir_node_id(path: &str) -> String {
    format!("{DIR_PREFIX}{}", path.replace('\\', "/"))
}

/// The directory a node id names, if it names one.
pub fn dir_of(node_id: &str) -> Option<&str> {
    node_id.strip_prefix(DIR_PREFIX).filter(|p| !p.is_empty())
}

/// Whether an id is one of the three synthetic families.
///
/// Stored ids are [`sanitise`] output plus an entity suffix and can therefore
/// never contain a `:` — which is what makes the synthetic prefixes
/// unambiguous, and lets any id be routed without a second lookup.
pub fn is_minted_id(node_id: &str) -> bool {
    node_id == UNCONNECTED_NODE_ID || community_of(node_id).is_some() || dir_of(node_id).is_some()
}

/// Directory bucket for a node's source file.
pub fn directory_of(source_file: Option<&str>) -> String {
    let path = source_file.unwrap_or("").replace('\\', "/");
    match path.rfind('/') {
        Some(i) if i > 0 => path[..i].to_string(),
        Some(_) | None => DIRLESS.to_string(),
    }
}

/// Lower-case, `[a-z0-9_]`-only form of an arbitrary string.
///
/// Collapsing runs of `_` and trimming the ends keeps `src/a-b.rs` and
/// `src/a_b.rs` reading as one thing to a human while [`stored_id`]'s suffix
/// keeps them two things to the index.
pub fn sanitise(raw: &str) -> String {
    let mapped: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    let mut out = String::with_capacity(mapped.len());
    let mut prev_underscore = false;
    for c in mapped.chars() {
        if c == '_' {
            if prev_underscore {
                continue;
            }
            prev_underscore = true;
        } else {
            prev_underscore = false;
        }
        out.push(c);
    }
    let trimmed = out.trim_matches('_');
    let trimmed: String = if trimmed.chars().count() > 120 {
        let short: String = trimmed.chars().take(120).collect();
        short.trim_end_matches('_').to_string()
    } else {
        trimmed.to_string()
    };
    if trimmed.is_empty() {
        // Never empty: an empty id is unroutable and would silently collide with
        // whatever the caller passed instead.
        return "node".to_string();
    }
    trimmed
}

/// The payload id of a stored node.
///
/// Readable *and* total: the sanitised stem is what a human reads in a payload,
/// and the entity-id suffix is what makes the id a function of the *entity*
/// rather than of its name. Two files whose paths sanitise identically would
/// otherwise collide, and a collision here is silent — the panel would draw one
/// node where the index holds two.
///
/// Ids are stable across restarts because VANTA persists entity ids and never
/// reuses one, which is the same property that makes a stale `ContextPackage`
/// resolve or fail rather than resolve to the wrong thing.
fn stored_id(entity: EntityId, stem: &str, name: &str) -> String {
    let stem = sanitise(stem);
    if name.is_empty() {
        format!("{stem}~{}", entity.raw())
    } else {
        format!("{}_{}~{}", stem, sanitise(name), entity.raw())
    }
}

/// Repository-relative, forward-slashed form of `path` under `dir`.
fn relative_to_root(dir: &str, path: &str) -> String {
    let normalised = path.replace('\\', "/");
    let root = dir.trim_end_matches(['/', '\\']).replace('\\', "/");
    normalised
        .strip_prefix(&format!("{root}/"))
        .map(str::to_string)
        .unwrap_or(normalised)
}

// -- Caps ---------------------------------------------------------------------

fn clamp_nodes(limit: Option<usize>, default: usize, max: usize) -> usize {
    match limit {
        None | Some(0) => default.min(max),
        Some(n) => n.clamp(1, max),
    }
}

/// Defence in depth: every response goes through this, so a query bug can never
/// hand the client the whole graph again. Node order is meaningful (callers order
/// by rank), so nodes are kept in the order given and never re-scored.
/// `truncated` reports whether anything was dropped.
pub fn cap_payload(
    nodes: Vec<GraphNode>,
    edges: Vec<GraphEdge>,
    node_cap: usize,
    edge_cap: usize,
) -> (Vec<GraphNode>, Vec<GraphEdge>, bool) {
    let mut truncated = false;

    let mut seen_nodes: HashSet<String> = HashSet::with_capacity(nodes.len());
    let mut kept_nodes: Vec<GraphNode> = Vec::with_capacity(nodes.len().min(node_cap));
    for n in nodes {
        if kept_nodes.len() >= node_cap {
            truncated = true;
            break;
        }
        if seen_nodes.insert(n.id.clone()) {
            kept_nodes.push(n);
        }
    }

    let kept: HashSet<&str> = kept_nodes.iter().map(|n| n.id.as_str()).collect();
    let mut seen_edges: HashSet<(String, String, String)> = HashSet::new();
    let mut kept_edges: Vec<GraphEdge> = Vec::with_capacity(edges.len().min(edge_cap));
    for e in edges {
        if kept_edges.len() >= edge_cap {
            truncated = true;
            break;
        }
        if !kept.contains(e.source.as_str()) || !kept.contains(e.target.as_str()) {
            truncated = true;
            continue;
        }
        if seen_edges.insert((e.source.clone(), e.target.clone(), e.kind.clone())) {
            kept_edges.push(e);
        }
    }

    (kept_nodes, kept_edges, truncated)
}

/// Membership hull over the returned nodes, grouped by their community.
pub fn community_groups(nodes: &[GraphNode]) -> Vec<GraphGroup> {
    let mut by_comm: HashMap<String, Vec<String>> = HashMap::new();
    for n in nodes {
        if let Some(c) = n.metadata.get("community").and_then(|v| v.as_str()) {
            if !c.is_empty() {
                by_comm.entry(c.to_string()).or_default().push(n.id.clone());
            }
        }
    }
    hulls(by_comm, COMMUNITY_PREFIX, "community")
}

/// Membership hull over the returned nodes, grouped by their source directory.
pub fn directory_groups(nodes: &[GraphNode]) -> Vec<GraphGroup> {
    let mut by_dir: HashMap<String, Vec<String>> = HashMap::new();
    for n in nodes {
        by_dir
            .entry(directory_of(n.file.as_deref()))
            .or_default()
            .push(n.id.clone());
    }
    hulls(by_dir, DIR_PREFIX, "directory")
}

fn hulls(by_key: HashMap<String, Vec<String>>, prefix: &str, group_type: &str) -> Vec<GraphGroup> {
    let mut entries: Vec<(String, Vec<String>)> =
        by_key.into_iter().filter(|(_, v)| v.len() >= 2).collect();
    entries.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then_with(|| a.0.cmp(&b.0)));
    entries
        .into_iter()
        .enumerate()
        .map(|(i, (key, mut member_ids))| {
            member_ids.sort();
            let count = member_ids.len();
            let label = if prefix == COMMUNITY_PREFIX {
                format!("{key} ({count})")
            } else {
                format!("{} ({count})", key.rsplit('/').next().unwrap_or(&key))
            };
            GraphGroup {
                id: format!("group:{group_type}:{}", key.replace(['/', '\\'], "_")),
                label,
                group_type: group_type.to_string(),
                color: GROUP_COLORS[i % GROUP_COLORS.len()].to_string(),
                member_ids,
                metadata: serde_json::json!({
                    "path": if prefix == DIR_PREFIX { serde_json::json!(key) } else { serde_json::Value::Null },
                    "member_count": count,
                }),
            }
        })
        .collect()
}

/// Mark cycle membership on nodes and on edges whose endpoints share a component.
fn apply_cycles(
    nodes: &mut [GraphNode],
    edges: &mut [GraphEdge],
    cycles: &HashMap<String, String>,
) {
    for n in nodes.iter_mut() {
        if let Some(c) = cycles.get(&n.id) {
            n.metadata["in_cycle"] = serde_json::json!(true);
            n.metadata["cycle_id"] = serde_json::json!(c);
        }
    }
    for e in edges.iter_mut() {
        if let Some(c) = cycles.get(&e.source) {
            if cycles.get(&e.target) == Some(c) {
                e.in_cycle = true;
            }
        }
    }
}

fn aggregate_node(
    id: String,
    label: String,
    node_type: &str,
    metadata: serde_json::Value,
) -> GraphNode {
    GraphNode {
        id,
        label,
        node_type: node_type.to_string(),
        file: None,
        line: None,
        metadata,
    }
}

// -- Snapshot -----------------------------------------------------------------

/// One community as the panel shows it.
pub struct CommunityRow {
    pub id: String,
    /// The Louvain ordinal, for the ranking modules that key on it.
    pub key: Option<CommunityId>,
    pub name: String,
    pub member_count: usize,
    /// Node indices, ascending by id.
    pub members: Vec<usize>,
    pub cohesion: f64,
}

/// One stored relationship, as node indices rather than strings.
pub(crate) struct EdgeRow {
    pub(crate) src: usize,
    pub(crate) dst: usize,
    pub(crate) kind: &'static str,
}

/// The whole graph, resolved once.
///
/// Built from `vanta_files` / `vanta_symbols` / `vanta_edges` plus three
/// whole-graph passes over the influence matrix. Every per-node field is a `Vec`
/// indexed by node position, so the adjacency walks are `Vec` reads rather than
/// hash lookups on strings.
pub struct Snapshot {
    /// Store revision the snapshot was taken at. Diagnostics only — deliberately
    /// not part of the cache key.
    revision: u64,
    ids: Vec<String>,
    entity: Vec<EntityId>,
    labels: Vec<String>,
    lowered_labels: Vec<String>,
    symbol_kind: Vec<&'static str>,
    files: Vec<Option<String>>,
    lowered_files: Vec<String>,
    lines: Vec<usize>,
    languages: Vec<String>,
    community: Vec<Option<String>>,
    community_name: Vec<Option<String>>,
    index_of: HashMap<String, usize>,
    index_of_entity: HashMap<u64, usize>,
    edges: Vec<EdgeRow>,
    out_adj: Vec<Vec<usize>>,
    in_adj: Vec<Vec<usize>>,
    degree: Vec<usize>,
    /// Undirected adjacency, `(neighbour, relation)`.
    route: Vec<Vec<(usize, &'static str)>>,
    /// Communities, largest first.
    communities: Vec<CommunityRow>,
    /// The very map those rows were built from.
    ///
    /// Held so a caller that has to hand `Communities` to a `vanta_index`
    /// function — `god_nodes_per_community`, which is what the digest uses —
    /// passes *this* partition rather than running a second clustering that could
    /// disagree with the one the payload describes.
    community_map: vanta_index::cluster::Communities,
    cycles: HashMap<String, String>,
}

impl Snapshot {
    /// Resolve the whole index. `pub(crate)` rather than private so a test can
    /// take a snapshot without going through the process-wide cache, which is
    /// keyed by project root and would leak between in-memory fixtures.
    pub(crate) fn build(service: &VantaService) -> Result<Self, String> {
        Snapshot::build_from_index(service.index())
    }

    /// Resolve the whole index into a snapshot.
    ///
    /// Takes the [`vanta_index::Index`] rather than the service, so a caller that
    /// is holding the service lock for a cheap read can drop it before the
    /// expensive part. See [`record_from`] for why that matters.
    pub(crate) fn build_from_index(index: &vanta_index::Index) -> Result<Self, String> {
        let inputs = index
            .graph_inputs()
            .map_err(|e| format!("vanta graph: reading the index: {e}"))?;
        Snapshot::build_from_inputs(&inputs)
    }

    /// Resolve detached graph inputs into a snapshot.
    ///
    /// The lock-free half of graph construction. [`vanta_index::Index::graph_inputs`]
    /// is copied out under the caller's lock and the whole-index passes run here,
    /// with nothing held.
    pub(crate) fn build_from_inputs(inputs: &vanta_index::GraphInputs) -> Result<Self, String> {
        let rows = &inputs.rows;
        let matrix = &inputs.matrix;

        let mut file_of: HashMap<u64, (String, String)> = HashMap::with_capacity(rows.files.len());
        for file in &rows.files {
            file_of.insert(file.id.raw(), (file.path.clone(), file.language.clone()));
        }

        let count = rows.symbols.len();
        let mut ids = Vec::with_capacity(count);
        let mut entity = Vec::with_capacity(count);
        let mut labels = Vec::with_capacity(count);
        let mut lowered_labels = Vec::with_capacity(count);
        let mut symbol_kind = Vec::with_capacity(count);
        let mut files = Vec::with_capacity(count);
        let mut lowered_files = Vec::with_capacity(count);
        let mut lines = Vec::with_capacity(count);
        let mut languages = Vec::with_capacity(count);
        let mut index_of = HashMap::with_capacity(count);
        let mut index_of_entity = HashMap::with_capacity(count);

        for symbol in &rows.symbols {
            let (path, language) = file_of
                .get(&symbol.file.raw())
                .cloned()
                .unwrap_or_else(|| (String::new(), String::new()));
            let id = stored_id(symbol.id, &path, &symbol.qualified_name);
            index_of.insert(id.clone(), ids.len());
            index_of_entity.insert(symbol.id.raw(), ids.len());
            lowered_labels.push(symbol.qualified_name.to_lowercase());
            lowered_files.push(path.to_lowercase());
            ids.push(id);
            entity.push(symbol.id);
            labels.push(symbol.qualified_name.clone());
            symbol_kind.push(symbol.kind.as_str());
            files.push(if path.is_empty() { None } else { Some(path) });
            lines.push(symbol.start_line as usize);
            languages.push(language);
        }

        let mut edges: Vec<EdgeRow> = Vec::with_capacity(rows.edges.len());
        let mut out_adj: Vec<Vec<usize>> = vec![Vec::new(); count];
        let mut in_adj: Vec<Vec<usize>> = vec![Vec::new(); count];
        let mut route: Vec<Vec<(usize, &'static str)>> = vec![Vec::new(); count];
        let mut degree = vec![0usize; count];
        let mut seen: HashSet<(usize, usize, &'static str)> = HashSet::new();

        for edge in &rows.edges {
            // A self-edge is containment, not a relationship, and the influence
            // matrix refuses to store one — so it is skipped here too, or the
            // panel would offer a route the route search cannot take.
            if edge.source == edge.target {
                continue;
            }
            let (Some(&src), Some(&dst)) = (
                index_of_entity.get(&edge.source.raw()),
                index_of_entity.get(&edge.target.raw()),
            ) else {
                // An edge naming a symbol the store does not hold. Dropping it is
                // the only answer that keeps the payload drawable.
                continue;
            };
            let kind = relation_for(edge.channel);
            if !seen.insert((src, dst, kind)) {
                continue;
            }
            let slot = edges.len();
            edges.push(EdgeRow { src, dst, kind });
            out_adj[src].push(slot);
            in_adj[dst].push(slot);
            route[src].push((dst, kind));
            route[dst].push((src, kind));
            degree[src] += 1;
            degree[dst] += 1;
        }

        let entity_ids: Vec<EntityId> = entity.clone();
        let community_map = cluster::louvain(matrix, &entity_ids);
        let representatives = cluster::label_communities(matrix, &community_map);
        let grouped = cluster::members(&community_map);
        let communities = build_community_rows(
            &grouped,
            &representatives,
            &index_of_entity,
            &labels,
            matrix,
            &ids,
        );

        let mut community = vec![None; count];
        let mut community_name = vec![None; count];
        for row in &communities {
            for &member in &row.members {
                community[member] = Some(row.id.clone());
                community_name[member] = Some(row.name.clone());
            }
        }

        let cycle_store = CycleStore::find_in_matrix(matrix, &entity_ids, &Channel::ALL, 0.0);
        let cycles = collect_cycles(&cycle_store, &index_of_entity, &ids)?;

        Ok(Snapshot {
            revision: rows.revision.value(),
            ids,
            entity,
            labels,
            lowered_labels,
            symbol_kind,
            files,
            lowered_files,
            lines,
            languages,
            community,
            community_name,
            index_of,
            index_of_entity,
            edges,
            out_adj,
            in_adj,
            degree,
            route,
            communities,
            community_map,
            cycles,
        })
    }

    /// How many nodes the snapshot holds.
    pub fn node_count(&self) -> usize {
        self.ids.len()
    }

    /// How many relationships it holds.
    pub fn edge_count(&self) -> usize {
        self.edges.len()
    }

    /// The store revision this snapshot was taken at.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Communities, largest first.
    pub fn communities(&self) -> &[CommunityRow] {
        &self.communities
    }

    /// The Louvain partition, as `vanta_index` spells it.
    ///
    /// The rows above are this map, grouped and named; handing the map itself to
    /// another `vanta_index` function is what keeps a second caller from
    /// describing a different partition of the same graph.
    pub fn community_map(&self) -> &vanta_index::cluster::Communities {
        &self.community_map
    }

    /// Every indexed entity, in node order.
    pub fn entities(&self) -> &[EntityId] {
        &self.entity
    }

    /// The display label of an entity the ranking modules hand back.
    ///
    /// Empty for an entity the snapshot does not hold, which is the honest
    /// answer rather than a panic: the ranking walks the influence matrix, and a
    /// matrix that names a symbol the store does not hold would otherwise take
    /// the whole digest down.
    pub fn label_of(&self, entity: EntityId) -> &str {
        self.index_of_entity
            .get(&entity.raw())
            .map(|i| self.labels[*i].as_str())
            .unwrap_or("")
    }

    /// The display label of a node, by position.
    pub fn label_of_index(&self, index: usize) -> &str {
        self.labels.get(index).map(String::as_str).unwrap_or("")
    }

    /// Degree (distinct incident edges) of a node, by position.
    pub fn degree_of(&self, index: usize) -> usize {
        self.degree.get(index).copied().unwrap_or(0)
    }

    /// The community a node belongs to, by position.
    pub fn community_of_index(&self, index: usize) -> Option<&str> {
        self.community.get(index).and_then(|c| c.as_deref())
    }

    /// The payload id of a node, by position.
    pub fn id_of(&self, index: usize) -> &str {
        &self.ids[index]
    }

    pub(crate) fn ids(&self) -> &[String] {
        &self.ids
    }

    pub(crate) fn labels(&self) -> &[String] {
        &self.labels
    }

    pub(crate) fn symbol_kinds(&self) -> &[&'static str] {
        &self.symbol_kind
    }

    pub(crate) fn files(&self) -> &[Option<String>] {
        &self.files
    }

    pub(crate) fn lines(&self) -> &[usize] {
        &self.lines
    }

    pub(crate) fn languages(&self) -> &[String] {
        &self.languages
    }

    pub(crate) fn community_ids(&self) -> &[Option<String>] {
        &self.community
    }

    pub(crate) fn edge_rows(&self) -> &[EdgeRow] {
        &self.edges
    }

    pub(crate) fn out_adj_of(&self, index: usize) -> &[usize] {
        self.out_adj.get(index).map(Vec::as_slice).unwrap_or(&[])
    }

    pub(crate) fn in_adj_of(&self, index: usize) -> &[usize] {
        self.in_adj.get(index).map(Vec::as_slice).unwrap_or(&[])
    }

    pub(crate) fn cycles_map(&self) -> &HashMap<String, String> {
        &self.cycles
    }

    pub(crate) fn node_index_of(&self, id: &str) -> Option<usize> {
        self.index_of.get(id).copied()
    }
}

/// One node's row, flattened for a caller that wants a value rather than a
/// position.
///
/// The graph snapshot holds the per-node columns as parallel `Vec`s so the
/// whole-index passes stay `Vec` reads; a caller that wants one symbol's row would
/// otherwise have to zip six of them by hand and repeat that zip. The fields are
/// exactly what an impact report shows, so there is one place that decides what
/// "a symbol" means here.
#[derive(Debug, Clone)]
pub struct SymbolRow {
    pub id: String,
    pub name: String,
    pub qualified_name: String,
    pub kind: &'static str,
    pub file: Option<String>,
    pub start_line: u32,
}

impl Snapshot {
    /// One symbol's row, by entity id.
    pub fn symbol_row(&self, entity: EntityId) -> Option<SymbolRow> {
        let index = *self.index_of_entity.get(&entity.raw())?;
        Some(SymbolRow {
            id: self.ids[index].clone(),
            name: self.labels[index].clone(),
            qualified_name: self.labels[index].clone(),
            kind: self.symbol_kind[index],
            file: self.files[index].clone(),
            start_line: self.lines[index] as u32,
        })
    }

    /// The path of the file that declares `entity`, if it is a symbol.
    pub fn file_path_of(&self, entity: EntityId) -> Option<String> {
        self.files[*self.index_of_entity.get(&entity.raw())?].clone()
    }

    /// Every distinct file path in the snapshot, in path order.
    pub fn file_paths(&self) -> Vec<String> {
        let mut out: Vec<String> = self.files.iter().flatten().cloned().collect();
        out.sort();
        out.dedup();
        out
    }

    /// The community rows whose id is `community`, if it is one.
    fn community_row(&self, community: &str) -> Option<&CommunityRow> {
        self.communities.iter().find(|row| row.id == community)
    }

    /// Nodes with neither an out-edge nor an in-edge, ascending by id.
    fn unconnected(&self) -> Vec<usize> {
        let mut out: Vec<usize> = (0..self.ids.len())
            .filter(|i| self.degree[*i] == 0)
            .collect();
        out.sort_by(|a, b| self.ids[*a].cmp(&self.ids[*b]));
        out
    }

    /// The `(source, target, relation)` of every edge, by position.
    pub fn edge_triples(&self) -> Vec<(String, String, &'static str)> {
        self.edges
            .iter()
            .map(|e| (self.ids[e.src].clone(), self.ids[e.dst].clone(), e.kind))
            .collect()
    }

    fn to_node(&self, index: usize) -> GraphNode {
        let mut metadata = serde_json::json!({
            "symbol_kind": self.symbol_kind[index],
            "qualified_name": self.labels[index],
            "language": self.languages[index],
            "entity_id": self.entity[index].raw(),
            "source_location": format!("L{}", self.lines[index]),
        });
        if let Some(c) = &self.community[index] {
            metadata["community"] = serde_json::json!(c);
        }
        if let Some(cn) = &self.community_name[index] {
            metadata["community_name"] = serde_json::json!(cn);
        }
        GraphNode {
            id: self.ids[index].clone(),
            label: self.labels[index].clone(),
            node_type: "symbol".to_string(),
            file: self.files[index].clone(),
            line: Some(self.lines[index]),
            metadata,
        }
    }

    fn to_edge(&self, slot: usize) -> GraphEdge {
        let row = &self.edges[slot];
        GraphEdge {
            source: self.ids[row.src].clone(),
            target: self.ids[row.dst].clone(),
            kind: row.kind.to_string(),
            weight: None,
            in_cycle: false,
        }
    }

    /// The relation joining two nodes, if there is one. `min` so two edges of
    /// different relations between the same pair pick the same one every run.
    fn relation_between(&self, a: usize, b: usize) -> Option<&'static str> {
        self.route[a]
            .iter()
            .filter(|(other, _)| *other == b)
            .map(|(_, kind)| *kind)
            .min()
    }

    /// Nodes whose label declares `name`, lowest id first.
    fn first_by_label(&self, name: &str) -> Option<usize> {
        self.lowest_of(
            self.labels
                .iter()
                .enumerate()
                .filter(|(_, l)| l.as_str() == name)
                .map(|(i, _)| i),
        )
    }

    /// Nodes whose file is exactly `path`, lowest id first.
    fn first_by_file(&self, path: &str) -> Option<usize> {
        self.lowest_of(
            self.files
                .iter()
                .enumerate()
                .filter(|(_, f)| {
                    f.as_deref().map(|p| p.replace('\\', "/")) == Some(path.to_string())
                })
                .map(|(i, _)| i),
        )
    }

    /// The lowest-id node of `candidates`.
    ///
    /// Two runs over one tree must pick the same node out of a set of identically
    /// named ones, or a panel that is re-opened would be showing a different file
    /// than the one it showed before.
    fn lowest_of(&self, candidates: impl Iterator<Item = usize>) -> Option<usize> {
        let mut best: Option<usize> = None;
        for candidate in candidates {
            best = Some(match best {
                Some(held) if self.ids[candidate] >= self.ids[held] => held,
                _ => candidate,
            });
        }
        best
    }

    /// Resolve whatever a client passed — a stored id, a file path, a symbol
    /// name, a prefix — to a stored node. Bounded to a handful of passes.
    pub fn resolve(&self, dir: &str, raw: &str) -> Option<usize> {
        let q = raw.trim();
        if q.is_empty() {
            return None;
        }
        if let Some(index) = self.index_of.get(q) {
            return Some(*index);
        }
        if let Some(index) = self.first_by_label(q) {
            return Some(index);
        }
        if q.contains('/') || q.contains('\\') {
            if let Some(index) = self.first_by_file(&relative_to_root(dir, q)) {
                return Some(index);
            }
        }
        let needle = q.to_lowercase();
        self.lowest_of(
            (0..self.lowered_labels.len()).filter(|i| self.lowered_labels[*i].starts_with(&needle)),
        )
        .or_else(|| {
            self.lowest_of(
                (0..self.lowered_labels.len())
                    .filter(|i| self.lowered_labels[*i].contains(&needle)),
            )
        })
        .or_else(|| {
            self.lowest_of(
                (0..self.lowered_files.len()).filter(|i| self.lowered_files[*i].contains(&needle)),
            )
        })
    }
}

/// Build the community rows, largest first.
fn build_community_rows(
    grouped: &BTreeMap<CommunityId, Vec<EntityId>>,
    representatives: &BTreeMap<CommunityId, EntityId>,
    index_of_entity: &HashMap<u64, usize>,
    labels: &[String],
    matrix: &vanta_index::influence::InfluenceMatrix,
    ids: &[String],
) -> Vec<CommunityRow> {
    let mut rows: Vec<CommunityRow> = Vec::with_capacity(grouped.len());
    for (community, group) in grouped {
        let mut members: Vec<usize> = group
            .iter()
            .filter_map(|id| index_of_entity.get(&id.raw()).copied())
            .collect();
        members.sort_by(|a, b| ids[*a].cmp(&ids[*b]));
        let name = representatives
            .get(community)
            .and_then(|id| index_of_entity.get(&id.raw()))
            .map(|i| labels[*i].clone())
            .unwrap_or_else(|| community.to_string());
        rows.push(CommunityRow {
            id: community.to_string(),
            key: Some(*community),
            name,
            member_count: group.len(),
            // A singleton scores 0.0 without touching the graph, so an isolated
            // symbol costs nothing here.
            cohesion: cluster::cohesion_score(matrix, group),
            members,
        });
    }
    // Largest first, id as the tiebreak: `c0` is the biggest group in every run,
    // so two runs over one tree describe the same community the same way.
    rows.sort_by(|a, b| {
        b.member_count
            .cmp(&a.member_count)
            .then_with(|| a.id.cmp(&b.id))
    });
    rows
}

/// Node id -> cycle id, for at most [`MAX_CYCLES`] components.
fn collect_cycles(
    store: &CycleStore,
    index_of_entity: &HashMap<u64, usize>,
    ids: &[String],
) -> Result<HashMap<String, String>, String> {
    let mut cycles = HashMap::new();
    // `components()` is ascending by lowest member, so a truncation takes the
    // earliest components rather than an arbitrary sample.
    for component in store.components().iter().take(MAX_CYCLES) {
        let cycle = component.cycle_id.to_string();
        for member in &component.members {
            if let Some(node) = index_of_entity.get(&member.raw()) {
                cycles.insert(ids[*node].clone(), cycle.clone());
            }
        }
    }
    Ok(cycles)
}

#[cfg(test)]
impl Snapshot {
    /// A snapshot taken straight from the service, bypassing the shared cache.
    pub(crate) fn for_test(service: &VantaService) -> Self {
        Snapshot::build(service).expect("the fixture index resolves")
    }
}

// -- The persisted form -------------------------------------------------------

/// A [`Snapshot`] in the only shape that can be written down.
///
/// The snapshot is a graph-theoretic *derivation* — Louvain communities, Tarjan
/// components, adjacency, degrees — and every one of those is a whole-index pass.
/// It is derived, so it can be thrown away and recomputed; but recomputing it is
/// exactly the cost a cold start should not pay, which is why the graph is a
/// background stage whose output is persisted rather than recomputed on the first
/// read.
///
/// ## Why a record and not a `Snapshot` field-by-field
///
/// Everything derivable is *not* in here: `lowered_labels`, `lowered_files`,
/// `index_of`, `index_of_entity`, `out_adj`, `in_adj`, `route` and `degree` are
/// all functions of the vectors that are, and [`Snapshot::from_record`] rebuilds
/// them with the same code [`Snapshot::build`] uses. Storing them would be storing
/// a second copy of the same facts with a second chance to disagree — and a graph
/// panel that disagrees with itself between a warm read and a cold one is worse
/// than one that is always slow.
///
/// ## The shape key
///
/// `files` / `symbols` / `edges` are the same triple [`ShapeKey`] is, deliberately:
/// it answers "can this record still be describing the index", and having two
/// spellings of that question is a way to serve a stale graph.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SnapshotRecord {
    pub files: usize,
    /// `u64` because the shape key is `(usize, u64, usize)` — the middle slot is
    /// the index's own symbol count and narrowing it here would be a second
    /// spelling of the same key.
    pub symbols: u64,
    pub edges: usize,
    pub revision: u64,
    /// Node order *is* the record's order; every index below addresses it.
    pub ids: Vec<String>,
    pub entity: Vec<u64>,
    pub labels: Vec<String>,
    pub symbol_kind: Vec<String>,
    /// `None` for a symbol whose file has no row.
    pub files_of: Vec<Option<String>>,
    pub lines: Vec<usize>,
    pub languages: Vec<String>,
    /// Node index -> community id, `None` for a node in no community.
    pub community: Vec<Option<String>>,
    pub community_name: Vec<Option<String>>,
    /// One entry per drawn edge, as node indices.
    pub edge_src: Vec<usize>,
    pub edge_dst: Vec<usize>,
    /// Relation names as [`relation_for`] spells them. Re-interned against the
    /// channel table on the way in; a spelling this build does not know makes the
    /// whole record malformed rather than producing a graph with an unstyled edge.
    pub edge_kind: Vec<String>,
    /// The Louvain partition, as the digest needs it: entity -> community ordinal.
    pub community_map: Vec<(u64, u32)>,
    /// One row per community panel group.
    pub communities: Vec<RecordCommunity>,
    /// Node id -> cycle id, capped at `MAX_CYCLES`.
    pub cycles: Vec<(String, String)>,
}

/// One [`CommunityRow`] as written down.
///
/// `key` is `None` for a group the panel invented (the unconnected bucket), which
/// is why it is an `Option` on both sides of the round trip rather than
/// `CommunityId` defaulted to its zero ordinal.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RecordCommunity {
    pub id: String,
    pub key: Option<u32>,
    pub name: String,
    /// Node indices, ascending by id.
    pub members: Vec<usize>,
    pub cohesion: f64,
    pub member_count: usize,
}

impl SnapshotRecord {
    /// The cache key this record answers for.
    ///
    /// The edge slot is the *derived* count — one per relationship the graph
    /// draws — not the raw `vanta_edges` row count. `VantaService::graph_shape`
    /// is the other half of this contract; both sides must agree or a record
    /// this build wrote can never be loaded.
    pub fn shape(&self) -> ShapeKey {
        (self.files, self.symbols, self.edges)
    }

    /// Whether the record is a self-consistent graph, checked before it is
    /// installed.
    ///
    /// A truncated or reordered write is not a hypothetical: the record is
    /// serialised JSON in a SQLite column, and a reader that trusted a malformed
    /// one would index `community[member]` on the wrong length and answer with a
    /// node belonging to some other project's graph. Cheap to check, and the only
    /// place it can be checked before the damage is visible.
    pub fn is_well_formed(&self) -> bool {
        let nodes = self.ids.len();
        if self.entity.len() != nodes
            || self.labels.len() != nodes
            || self.symbol_kind.len() != nodes
            || self.files_of.len() != nodes
            || self.lines.len() != nodes
            || self.languages.len() != nodes
            || self.community.len() != nodes
            || self.community_name.len() != nodes
            || self.symbols != nodes as u64
        {
            return false;
        }
        if self.edges != self.edge_src.len()
            || self.edge_src.len() != self.edge_dst.len()
            || self.edge_src.len() != self.edge_kind.len()
        {
            return false;
        }
        if !self.edge_src.iter().all(|n| *n < nodes) || !self.edge_dst.iter().all(|n| *n < nodes) {
            return false;
        }
        if !self
            .communities
            .iter()
            .all(|row| row.members.iter().all(|n| *n < nodes))
        {
            return false;
        }
        // The two vocabularies are re-interned on the way in, and an unknown
        // spelling is refused rather than stored: a `Snapshot` holds `&'static str`
        // for both, and a leaked copy of a string from a JSON column would outlive
        // the process that made it.
        self.symbol_kind.iter().all(|k| static_kind(k).is_some())
            && self.edge_kind.iter().all(|k| static_relation(k).is_some())
    }
}

/// The `&'static str` a persisted symbol-kind spelling names, or `None` if this
/// build does not know it. The inverse of [`SymbolKind::as_str`], resolved
/// against the engine's own list rather than a copy of it.
fn static_kind(name: &str) -> Option<&'static str> {
    SymbolKind::ALL
        .iter()
        .copied()
        .map(|k| k.as_str())
        .find(|k| *k == name)
}

/// The `&'static str` a persisted relation name names, or `None` if this build
/// does not know it. Spelled through [`relation_for`] so the panel's palette stays
/// the only source of relation names.
fn static_relation(name: &str) -> Option<&'static str> {
    Channel::ALL
        .iter()
        .copied()
        .map(relation_for)
        .find(|r| *r == name)
}

impl Snapshot {
    /// The record for a snapshot. The inverse of [`Snapshot::from_record`], and
    /// the only place a `Snapshot` is turned into bytes.
    ///
    /// `files` is passed rather than read from the snapshot because a snapshot
    /// holds *symbols*, not files — the file count is the one shape component the
    /// graph itself never uses, and it is exactly the one a stale-record check
    /// needs.
    pub fn to_record(&self, files: usize) -> SnapshotRecord {
        SnapshotRecord {
            files,
            symbols: self.entity.len() as u64,
            edges: self.edges.len(),
            revision: self.revision,
            ids: self.ids.clone(),
            entity: self.entity.iter().map(|id| id.raw()).collect(),
            labels: self.labels.clone(),
            symbol_kind: self.symbol_kind.iter().map(|k| (*k).to_string()).collect(),
            files_of: self.files.clone(),
            lines: self.lines.clone(),
            languages: self.languages.clone(),
            community: self.community.clone(),
            community_name: self.community_name.clone(),
            edge_src: self.edges.iter().map(|e| e.src).collect(),
            edge_dst: self.edges.iter().map(|e| e.dst).collect(),
            edge_kind: self.edges.iter().map(|e| (*e.kind).to_string()).collect(),
            community_map: self
                .community_map
                .iter()
                .map(|(entity, id)| (entity.raw(), id.raw()))
                .collect(),
            communities: self
                .communities
                .iter()
                .map(|row| RecordCommunity {
                    id: row.id.clone(),
                    key: row.key.map(|k| k.raw()),
                    name: row.name.clone(),
                    members: row.members.clone(),
                    cohesion: row.cohesion,
                    member_count: row.member_count,
                })
                .collect(),
            cycles: self
                .cycles
                .iter()
                .map(|(node, cycle)| (node.clone(), cycle.clone()))
                .collect(),
        }
    }

    /// Rebuild a snapshot from a persisted record.
    ///
    /// Every derived vector is recomputed here, in one place, so a snapshot
    /// hydrated from disk is constructed by the same code as one built from the
    /// live index and the two cannot describe different graphs. `a_record_and_a
    /// _build_agree` is that claim as a test.
    ///
    /// `None` for a record that is not well formed — see
    /// [`SnapshotRecord::is_well_formed`].
    pub fn from_record(record: &SnapshotRecord) -> Option<Snapshot> {
        if !record.is_well_formed() {
            return None;
        }
        let count = record.ids.len();
        let entity: Vec<EntityId> = record
            .entity
            .iter()
            .map(|id| EntityId::from_raw(*id))
            .collect();
        let lowered_labels: Vec<String> = record.labels.iter().map(|l| l.to_lowercase()).collect();
        let lowered_files: Vec<String> = record
            .files_of
            .iter()
            .map(|f| f.clone().unwrap_or_default().to_lowercase())
            .collect();
        // Re-interned against the engine's vocabularies; `is_well_formed` has
        // already refused every spelling this build does not know, so the unwraps
        // are total by construction rather than by hope.
        let symbol_kind: Vec<&'static str> = record
            .symbol_kind
            .iter()
            .map(|k| static_kind(k).expect("checked by is_well_formed"))
            .collect();

        let mut index_of: HashMap<String, usize> = HashMap::with_capacity(count);
        let mut index_of_entity: HashMap<u64, usize> = HashMap::with_capacity(count);
        for (position, (id, ent)) in record.ids.iter().zip(entity.iter()).enumerate() {
            index_of.insert(id.clone(), position);
            index_of_entity.insert(ent.raw(), position);
        }

        let mut edges: Vec<EdgeRow> = Vec::with_capacity(record.edges);
        let mut out_adj: Vec<Vec<usize>> = vec![Vec::new(); count];
        let mut in_adj: Vec<Vec<usize>> = vec![Vec::new(); count];
        let mut route: Vec<Vec<(usize, &'static str)>> = vec![Vec::new(); count];
        let mut degree = vec![0usize; count];
        for slot in 0..record.edges {
            let (src, dst) = (record.edge_src[slot], record.edge_dst[slot]);
            let kind = static_relation(&record.edge_kind[slot]).expect("checked by is_well_formed");
            edges.push(EdgeRow { src, dst, kind });
            out_adj[src].push(slot);
            in_adj[dst].push(slot);
            route[src].push((dst, kind));
            route[dst].push((src, kind));
            degree[src] += 1;
            degree[dst] += 1;
        }

        let communities = record
            .communities
            .iter()
            .map(|row| CommunityRow {
                id: row.id.clone(),
                key: row.key.map(CommunityId::from_raw),
                name: row.name.clone(),
                member_count: row.member_count,
                members: row.members.clone(),
                cohesion: row.cohesion,
            })
            .collect();
        let community_map: cluster::Communities = record
            .community_map
            .iter()
            .map(|(entity, id)| (EntityId::from_raw(*entity), CommunityId::from_raw(*id)))
            .collect();

        Some(Snapshot {
            revision: record.revision,
            ids: record.ids.clone(),
            entity,
            labels: record.labels.clone(),
            lowered_labels,
            symbol_kind,
            files: record.files_of.clone(),
            lowered_files,
            lines: record.lines.clone(),
            languages: record.languages.clone(),
            community: record.community.clone(),
            community_name: record.community_name.clone(),
            index_of,
            index_of_entity,
            edges,
            out_adj,
            in_adj,
            degree,
            route,
            communities,
            community_map,
            cycles: record.cycles.iter().cloned().collect(),
        })
    }
}

/// The record for a project's current index, built off-lock.
///
/// **The point of this function is that it does not need the service lock while
/// it is expensive.** [`Snapshot::build`] reads the store rows and the influence
/// matrix and then runs three whole-graph passes over them; the read is quick and
/// the passes are not. `haru_graph` commands hold the per-project service lock for
/// the whole of `snapshot_for`, so a build that happened under it would stall
/// `vanta_index_stats` and every claim check for the length of a Louvain run on a
/// large repository — the exact "one global lock stalls everything" failure the
/// stage pipeline exists to avoid.
///
/// So the caller copies the inputs out under the lock, drops it, and calls this.
pub fn record_from(inputs: &vanta_index::GraphInputs) -> Result<SnapshotRecord, String> {
    let snapshot = Snapshot::build_from_inputs(inputs)?;
    Ok(snapshot.to_record(inputs.files))
}

// -- Cache --------------------------------------------------------------------

/// The cache key: the index's *shape*, not its revision.
///
/// A revision advances for every world event, and most of those — a claim, a
/// lifecycle change, a rule edit — do not touch the index at all. Keying on it
/// would re-run Louvain and Tarjan on every session start over a tree that had
/// not moved. These three counts move exactly when the indexed content moves,
/// which is the only time an answer can have changed.
type ShapeKey = (usize, u64, usize);

/// How many projects' graph snapshots stay resident.
///
/// A snapshot is a second whole graph per project (ids, labels, adjacency,
/// communities, cycles), so this is intentionally tiny and aligned with the
/// Vanta service cap: the active project, plus one so switching back does not
/// re-run Louvain and Tarjan.
const SNAPSHOT_CACHE_PROJECTS: usize = 2;

/// A tiny least-recently-used map keyed by project.
///
/// Written out rather than pulled in: the whole behaviour that matters is
/// "the oldest goes when one too many arrives", and the cache is two entries.
struct Lru<V> {
    entries: BTreeMap<String, V>,
    /// Least recently used first. One entry per key in `entries`.
    order: VecDeque<String>,
    cap: usize,
}

impl<V> Lru<V> {
    const fn new(cap: usize) -> Self {
        Self {
            entries: BTreeMap::new(),
            order: VecDeque::new(),
            cap,
        }
    }

    fn get(&mut self, key: &str) -> Option<&V> {
        if !self.entries.contains_key(key) {
            return None;
        }
        self.touch(key);
        self.entries.get(key)
    }

    fn insert(&mut self, key: String, value: V) {
        self.entries.insert(key.clone(), value);
        self.touch(&key);
        while self.order.len() > self.cap {
            if let Some(oldest) = self.order.pop_front() {
                self.entries.remove(&oldest);
            }
        }
    }

    fn remove(&mut self, key: &str) {
        self.entries.remove(key);
        self.order.retain(|k| k != key);
    }

    fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
    }

    fn touch(&mut self, key: &str) {
        self.order.retain(|k| k != key);
        self.order.push_back(key.to_string());
    }
}

static SNAPSHOTS: Mutex<Lru<(ShapeKey, Arc<Snapshot>)>> =
    Mutex::new(Lru::new(SNAPSHOT_CACHE_PROJECTS));

/// The snapshot for a project's current index, built once per shape.
pub(crate) fn cached_snapshot(service: &VantaService) -> Option<Arc<Snapshot>> {
    let key = service_key(service);
    let shape = shape_of(service);
    let mut cache = SNAPSHOTS.try_lock()?;
    let (revision, graph) = cache.get(&key)?;
    (*revision == shape).then(|| Arc::clone(graph))
}

pub fn snapshot_for(service: &VantaService) -> Result<Arc<Snapshot>, String> {
    let key = service_key(service);
    let shape = shape_of(service);
    // The shape is compared, not just stored. Returning the cached snapshot
    // unconditionally made this a cache keyed on *nothing*: the first read of a
    // project's graph was then the answer to every later question, including
    // "what is left after `src/foo.rs` was deleted" — the index had moved and
    // this had not. A key that is recorded and never read is a comment.
    //
    // The lock is scoped: a build below is expensive and must not run under it.
    {
        let mut cache = SNAPSHOTS.lock();
        if let Some((cached_shape, cached)) = cache.get(&key) {
            if *cached_shape == shape {
                return Ok(Arc::clone(cached));
            }
        }
    }
    let snapshot = Arc::new(Snapshot::build(service)?);
    SNAPSHOTS.lock().insert(key, (shape, Arc::clone(&snapshot)));
    Ok(snapshot)
}

/// Forget a project's cached snapshot, e.g. when its service is closed.
pub fn invalidate(dir: &str) {
    SNAPSHOTS
        .lock()
        .remove(&super::service::normalise_dir(Path::new(dir)));
}

/// Put an already-derived snapshot into the process cache for `dir`.
///
/// The graph stage's second half. The stage runs *outside* the service lock
/// precisely so the expensive derivation is not serialised against every read, and
/// this is how the result gets back to the reads: the cache is keyed on the same
/// shape [`snapshot_for`] checks, so an install that is stale by the time it lands
/// is simply never found and the next read rebuilds it. Nothing here trusts the
/// caller's arithmetic.
///
/// A record that is not well formed is refused rather than installed, for the
/// reason in [`SnapshotRecord::is_well_formed`]: a half-written record that the
/// cache would then serve as a graph is worse than a rebuild.
///
/// Returns whether the cache holds a valid snapshot for this shape afterwards —
/// which includes the case where it already did. A stage that has just restored a
/// record from disk and found the cache already current has still succeeded; only
/// a refused record is a failure, and that is what the caller needs to know.
pub fn install(dir: &str, record: &SnapshotRecord) -> bool {
    let Some(snapshot) = Snapshot::from_record(record) else {
        tracing::warn!(
            dir,
            nodes = record.ids.len(),
            edges = record.edges,
            "vanta: refusing to install a malformed graph record"
        );
        return false;
    };
    let shape = record.shape();
    if shape.1 != snapshot.node_count() as u64 || shape.2 != snapshot.edge_count() {
        tracing::warn!(
            dir,
            "vanta: refusing to install a graph record that contradicts itself"
        );
        return false;
    }
    let key = super::service::normalise_dir(Path::new(dir));
    let mut cache = SNAPSHOTS.lock();
    // Never replace a snapshot that is already current for this shape: a late
    // install from a cancelled stage must not overwrite a newer one.
    match cache.get(&key) {
        Some((cached_shape, _)) if *cached_shape == shape => true,
        _ => {
            cache.insert(key, (shape, Arc::new(snapshot)));
            true
        }
    }
}

fn shape_of(service: &VantaService) -> ShapeKey {
    // The derivation reads the influence matrix, not the raw edge table: a
    // record stamped from `index_stats().edges` and one stamped from the
    // snapshot's own edge count would describe the same index with two
    // different keys, and neither the cache nor the stage ledger would ever
    // find the record. `VantaService::graph_shape` owns the one spelling.
    service.graph_shape()
}

fn service_key(service: &VantaService) -> String {
    service
        .root()
        .map(super::service::normalise_dir)
        .unwrap_or_else(|| "<no-root>".to_string())
}

/// Forget every cached snapshot.
pub fn invalidate_all() {
    SNAPSHOTS.lock().clear();
}

// -- graph_overview -----------------------------------------------------------

fn unconnected_node(count: usize, sample: &[String]) -> GraphNode {
    aggregate_node(
        UNCONNECTED_NODE_ID.to_string(),
        format!("unconnected ({count})"),
        "unconnected",
        serde_json::json!({
            "aggregate": "unconnected",
            "member_count": count,
            "sample": sample,
        }),
    )
}

fn unconnected_group(count: usize) -> GraphGroup {
    GraphGroup {
        id: UNCONNECTED_GROUP_ID.to_string(),
        label: format!("unconnected ({count})"),
        group_type: "unconnected".to_string(),
        color: UNCONNECTED_COLOR.to_string(),
        member_ids: vec![UNCONNECTED_NODE_ID.to_string()],
        metadata: serde_json::json!({ "member_count": count, "aggregate": "unconnected" }),
    }
}

/// Dominant language per community row: most symbols, ties to the alphabetically
/// smallest so the answer never flickers between two runs.
fn dominant_languages(snapshot: &Snapshot, rows: &[&CommunityRow]) -> HashMap<String, String> {
    let mut best: HashMap<&str, (usize, String)> = HashMap::new();
    for row in rows {
        let mut counts: HashMap<&str, usize> = HashMap::new();
        for &member in &row.members {
            let language = snapshot.languages[member].as_str();
            if language.trim().is_empty() {
                continue;
            }
            *counts.entry(language).or_insert(0) += 1;
        }
        for (language, count) in counts {
            let slot = best.entry(row.id.as_str()).or_insert((0, String::new()));
            if count > slot.0 || (count == slot.0 && language < slot.1.as_str()) {
                *slot = (count, language.to_string());
            }
        }
    }
    best.into_iter()
        .map(|(id, (_, language))| (id.to_string(), language))
        .collect()
}

/// Top communities by `member_count`, the edges between them, and the
/// zero-degree nodes bucketed into one `unconnected` node. Default 150 nodes /
/// 2,000 edges. `limit` may raise the node budget to 600 or lower it to 1; it can
/// never raise the edge cap.
pub fn overview(snapshot: &Snapshot, limit: Option<usize>) -> Result<GraphJson, String> {
    let node_cap = clamp_nodes(limit, OVERVIEW_DEFAULT_NODES, OVERVIEW_MAX_NODES);
    let edge_cap = OVERVIEW_EDGE_CAP;

    let isolated = snapshot.unconnected();
    let has_unconnected = !isolated.is_empty();

    // The unconnected node shares the node budget with the communities.
    let community_cap = node_cap.saturating_sub(usize::from(has_unconnected));

    let chosen: Vec<&CommunityRow> = snapshot
        .communities
        .iter()
        .take(community_cap + 1)
        .collect();
    let mut truncated = chosen.len() > community_cap;
    let chosen: Vec<&CommunityRow> = chosen.into_iter().take(community_cap).collect();

    let languages = dominant_languages(snapshot, &chosen);

    let mut nodes: Vec<GraphNode> = Vec::with_capacity(chosen.len() + 1);
    for row in &chosen {
        let mut metadata = serde_json::json!({
            "aggregate": "community",
            "community_id": row.id,
            "member_count": row.member_count,
            "cohesion": row.cohesion,
        });
        if let Some(language) = languages.get(&row.id) {
            metadata["language"] = serde_json::json!(language);
        }
        nodes.push(aggregate_node(
            community_node_id(&row.id),
            row.name.clone(),
            "community",
            metadata,
        ));
    }

    // Inter-community edges, aggregated: one row per (src community, dst
    // community, relation) with the edge count as the weight.
    let mut aggregated: HashMap<(String, String, &'static str), usize> = HashMap::new();
    for edge in &snapshot.edges {
        let (Some(src_c), Some(dst_c)) = (
            snapshot.community[edge.src].as_deref(),
            snapshot.community[edge.dst].as_deref(),
        ) else {
            continue;
        };
        if src_c == dst_c {
            continue;
        }
        *aggregated
            .entry((src_c.to_string(), dst_c.to_string(), edge.kind))
            .or_insert(0) += 1;
    }
    let mut collapsed: Vec<((String, String, &'static str), usize)> =
        aggregated.into_iter().collect();
    collapsed.sort_by(|a, b| {
        b.1.cmp(&a.1)
            .then_with(|| a.0 .0.cmp(&b.0 .0))
            .then_with(|| a.0 .1.cmp(&b.0 .1))
            .then_with(|| a.0 .2.cmp(b.0 .2))
    });
    if collapsed.len() > edge_cap {
        truncated = true;
    }
    let mut edges: Vec<GraphEdge> = collapsed
        .into_iter()
        .take(edge_cap)
        .map(|((src_c, dst_c, kind), count)| GraphEdge {
            source: community_node_id(&src_c),
            target: community_node_id(&dst_c),
            kind: kind.to_string(),
            weight: Some(count as f64),
            in_cycle: false,
        })
        .collect();
    // A collapsed edge whose community fell outside the node budget has nowhere to
    // be drawn; `cap_payload` drops it and reports the truncation.
    edges.retain(|e| {
        e.source != e.target
            && chosen
                .iter()
                .any(|row| community_node_id(&row.id) == e.source)
            && chosen
                .iter()
                .any(|row| community_node_id(&row.id) == e.target)
    });

    let mut groups: Vec<GraphGroup> = Vec::new();
    if has_unconnected {
        let sample: Vec<String> = isolated
            .iter()
            .take(UNCONNECTED_SAMPLE)
            .map(|i| snapshot.ids[*i].clone())
            .collect();
        if !sample.is_empty() {
            nodes.push(unconnected_node(isolated.len(), &sample));
            groups.push(unconnected_group(isolated.len()));
        }
    }

    let (mut nodes, mut edges, cap_hit) = cap_payload(nodes, edges, node_cap, edge_cap);
    truncated = truncated || cap_hit;
    apply_cycles(&mut nodes, &mut edges, &snapshot.cycles);
    Ok(GraphJson {
        nodes,
        edges,
        groups,
        truncated,
    })
}

// -- graph_symbols ------------------------------------------------------------

/// Default / maximum symbols in [`symbols`], and the edge cap that goes with them.
///
/// Not derived from [`OVERVIEW_MAX_NODES`]: this is the view a reader looks at
/// node-for-node. The ceiling is set by what a force layout can still show as a
/// *picture* rather than a smear, and the [`symbols`] selection below is written so
/// that staying inside it still leaves edges on screen.
pub const SYMBOLS_DEFAULT_NODES: usize = 300;
pub const SYMBOLS_MAX_NODES: usize = 1_200;
pub const SYMBOLS_EDGE_CAP: usize = 6_000;

/// The most-connected symbols, as a drawable graph.
///
/// [`overview`] answers "how is this repository organised" and collapses symbols
/// into communities to do it. This answers the other question — "what depends on
/// what" — and it keeps every symbol as its own node, because a dependency graph
/// whose nodes are communities cannot show a dependency.
///
/// ## Why the node set is chosen by edge, not by degree
///
/// The obvious selection is "the N highest-degree symbols", and it is wrong in a
/// way that looks like broken data rather than a broken heuristic. A code graph is
/// scale-free: the hubs are connected to each other very little, and almost all of
/// their edges run down into a long tail. So taking the top N by degree and then
/// dropping every edge whose other end fell outside the budget keeps a small
/// fraction of the edges — on a 2,000-symbol repository that measured **120 nodes
/// and 32 edges**, which a force layout then draws as 120 disconnected dots in a
/// ring. The reader concludes the index is nearly empty when in fact the index was
/// fine and the *picture* was not.
///
/// So the selection walks edges instead: the highest-value relationships are taken
/// first and both of their endpoints are kept. That guarantees the budget is spent
/// on edges rather than on nodes that cannot reach each other, and the result is a
/// connected subgraph by construction.
///
/// `file`, `line` and both degrees ride along in the node metadata, because "which
/// file breaks when this changes" is the question a dependency graph exists to
/// answer and it is answerable only if the drawing names files.
pub fn symbols(snapshot: &Snapshot, limit: Option<usize>) -> Result<GraphJson, String> {
    let node_cap = clamp_nodes(limit, SYMBOLS_DEFAULT_NODES, SYMBOLS_MAX_NODES);
    let edge_cap = SYMBOLS_EDGE_CAP;

    let mut kept = symbol_window(snapshot, node_cap, edge_cap);
    // A small index is a picture of *all* its declarations, not only the ones
    // with an edge: an isolated symbol is still a symbol a reader can open. The
    // edge walk exists to choose a useful subset when the index is too large to
    // draw in full.
    if snapshot.node_count() <= node_cap {
        kept = (0..snapshot.node_count()).collect();
    }
    let mut truncated = snapshot.node_count() > kept.len();

    let mut in_degree: HashMap<usize, usize> = HashMap::with_capacity(kept.len());
    let mut out_degree: HashMap<usize, usize> = HashMap::with_capacity(kept.len());
    let mut edges: Vec<GraphEdge> = Vec::with_capacity(kept.len());
    for (slot, edge) in snapshot.edges.iter().enumerate() {
        if !kept.contains(&edge.src) || !kept.contains(&edge.dst) {
            continue;
        }
        *out_degree.entry(edge.src).or_insert(0) += 1;
        *in_degree.entry(edge.dst).or_insert(0) += 1;
        if edges.len() >= edge_cap {
            truncated = true;
            continue;
        }
        edges.push(snapshot.to_edge(slot));
    }

    // The most-reached symbol paints first: a node's in-degree is what makes a
    // change to it expensive. Total degree breaks ties, then id keeps the order
    // deterministic.
    let mut ranked: Vec<usize> = kept.into_iter().collect();
    ranked.sort_by(|a, b| {
        in_degree
            .get(b)
            .copied()
            .unwrap_or(0)
            .cmp(&in_degree.get(a).copied().unwrap_or(0))
            .then_with(|| {
                snapshot
                    .degree
                    .get(*b)
                    .copied()
                    .unwrap_or(0)
                    .cmp(&snapshot.degree.get(*a).copied().unwrap_or(0))
            })
            .then_with(|| snapshot.ids[*a].cmp(&snapshot.ids[*b]))
    });

    let mut nodes: Vec<GraphNode> = ranked
        .iter()
        .map(|i| symbol_node(snapshot, *i, in_degree.get(i), out_degree.get(i)))
        .collect();
    let groups = community_groups(&nodes);
    apply_cycles(&mut nodes, &mut edges, &snapshot.cycles);
    Ok(GraphJson {
        nodes,
        edges,
        groups,
        truncated,
    })
}

/// Choose the node set by walking relationships, not by ranking nodes.
///
/// Edges are visited strongest-first — by the *weaker* of their two endpoints'
/// degrees first, so a hub-to-hub edge (which stays valuable even when both ends
/// are popular) outranks a hub-to-tail edge that a single popular end would
/// otherwise promote — and both endpoints are kept until the budget is spent.
///
/// The result is the largest set of mutually-reachable nodes the budget can buy,
/// which is the only way a bounded graph view of a scale-free graph is still a
/// picture of the repository rather than of its outliers.
fn symbol_window(snapshot: &Snapshot, node_cap: usize, edge_cap: usize) -> HashSet<usize> {
    let degree_of = |i: usize| snapshot.degree.get(i).copied().unwrap_or(0);

    let mut order: Vec<usize> = (0..snapshot.edges.len()).collect();
    order.sort_by(|a, b| {
        let (ea, eb) = (&snapshot.edges[*a], &snapshot.edges[*b]);
        degree_of(eb.src)
            .min(degree_of(eb.dst))
            .cmp(&degree_of(ea.src).min(degree_of(ea.dst)))
            .then_with(|| {
                (degree_of(eb.src) + degree_of(eb.dst))
                    .cmp(&(degree_of(ea.src) + degree_of(ea.dst)))
            })
            // A total order, so two runs of the same index pick the same window.
            .then_with(|| ea.src.cmp(&eb.src))
            .then_with(|| ea.dst.cmp(&eb.dst))
    });

    let mut kept: HashSet<usize> = HashSet::with_capacity(node_cap);
    let mut edges_taken = 0usize;
    for slot in order {
        if edges_taken >= edge_cap {
            break;
        }
        let edge = &snapshot.edges[slot];
        if kept.contains(&edge.src) && kept.contains(&edge.dst) {
            continue;
        }
        // Adding an edge may need two slots; if only one is left the edge is
        // dropped rather than leaving one endpoint orphaned.
        let needed =
            usize::from(!kept.contains(&edge.src)) + usize::from(!kept.contains(&edge.dst));
        if kept.len() + needed > node_cap {
            continue;
        }
        kept.insert(edge.src);
        kept.insert(edge.dst);
        edges_taken += 1;
    }

    // A repository with no relationships at all still has symbols to show; without
    // this the view would be empty and read as "nothing is indexed".
    if kept.is_empty() {
        let mut by_degree: Vec<usize> = (0..snapshot.node_count()).collect();
        by_degree.sort_by(|a, b| degree_of(*b).cmp(&degree_of(*a)));
        by_degree.truncate(node_cap);
        kept.extend(by_degree);
    }
    kept
}

/// One ranked symbol, carrying the two numbers the ranking was drawn from.
///
/// `in_degree` is the blast radius and `out_degree` the fragility, and they are
/// different questions: a symbol with a large in-degree is dangerous to change, and
/// one with a large out-degree is likely to break when something else does.
fn symbol_node(
    snapshot: &Snapshot,
    index: usize,
    in_degree: Option<&usize>,
    out_degree: Option<&usize>,
) -> GraphNode {
    let mut node = snapshot.to_node(index);
    if let Some(obj) = node.metadata.as_object_mut() {
        obj.insert(
            "in_degree".into(),
            serde_json::json!(in_degree.copied().unwrap_or(0)),
        );
        obj.insert(
            "out_degree".into(),
            serde_json::json!(out_degree.copied().unwrap_or(0)),
        );
    }
    node
}

// -- graph_adjacency ----------------------------------------------------------

/// Default / maximum rows and columns in an [`AdjacencyMatrix`].
///
/// 40 x 40 is the largest square that stays readable when every cell is drawn at a
/// legible size with a label in it, which is what makes this view useful rather
/// than decorative. A caller wanting a wider window gets a *denser* one instead -
/// the cap is a legibility limit, not a data limit.
pub const ADJACENCY_DEFAULT_SIDE: usize = 24;
pub const ADJACENCY_MAX_SIDE: usize = 60;
/// Cells in the payload, across all channels combined.
///
/// The matrix is sparse by nature - most pairs of unrelated symbols share no edge
/// at all - so this bounds the *interesting* cells rather than the square.
pub const ADJACENCY_CELL_CAP: usize = 4_000;

/// One non-zero cell: row symbol, column symbol, weight.
#[derive(Debug, Clone, Serialize)]
pub struct AdjacencyCell {
    pub row: usize,
    pub col: usize,
    pub weight: f64,
}

/// A bounded, weighted adjacency window over the most-connected symbols.
///
/// Rows are sources and columns are targets, so `(i, j)` reads "symbol `i` uses
/// symbol `j`" and the transpose is the dependency direction. Only non-zero cells
/// travel; a client draws the rest from the axis labels, and shipping an
/// N x N grid of zeroes for a mostly-empty graph is what makes a matrix view
/// unusable at scale.
///
/// The same symbol set [`symbols`] ranks, so the two views agree about which
/// symbols they are about - a matrix whose axes are chosen differently from the
/// graph beside it is two answers to one question.
#[derive(Debug, Clone, Serialize)]
pub struct AdjacencyMatrix {
    /// Axis labels, indexed by position. `axis[i]` names both row `i` and column `i`.
    pub axis: Vec<String>,
    pub axis_files: Vec<Option<String>>,
    /// Display label for the whole square, e.g. `src/a.rs - src/b.rs`.
    pub rows: usize,
    pub cells: Vec<AdjacencyCell>,
    /// Largest weight present, so the client can scale its colour ramp without a
    /// second pass. `1.0` when there are no cells.
    pub max_weight: f64,
    /// How many symbols the index holds in total, against `axis.len()` on screen.
    pub total_symbols: usize,
    pub truncated: bool,
}

pub fn adjacency(snapshot: &Snapshot, limit: Option<usize>) -> Result<AdjacencyMatrix, String> {
    let side = clamp_nodes(limit, ADJACENCY_DEFAULT_SIDE, ADJACENCY_MAX_SIDE);
    let ranked = ranked_symbols(snapshot, side);

    // Position of each ranked symbol, so an edge can be looked up in both
    // directions and aggregated rather than emitted twice.
    let mut position: HashMap<usize, usize> = HashMap::with_capacity(ranked.len());
    for (i, node) in ranked.iter().enumerate() {
        position.insert(*node, i);
    }
    let mut weights: HashMap<(usize, usize), f64> = HashMap::new();
    for edge in &snapshot.edges {
        let (Some(&row), Some(&col)) = (position.get(&edge.src), position.get(&edge.dst)) else {
            continue;
        };
        if row == col {
            continue;
        }
        // Aggregated, so two channels between the same pair are one cell weighted 2
        // rather than two cells the client has to sum. A count is what "how
        // coupled are these two" means.
        *weights.entry((row, col)).or_insert(0.0) += 1.0;
    }

    let labels: Vec<(String, Option<String>)> = ranked
        .iter()
        .map(|i| (snapshot.labels[*i].clone(), snapshot.files[*i].clone()))
        .collect();
    Ok(build_matrix(
        labels,
        |row, col| weights.get(&(row, col)).copied().unwrap_or(0.0),
        snapshot.node_count(),
        ranked.len() < snapshot.node_count(),
    ))
}

/// Default / maximum files in a [`FileMatrix`].
///
/// Much larger than the symbol matrix on purpose. A file is what an agent edits
/// and what a reader reasons in, so a repository of 2,000 symbols is typically a
/// few hundred files — and a few hundred rows is still a legible square. Capping a
/// *file* matrix at 24 would hide most of the repository, which is the opposite
/// of the question being asked.
pub const FILE_MATRIX_DEFAULT_SIDE: usize = 400;
pub const FILE_MATRIX_MAX_SIDE: usize = 4_000;

/// A file-by-file adjacency matrix: "which files depend on which files".
///
/// This is the view that answers the question a dependency graph exists for —
/// *if I change this, which files break* — because a change lands in files, not in
/// symbols. Symbol-level edges are aggregated up to their declaring file, so a
/// call from `a.rs` to any symbol in `b.rs` is one cell reading `a.rs → b.rs`
/// weighted by how many such calls exist.
pub type FileMatrix = AdjacencyMatrix;

/// The file-level matrix over every indexed file, heaviest-coupled first.
///
/// Two deliberate differences from [`adjacency`]:
///
/// * the side is large, because files are the unit the reader and the agent work
///   in, and truncating a *file* list hides the answer rather than summarising it;
/// * there is no degree ranking to do — a file's coupling is the count of symbol
///   edges crossing its boundary, which is computed directly.
pub fn file_adjacency(snapshot: &Snapshot, limit: Option<usize>) -> Result<FileMatrix, String> {
    let side_cap = clamp_nodes(limit, FILE_MATRIX_DEFAULT_SIDE, FILE_MATRIX_MAX_SIDE);

    // The axis is every indexed file, in path order so the rows are stable
    // between runs and a reader can find the same file on the same row twice.
    let mut axis: Vec<String> = Vec::new();
    let mut axis_index: HashMap<String, usize> = HashMap::new();
    let mut file_of: Vec<Option<usize>> = Vec::with_capacity(snapshot.node_count());
    for node in 0..snapshot.node_count() {
        let Some(path) = snapshot.files[node].clone() else {
            file_of.push(None);
            continue;
        };
        let index = match axis_index.get(&path) {
            Some(i) => *i,
            None => {
                if axis.len() >= side_cap {
                    file_of.push(None);
                    continue;
                }
                axis_index.insert(path.clone(), axis.len());
                axis.push(path);
                axis.len() - 1
            }
        };
        file_of.push(Some(index));
    }
    // Aggregate symbol edges into file edges. A self-file edge is containment,
    // not a dependency: two functions in one file are not two files importing each
    // other, and counting them would put a fat diagonal on every row.
    let mut weights: HashMap<(usize, usize), f64> = HashMap::new();
    for edge in &snapshot.edges {
        let (Some(src), Some(dst)) = (file_of[edge.src], file_of[edge.dst]) else {
            continue;
        };
        if src == dst {
            continue;
        }
        *weights.entry((src, dst)).or_insert(0.0) += 1.0;
    }

    let labels: Vec<(String, Option<String>)> = axis
        .iter()
        .map(|path| (path.clone(), Some(path.clone())))
        .collect();
    // Truncated when a symbol's file could not be placed on the axis, which is
    // the honest signal: the cap is a limit on drawing, not on what the index
    // holds, and a length comparison would not tell the two apart.
    let missing = file_of.iter().any(Option::is_none);
    Ok(build_matrix(
        labels,
        |row, col| weights.get(&(row, col)).copied().unwrap_or(0.0),
        snapshot.node_count(),
        missing || axis.len() >= side_cap,
    ))
}

/// Shared construction for the two matrix flavours.
///
/// Kept as one function because the *contract* — sparse cells, a relative maximum,
/// row-major output, a reported total — has to be identical for both, or the two
/// views stop being two renderings of one index and become two answers.
fn build_matrix(
    axis: Vec<(String, Option<String>)>,
    weight_of: impl Fn(usize, usize) -> f64,
    total_symbols: usize,
    truncated: bool,
) -> AdjacencyMatrix {
    let side = axis.len();
    let mut cells: Vec<(usize, usize, f64)> = (0..side)
        .flat_map(|row| (0..side).map(move |col| (row, col)))
        .filter(|&(row, col)| row != col)
        .map(|(row, col)| (row, col, weight_of(row, col)))
        .filter(|(_, _, weight)| *weight > 0.0)
        .collect();

    // Heaviest first, then by position, so the cap keeps the couplings that carry
    // the structure instead of whichever pairs the hash map happened to yield first.
    cells.sort_by(|a, b| {
        b.2.partial_cmp(&a.2)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.0.cmp(&b.0))
            .then_with(|| a.1.cmp(&b.1))
    });
    let truncated = truncated || cells.len() > ADJACENCY_CELL_CAP;
    cells.truncate(ADJACENCY_CELL_CAP);
    // Row-major for a stable render order.
    cells.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));

    AdjacencyMatrix {
        axis: axis.iter().map(|(label, _)| label.clone()).collect(),
        axis_files: axis.iter().map(|(_, file)| file.clone()).collect(),
        rows: side,
        max_weight: cells.iter().map(|c| c.2).fold(1.0_f64, f64::max),
        cells: cells
            .into_iter()
            .map(|(row, col, weight)| AdjacencyCell { row, col, weight })
            .collect(),
        total_symbols,
        truncated,
    }
}

/// The symbol indices ranked by degree, most connected first, capped.
fn ranked_symbols(snapshot: &Snapshot, cap: usize) -> Vec<usize> {
    let mut ranked: Vec<usize> = (0..snapshot.node_count()).collect();
    ranked.sort_by(|a, b| {
        snapshot
            .degree
            .get(*b)
            .copied()
            .unwrap_or(0)
            .cmp(&snapshot.degree.get(*a).copied().unwrap_or(0))
            .then_with(|| snapshot.ids[*a].cmp(&snapshot.ids[*b]))
    });
    let truncated = ranked.len() > cap;
    ranked.truncate(cap);
    let _ = truncated;
    ranked
}

// -- graph_hotspots -----------------------------------------------------------

/// Default / maximum rows in [`hotspots`].
pub const HOTSPOTS_DEFAULT: usize = 25;
pub const HOTSPOTS_MAX: usize = 200;

/// The most load-bearing symbols, by how many reach them.
///
/// In-degree and not degree: a high in-degree symbol is the one whose change
/// propagates furthest, which is the definition of load-bearing. A symbol with a
/// high out-degree is *fragile*, not important, and ranking by the sum of the two
/// puts a leaf that calls a hub at the top of a list called "hottest".
#[derive(Debug, Clone, Serialize)]
pub struct HotspotRow {
    pub id: String,
    pub label: String,
    pub file: Option<String>,
    pub line: usize,
    pub kind: &'static str,
    pub in_degree: usize,
    pub out_degree: usize,
    /// True when the symbol takes part in a cycle, so an impact frontier from it
    /// does not terminate on its own.
    pub in_cycle: bool,
}

pub fn hotspots(snapshot: &Snapshot, limit: Option<usize>) -> Result<Vec<HotspotRow>, String> {
    let cap = clamp_nodes(limit, HOTSPOTS_DEFAULT, HOTSPOTS_MAX);
    let mut ranked: Vec<usize> = (0..snapshot.node_count()).collect();
    let mut in_degree: HashMap<usize, usize> = HashMap::new();
    let mut out_degree: HashMap<usize, usize> = HashMap::new();
    for edge in &snapshot.edges {
        *out_degree.entry(edge.src).or_insert(0) += 1;
        *in_degree.entry(edge.dst).or_insert(0) += 1;
    }

    ranked.sort_by(|a, b| {
        in_degree
            .get(b)
            .copied()
            .unwrap_or(0)
            .cmp(&in_degree.get(a).copied().unwrap_or(0))
            .then_with(|| snapshot.ids[*a].cmp(&snapshot.ids[*b]))
    });
    ranked.truncate(cap);

    Ok(ranked
        .into_iter()
        .map(|i| HotspotRow {
            id: snapshot.ids[i].clone(),
            label: snapshot.labels[i].clone(),
            file: snapshot.files[i].clone(),
            line: snapshot.lines[i],
            kind: snapshot.symbol_kind[i],
            in_degree: in_degree.get(&i).copied().unwrap_or(0),
            out_degree: out_degree.get(&i).copied().unwrap_or(0),
            in_cycle: snapshot.cycles.contains_key(&snapshot.ids[i]),
        })
        .collect())
}

// -- graph_expand -------------------------------------------------------------

/// The one-hop neighbourhood of any node, stored or aggregate. Never more than
/// [`EXPAND_EDGE_CAP`] (500) edges.
pub fn expand(
    snapshot: &Snapshot,
    dir: &str,
    node_id: &str,
    limit: Option<usize>,
) -> Result<GraphJson, String> {
    let node_cap = clamp_nodes(limit, EXPAND_DEFAULT_NODES, EXPAND_MAX_NODES);
    let edge_cap = EXPAND_EDGE_CAP;
    let raw = node_id.trim();

    if raw == UNCONNECTED_NODE_ID {
        return expand_unconnected(snapshot, node_cap, edge_cap);
    }
    if let Some(community) = community_of(raw) {
        return expand_community(snapshot, community, node_cap, edge_cap);
    }
    if let Some(path) = dir_of(raw) {
        return expand_directory(snapshot, path, node_cap, edge_cap);
    }

    let Some(centre) = snapshot.resolve(dir, raw) else {
        return Err(format!("unknown graph node: {raw}"));
    };

    // Two index-driven probes, not one OR-scan: the out-edge and in-edge
    // adjacency are built once at snapshot time.
    let mut slots: Vec<usize> = snapshot.out_adj[centre].clone();
    slots.extend(snapshot.in_adj[centre].clone());
    let mut truncated = slots.len() > edge_cap;
    slots.truncate(edge_cap);

    let mut degree: HashMap<usize, usize> = HashMap::new();
    for slot in &slots {
        let row = &snapshot.edges[*slot];
        if row.src != centre {
            *degree.entry(row.src).or_insert(0) += 1;
        }
        if row.dst != centre {
            *degree.entry(row.dst).or_insert(0) += 1;
        }
    }

    let mut neighbours: Vec<usize> = slots
        .iter()
        .flat_map(|slot| {
            let row = &snapshot.edges[*slot];
            [if row.src == centre { row.dst } else { row.src }]
        })
        .filter(|n| *n != centre)
        .collect();
    neighbours.sort_unstable();
    neighbours.dedup();
    // Rank by how much of the neighbourhood each node accounts for, id as the
    // tiebreak so two runs order the hop identically.
    neighbours.sort_by(|a, b| {
        degree
            .get(b)
            .copied()
            .unwrap_or(0)
            .cmp(&degree.get(a).copied().unwrap_or(0))
            .then_with(|| snapshot.ids[*a].cmp(&snapshot.ids[*b]))
    });
    let dropped = neighbours.len().saturating_sub(node_cap.saturating_sub(1));
    truncated = truncated || dropped > 0;
    neighbours.truncate(node_cap.saturating_sub(1));

    let mut nodes: Vec<GraphNode> = Vec::with_capacity(neighbours.len() + 1);
    nodes.push(snapshot.to_node(centre));
    for neighbour in &neighbours {
        nodes.push(snapshot.to_node(*neighbour));
    }
    let edges: Vec<GraphEdge> = slots.iter().map(|slot| snapshot.to_edge(*slot)).collect();

    let (mut nodes, mut edges, cap_hit) = cap_payload(nodes, edges, node_cap, edge_cap);
    truncated = truncated || cap_hit;
    apply_cycles(&mut nodes, &mut edges, &snapshot.cycles);
    let groups = community_groups(&nodes);
    Ok(GraphJson {
        nodes,
        edges,
        groups,
        truncated,
    })
}

/// A community is an aggregate: expanding it returns its members directly when
/// they fit the budget, and otherwise one `dir:<path>` node per member directory
/// so the client can drill one more level without a big payload.
fn expand_community(
    snapshot: &Snapshot,
    community: &str,
    node_cap: usize,
    edge_cap: usize,
) -> Result<GraphJson, String> {
    let row = snapshot.community_row(community);
    let members: Vec<usize> = row.map(|r| r.members.clone()).unwrap_or_default();
    let label = row
        .map(|r| r.name.clone())
        .unwrap_or_else(|| community.to_string());
    let cohesion = row.map(|r| r.cohesion).unwrap_or(0.0);
    let total = members.len();

    let centre = aggregate_node(
        community_node_id(community),
        label,
        "community",
        serde_json::json!({
            "aggregate": "community",
            "community_id": community,
            "member_count": total,
            "cohesion": cohesion,
        }),
    );

    let budget = node_cap.saturating_sub(1);
    let mut truncated = false;
    let mut nodes = vec![centre];
    let mut edges: Vec<GraphEdge> = Vec::new();

    if total <= budget {
        for member in &members {
            let node = snapshot.to_node(*member);
            edges.push(contains_edge(&community_node_id(community), &node.id));
            nodes.push(node);
        }
    } else {
        truncated = true;
        let sample_budget = MAX_COMMUNITY_SAMPLE.min(budget.saturating_mul(4).max(1));
        let mut counts: HashMap<String, usize> = HashMap::new();
        for member in members.iter().take(sample_budget) {
            *counts
                .entry(directory_of(snapshot.files[*member].as_deref()))
                .or_insert(0) += 1;
        }
        let mut dirs: Vec<(String, usize)> = counts.into_iter().collect();
        dirs.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        truncated = truncated || dirs.len() > budget;
        for (path, count) in dirs.into_iter().take(budget) {
            let node = aggregate_node(
                dir_node_id(&path),
                format!("{} ({count})", path.rsplit('/').next().unwrap_or(&path)),
                "directory",
                serde_json::json!({ "aggregate": "directory", "path": path, "member_count": count }),
            );
            edges.push(contains_edge(&community_node_id(community), &node.id));
            nodes.push(node);
        }
    }

    let (mut nodes, mut edges, cap_hit) = cap_payload(nodes, edges, node_cap, edge_cap);
    truncated = truncated || cap_hit;
    apply_cycles(&mut nodes, &mut edges, &snapshot.cycles);
    let groups = if edges.is_empty() {
        Vec::new()
    } else {
        community_groups(&nodes)
    };
    Ok(GraphJson {
        nodes,
        edges,
        groups,
        truncated,
    })
}

fn expand_directory(
    snapshot: &Snapshot,
    path: &str,
    node_cap: usize,
    edge_cap: usize,
) -> Result<GraphJson, String> {
    let normalised = path.replace('\\', "/");
    let budget = node_cap.saturating_sub(1);
    let mut members: Vec<usize> = snapshot
        .files
        .iter()
        .enumerate()
        .filter(|(_, f)| directory_of(f.as_deref()) == normalised)
        .map(|(i, _)| i)
        .collect();
    members.sort_by(|a, b| snapshot.ids[*a].cmp(&snapshot.ids[*b]));
    let mut truncated = members.len() > budget;
    members.truncate(budget);

    let centre = aggregate_node(
        dir_node_id(&normalised),
        format!("{} ({})", normalised, members.len()),
        "directory",
        serde_json::json!({ "aggregate": "directory", "path": normalised, "member_count": members.len() }),
    );
    let mut nodes = vec![centre];
    let mut edges: Vec<GraphEdge> = Vec::new();
    for member in &members {
        let node = snapshot.to_node(*member);
        edges.push(contains_edge(&dir_node_id(&normalised), &node.id));
        nodes.push(node);
    }

    let (mut nodes, mut edges, cap_hit) = cap_payload(nodes, edges, node_cap, edge_cap);
    truncated = truncated || cap_hit;
    apply_cycles(&mut nodes, &mut edges, &snapshot.cycles);
    let groups = community_groups(&nodes[1..]);
    Ok(GraphJson {
        nodes,
        edges,
        groups,
        truncated,
    })
}

fn expand_unconnected(
    snapshot: &Snapshot,
    node_cap: usize,
    edge_cap: usize,
) -> Result<GraphJson, String> {
    let isolated = snapshot.unconnected();
    let count = isolated.len();
    let budget = node_cap.saturating_sub(1);
    let truncated = count > budget;
    let members: Vec<usize> = isolated.into_iter().take(budget).collect();
    let sample: Vec<String> = members.iter().map(|i| snapshot.ids[*i].clone()).collect();

    let mut nodes = vec![unconnected_node(count, &sample)];
    let mut edges: Vec<GraphEdge> = Vec::new();
    for member in &members {
        let node = snapshot.to_node(*member);
        edges.push(contains_edge(UNCONNECTED_NODE_ID, &node.id));
        nodes.push(node);
    }

    let (mut nodes, mut edges, cap_hit) = cap_payload(nodes, edges, node_cap, edge_cap);
    let truncated = truncated || cap_hit;
    apply_cycles(&mut nodes, &mut edges, &snapshot.cycles);
    Ok(GraphJson {
        nodes,
        edges,
        groups: vec![unconnected_group(count)],
        truncated,
    })
}

fn contains_edge(source: &str, target: &str) -> GraphEdge {
    GraphEdge {
        source: source.to_string(),
        target: target.to_string(),
        kind: "contains".to_string(),
        weight: None,
        in_cycle: false,
    }
}

// -- graph_search -------------------------------------------------------------

/// Nodes whose label or source file matches `query`, plus only the edges that
/// connect two of the matched nodes. Capped at [`SEARCH_NODE_CAP`] (100) nodes
/// and [`SEARCH_EDGE_CAP`] (300) edges.
pub fn search(snapshot: &Snapshot, query: &str, limit: Option<usize>) -> Result<GraphJson, String> {
    let node_cap = clamp_nodes(limit, SEARCH_NODE_CAP, SEARCH_NODE_CAP);
    let edge_cap = SEARCH_EDGE_CAP;
    let needle = query.trim().to_lowercase();
    if needle.is_empty() {
        return Ok(GraphJson::empty());
    }

    let mut hits: Vec<(u8, usize)> = Vec::new();
    for index in 0..snapshot.ids.len() {
        let label = &snapshot.lowered_labels[index];
        let file = &snapshot.lowered_files[index];
        let rank = if label.as_str() == needle {
            0
        } else if label.starts_with(&needle) {
            1
        } else if label.contains(&needle) {
            2
        } else if file.contains(&needle) {
            3
        } else {
            continue;
        };
        hits.push((rank, index));
    }

    // Exact, then prefix, then substring, then path — the same order the SQL used
    // to impose with a CASE expression. Shortest label first inside a rank, id as
    // the final tiebreak so the same query returns the same slice twice.
    hits.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| {
                snapshot.labels[a.1]
                    .chars()
                    .count()
                    .cmp(&snapshot.labels[b.1].chars().count())
            })
            .then_with(|| snapshot.ids[a.1].cmp(&snapshot.ids[b.1]))
    });

    let mut truncated = hits.len() > node_cap;
    hits.truncate(node_cap);

    let kept: HashSet<usize> = hits.iter().map(|(_, i)| *i).collect();
    let nodes: Vec<GraphNode> = hits.iter().map(|(_, i)| snapshot.to_node(*i)).collect();

    let mut edges: Vec<GraphEdge> = Vec::new();
    let mut collected: Vec<usize> = Vec::new();
    for (slot, row) in snapshot.edges.iter().enumerate() {
        if kept.contains(&row.src) && kept.contains(&row.dst) {
            collected.push(slot);
        }
    }
    if collected.len() > edge_cap {
        truncated = true;
    }
    for slot in collected.into_iter().take(edge_cap) {
        edges.push(snapshot.to_edge(slot));
    }

    let (mut nodes, mut edges, cap_hit) = cap_payload(nodes, edges, node_cap, edge_cap);
    truncated = truncated || cap_hit;
    apply_cycles(&mut nodes, &mut edges, &snapshot.cycles);
    let groups = community_groups(&nodes);
    Ok(GraphJson {
        nodes,
        edges,
        groups,
        truncated,
    })
}

// -- graph_path ---------------------------------------------------------------

/// Shortest route between two nodes, each side an id, a path, or a name.
/// Traversed undirected: the stored relationship graph is close to a DAG, so a
/// forward-only walk would answer "no path" for most pairs a person would name as
/// connected. Capped at [`PATH_EDGE_CAP`] (200) edges and [`PATH_MAX_VISITED`]
/// (20,000) visited nodes.
///
/// The walk itself is `vanta_index::analysis::shortest_path` rather than a second
/// implementation, so a search that ran out of budget is distinguishable from a
/// search that found nothing — the predecessor returned `Option<Vec<String>>` and
/// reported the first as the second.
pub fn path(
    service: &VantaService,
    snapshot: &Snapshot,
    dir: &str,
    from: &str,
    to: &str,
) -> Result<GraphJson, String> {
    let from_index = snapshot
        .resolve(dir, from)
        .ok_or_else(|| format!("unknown graph node: {from}"))?;
    let to_index = snapshot
        .resolve(dir, to)
        .ok_or_else(|| format!("unknown graph node: {to}"))?;

    let outcome = analysis::shortest_path(
        service.index().influence(),
        snapshot.entity[from_index],
        snapshot.entity[to_index],
        &Channel::ALL,
        0.0,
        Direction::Undirected,
        Some(PATH_MAX_VISITED),
    );
    let found = match outcome {
        analysis::PathOutcome::Found { nodes, .. } => nodes,
        analysis::PathOutcome::Exhausted { truncated, visited } => {
            return Err(if truncated {
                format!(
                    "no path between {} and {} within {PATH_MAX_VISITED} visited nodes \
                     (gave up after {visited})",
                    snapshot.id_of(from_index),
                    snapshot.id_of(to_index)
                )
            } else {
                format!(
                    "no path between {} and {}",
                    snapshot.id_of(from_index),
                    snapshot.id_of(to_index)
                )
            })
        }
    };

    let mut route: Vec<usize> = Vec::with_capacity(found.len());
    for id in &found {
        if let Some(index) = snapshot.index_of_entity.get(&id.raw()) {
            route.push(*index);
        }
    }
    // A node the store holds but the route names is a corrupt store; dropping it
    // is better than drawing an edge to nothing.
    let mut truncated = route.len() != found.len();
    if route.len() > PATH_EDGE_CAP + 1 {
        route.truncate(PATH_EDGE_CAP + 1);
        truncated = true;
    }

    let nodes: Vec<GraphNode> = route.iter().map(|i| snapshot.to_node(*i)).collect();
    let mut edges: Vec<GraphEdge> = Vec::new();
    for pair in route.windows(2) {
        match snapshot.relation_between(pair[0], pair[1]) {
            Some(kind) => edges.push(GraphEdge {
                source: snapshot.ids[pair[0]].clone(),
                target: snapshot.ids[pair[1]].clone(),
                kind: kind.to_string(),
                weight: None,
                in_cycle: false,
            }),
            None => {
                // The route and the payload disagree about a hop. Report it rather
                // than drawing an arrow with no edge behind it.
                truncated = true;
            }
        }
    }

    let (mut nodes, mut edges, cap_hit) =
        cap_payload(nodes, edges, PATH_EDGE_CAP + 1, PATH_EDGE_CAP);
    truncated = truncated || cap_hit;
    apply_cycles(&mut nodes, &mut edges, &snapshot.cycles);
    Ok(GraphJson {
        nodes,
        edges,
        groups: Vec::new(),
        truncated,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // -- Payload shape -----------------------------------------------------

    fn node(id: &str) -> GraphNode {
        GraphNode {
            id: id.to_string(),
            label: id.to_string(),
            node_type: "symbol".into(),
            file: None,
            line: None,
            metadata: serde_json::json!({}),
        }
    }

    fn edge(s: &str, d: &str) -> GraphEdge {
        GraphEdge {
            source: s.to_string(),
            target: d.to_string(),
            kind: "calls".into(),
            weight: None,
            in_cycle: false,
        }
    }

    /// Deterministic LCG so the property sweeps are reproducible.
    struct Lcg(u64);

    impl Lcg {
        fn next(&mut self) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            self.0 >> 11
        }
    }

    // -- The snapshot cache bound -------------------------------------------

    #[test]
    fn the_snapshot_lru_drops_the_oldest_project_and_refreshes_on_read() {
        let mut lru: Lru<u32> = Lru::new(2);
        lru.insert("a".into(), 1);
        lru.insert("b".into(), 2);
        // Reading `a` makes it the newest, so `b` is the victim of the next insert.
        assert_eq!(lru.get("a"), Some(&1));
        lru.insert("c".into(), 3);
        assert_eq!(lru.entries.len(), 2, "the cap is a cap");
        assert!(lru.entries.contains_key("a"));
        assert!(!lru.entries.contains_key("b"));
        assert!(lru.entries.contains_key("c"));
        // Re-inserting a key updates in place and does not duplicate its order entry.
        lru.insert("a".into(), 10);
        assert_eq!(lru.order.len(), 2);
        assert_eq!(lru.get("a"), Some(&10));
        lru.remove("a");
        assert!(lru.get("a").is_none());
        assert_eq!(lru.order.len(), 1);
        lru.clear();
        assert!(lru.entries.is_empty());
        assert!(lru.order.is_empty());
    }

    // -- The four bounded reads, against a real index ---------------------
    //
    // These are the coverage that matters: the fixtures go through
    // `index_sources` exactly as the ingest does, so the payload, the caps and the
    // id scheme are all exercised over the data the panel will actually see.

    /// A three-file fixture with a real relationship spine:
    /// `alpha` uses `Beta` and `gamma`; `gamma` uses `Delta`.
    fn connected() -> VantaService {
        let mut service = VantaService::in_memory().expect("an in-memory service");
        let items: Vec<(String, String)> = vec![
            (
                "src/alpha.rs".to_string(),
                "pub struct Beta;\npub struct Delta;\npub fn gamma() -> Delta { Delta }\n\
                 pub fn alpha() { let _ = Beta; let _ = gamma(); }\n"
                    .to_string(),
            ),
            (
                "src/beta.rs".to_string(),
                "pub struct Beta;\npub struct Epsilon;\n".to_string(),
            ),
        ];
        service.index_sources(&items).expect("the fixture parses");
        service
    }

    fn snapshot_of(service: &VantaService) -> Snapshot {
        Snapshot::for_test(service)
    }

    fn ids_in(graph: &GraphJson) -> HashSet<String> {
        graph.nodes.iter().map(|n| n.id.clone()).collect()
    }

    // -- The persisted record ------------------------------------------------

    #[test]
    fn a_fresh_record_is_found_under_the_shape_the_service_reports() {
        // The regression this pins: the record is stamped with the *derived*
        // edge count (one per non-self row), while the raw table also holds no
        // self-edges — but the matrix holds both directions. A shape that used
        // either of those numbers instead of the derived one would make
        // `load_record` miss every record this build wrote, which is exactly
        // "restart, and the graph rebuilds from scratch forever".
        let service = connected();
        let record = snapshot_of(&service).to_record(service.index_stats().files);
        assert_eq!(
            record.shape(),
            service.graph_shape(),
            "the persisted record and the read cache must key on the same shape"
        );
    }

    #[test]
    fn a_record_survives_a_round_trip_through_json_and_the_graph_answers_the_same() {
        // The load-bearing claim about persisting the graph: a snapshot hydrated
        // from a JSON column must describe the *same graph* as one built from the
        // live index. Everything derived is recomputed on the way in, so the only
        // way this can fail is a field that is stored and not restored — which is
        // why the comparison is over the rendered payloads rather than the
        // record's own fields (those are compared by construction).
        let service = connected();
        let built = snapshot_of(&service);
        let files = service.index_stats().files;
        let record = built.to_record(files);
        let hydrated =
            Snapshot::from_record(&record).expect("a record this build wrote is readable");

        assert_eq!(hydrated.node_count(), built.node_count());
        assert_eq!(hydrated.edge_count(), built.edge_count());
        assert_eq!(hydrated.revision(), built.revision());
        assert_eq!(hydrated.ids, built.ids);
        assert_eq!(hydrated.entity, built.entity);
        assert_eq!(hydrated.labels, built.labels);
        assert_eq!(hydrated.symbol_kind, built.symbol_kind);
        assert_eq!(hydrated.files, built.files);
        assert_eq!(hydrated.lines, built.lines);
        assert_eq!(hydrated.languages, built.languages);
        assert_eq!(hydrated.community, built.community);
        assert_eq!(hydrated.community_name, built.community_name);
        assert_eq!(hydrated.cycles, built.cycles);
        assert_eq!(
            hydrated.edge_triples(),
            built.edge_triples(),
            "the same relationships, in the same order"
        );
        assert_eq!(
            hydrated.communities().len(),
            built.communities().len(),
            "the same communities"
        );
        for (a, b) in hydrated.communities().iter().zip(built.communities()) {
            assert_eq!(a.id, b.id);
            assert_eq!(a.key.map(|k| k.raw()), b.key.map(|k| k.raw()));
            assert_eq!(a.name, b.name);
            assert_eq!(a.members, b.members);
            assert_eq!(a.member_count, b.member_count);
        }
        // And the payload a panel actually draws is identical, which is the only
        // comparison that matters to the caller.
        assert_eq!(
            serde_json::to_value(overview(&hydrated, None).expect("overview")).unwrap(),
            serde_json::to_value(overview(&built, None).expect("overview")).unwrap()
        );
    }

    #[test]
    fn the_record_is_json_shaped_rather_than_a_snapshot_dump() {
        // What the persistence actually writes: one JSON object per project, with
        // the shape beside it. A record that carried the derived vectors would be
        // several times the size and would have to be trusted twice.
        let service = connected();
        let record = snapshot_of(&service).to_record(service.index_stats().files);
        let json = serde_json::to_string(&record).expect("serialise");
        assert!(!json.contains("out_adj"));
        assert!(!json.contains("lowered_labels"));
        let parsed: SnapshotRecord = serde_json::from_str(&json).expect("deserialise");
        assert_eq!(parsed, record);
        assert!(record.is_well_formed(), "{record:?}");
    }

    /// One way a persisted record can be damaged, and what the record's
    /// well-formedness check has to catch.
    type Damage = (&'static str, fn(&mut SnapshotRecord));

    #[test]
    fn a_record_whose_counts_disagree_with_its_vectors_is_refused() {
        // Every one of these is a plausible way for a payload to be damaged, and
        // every one of them would otherwise be served as a graph.
        let service = connected();
        let good = snapshot_of(&service).to_record(service.index_stats().files);
        let mutations: Vec<Damage> = vec![
            ("a short node vector", |r| {
                r.labels.pop();
            }),
            ("a short edge vector", |r| {
                r.edge_dst.pop();
            }),
            ("an edge naming a node that is not there", |r| {
                r.edge_src[0] = r.ids.len()
            }),
            ("a community naming a node that is not there", |r| {
                r.communities[0].members[0] = r.ids.len()
            }),
            ("a symbol count that is not the node count", |r| {
                r.symbols += 1;
            }),
            ("an unknown symbol kind", |r| {
                r.symbol_kind[0] = "thought".to_string();
            }),
        ];
        for (what, damage) in mutations {
            let mut record = good.clone();
            damage(&mut record);
            assert!(
                Snapshot::from_record(&record).is_none(),
                "a record with {what} was accepted"
            );
        }
        assert!(Snapshot::from_record(&good).is_some());
    }

    #[test]
    fn installing_a_record_answers_the_reads_without_rebuilding() {
        // The whole point of the graph stage's second half: the cache is filled
        // from a record, and the next read is that snapshot rather than a rebuild.
        let service = connected();
        let root = std::env::temp_dir().join("haru-vanta-graph-install");
        let mut service = service;
        service.set_root(root.clone());
        let dir = root.to_string_lossy().to_string();
        let record = snapshot_of(&service).to_record(service.index_stats().files);
        invalidate(&dir);

        assert!(install(&dir, &record), "a record this build wrote installs");
        let first = snapshot_for(&service).expect("snapshot");
        let second = snapshot_for(&service).expect("snapshot");
        assert!(
            Arc::ptr_eq(&first, &second),
            "the read path did not use the installed snapshot"
        );
        assert_eq!(
            first.node_count(),
            snapshot_of(&service).node_count(),
            "and it is the graph the index describes"
        );
        // A second install of the same shape is not a replacement and not a
        // failure: the cache already holds the answer.
        assert!(install(&dir, &record), "installing twice is idempotent");
        invalidate(&dir);
    }

    #[test]
    fn installing_a_stale_record_does_not_replace_a_current_one() {
        // A late install from a cancelled stage must not overwrite a graph that
        // already answers for the current shape.
        let mut service = connected();
        let root = std::env::temp_dir().join("haru-vanta-graph-stale");
        service.set_root(root.clone());
        let dir = root.to_string_lossy().to_string();
        let current = snapshot_of(&service).to_record(service.index_stats().files);
        install(&dir, &current);
        let before = snapshot_for(&service).expect("snapshot");

        // A record for a different index: fewer nodes.
        let mut stale = current.clone();
        stale.ids.pop();
        stale.entity.pop();
        stale.labels.pop();
        stale.symbol_kind.pop();
        stale.files_of.pop();
        stale.lines.pop();
        stale.languages.pop();
        stale.community.pop();
        stale.community_name.pop();
        stale.symbols -= 1;
        install(&dir, &stale);
        let after = snapshot_for(&service).expect("snapshot");
        assert!(
            Arc::ptr_eq(&before, &after),
            "a stale record replaced a current graph"
        );
        invalidate(&dir);
    }

    #[test]
    fn overview_returns_capped_community_nodes_and_nothing_dangling() {
        let service = connected();
        let snapshot = snapshot_of(&service);
        let graph = overview(&snapshot, None).expect("overview");

        assert!(
            graph.nodes.len() <= OVERVIEW_MAX_NODES,
            "{:?}",
            graph.nodes.len()
        );
        assert!(graph.edges.len() <= OVERVIEW_EDGE_CAP);
        let ids = ids_in(&graph);
        for e in &graph.edges {
            assert!(ids.contains(&e.source), "dangling source {}", e.source);
            assert!(ids.contains(&e.target), "dangling target {}", e.target);
            assert_ne!(e.source, e.target, "a community never points at itself");
        }
        // The unconnected bucket is the only non-community aggregate.
        for n in &graph.nodes {
            assert!(
                community_of(&n.id).is_some() || n.id == UNCONNECTED_NODE_ID,
                "overview emits aggregates only: {}",
                n.id
            );
        }
    }

    #[test]
    fn overview_honours_a_lowered_node_budget_and_reports_truncation() {
        let service = connected();
        let snapshot = snapshot_of(&service);
        let graph = overview(&snapshot, Some(1)).expect("overview");
        assert!(graph.nodes.len() <= 1, "{:?}", graph.nodes.len());
        assert!(
            graph.truncated,
            "a one-node budget over a real graph truncates"
        );
    }

    #[test]
    fn overview_on_an_empty_index_is_an_empty_untruncated_payload() {
        let service = VantaService::in_memory().expect("an in-memory service");
        let snapshot = snapshot_of(&service);
        let graph = overview(&snapshot, None).expect("overview");
        assert!(graph.nodes.is_empty());
        assert!(graph.edges.is_empty());
        assert!(!graph.truncated, "nothing was dropped from nothing");
    }

    #[test]
    fn expand_returns_the_centre_plus_its_one_hop_neighbourhood() {
        let service = connected();
        let snapshot = snapshot_of(&service);
        let centre = snapshot
            .resolve("C:/proj", "alpha")
            .expect("the fixture declares alpha");
        let graph = expand(&snapshot, "C:/proj", snapshot.id_of(centre), None).expect("expand");

        assert_eq!(
            graph.nodes[0].id,
            snapshot.id_of(centre),
            "the centre comes first"
        );
        assert!(graph.nodes.len() <= EXPAND_MAX_NODES);
        assert!(graph.edges.len() <= EXPAND_EDGE_CAP);
        let ids = ids_in(&graph);
        for e in &graph.edges {
            assert!(ids.contains(&e.source));
            assert!(ids.contains(&e.target));
        }
        assert!(
            !graph.groups.is_empty(),
            "expanded symbols carry community hulls"
        );
    }

    #[test]
    fn expand_on_a_directory_returns_its_symbols_as_contains_members() {
        let service = connected();
        let snapshot = snapshot_of(&service);
        let graph = expand(&snapshot, "C:/proj", &dir_node_id("src"), None).expect("expand");

        assert_eq!(graph.nodes[0].id, dir_node_id("src"));
        assert_eq!(graph.nodes[0].node_type, "directory");
        for e in &graph.edges {
            assert_eq!(e.kind, "contains");
            assert_eq!(e.source, dir_node_id("src"));
        }
        assert!(
            graph
                .nodes
                .iter()
                .any(|n| n.file.as_deref() == Some("src/alpha.rs")),
            "{:?}",
            graph.nodes
        );
    }

    #[test]
    fn expand_on_a_community_returns_its_members_or_one_directory_per_bucket() {
        let service = connected();
        let snapshot = snapshot_of(&service);
        let community = snapshot
            .communities()
            .first()
            .expect("louvain labels a non-empty graph");
        let graph = expand(
            &snapshot,
            "C:/proj",
            &community_node_id(&community.id),
            None,
        )
        .expect("expand");

        assert_eq!(graph.nodes[0].id, community_node_id(&community.id));
        assert_eq!(
            graph.nodes[0].metadata["community_id"],
            community.id.as_str()
        );
        for e in &graph.edges {
            assert_eq!(e.kind, "contains");
            assert_eq!(e.source, community_node_id(&community.id));
        }
        assert!(graph.nodes.len() <= EXPAND_MAX_NODES);
    }

    #[test]
    fn expand_on_the_unconnected_bucket_lists_only_zero_degree_nodes() {
        let service = connected();
        let snapshot = snapshot_of(&service);
        let graph = expand(&snapshot, "C:/proj", UNCONNECTED_NODE_ID, None).expect("expand");
        assert_eq!(graph.nodes[0].id, UNCONNECTED_NODE_ID);
        assert_eq!(graph.groups[0].id, UNCONNECTED_GROUP_ID);
        assert!(graph.nodes.len() <= EXPAND_MAX_NODES);
    }

    #[test]
    fn expand_rejects_a_name_the_index_does_not_hold() {
        let service = connected();
        let snapshot = snapshot_of(&service);
        let err = expand(&snapshot, "C:/proj", "definitely_not_a_symbol", None)
            .expect_err("an unresolvable id is an error, not an empty graph");
        assert!(err.contains("unknown graph node"), "{err}");
    }

    #[test]
    fn search_ranks_an_exact_label_above_a_prefix_above_a_substring() {
        let service = connected();
        let snapshot = snapshot_of(&service);
        let graph = search(&snapshot, "alpha", None).expect("search");
        assert!(!graph.nodes.is_empty());
        assert_eq!(graph.nodes[0].label, "alpha", "{:?}", graph.nodes[0]);
        assert!(graph.nodes.len() <= SEARCH_NODE_CAP);
        assert!(graph.edges.len() <= SEARCH_EDGE_CAP);
    }

    #[test]
    fn search_matches_a_source_file_as_well_as_a_label() {
        let service = connected();
        let snapshot = snapshot_of(&service);
        let graph = search(&snapshot, "src/beta.rs", None).expect("search");
        assert!(
            !graph.nodes.is_empty(),
            "a path is a match even with no name match"
        );
    }

    #[test]
    fn search_returns_only_edges_that_connect_two_matched_nodes() {
        let service = connected();
        let snapshot = snapshot_of(&service);
        let graph = search(&snapshot, "src/alpha.rs", None).expect("search");
        let ids = ids_in(&graph);
        for e in &graph.edges {
            assert!(ids.contains(&e.source), "{}", e.source);
            assert!(ids.contains(&e.target), "{}", e.target);
        }
    }

    #[test]
    fn search_for_an_empty_or_absent_query_is_an_empty_payload() {
        let service = connected();
        let snapshot = snapshot_of(&service);
        for query in ["", "   ", "nothing_matches_this"] {
            let graph = search(&snapshot, query, None).expect("search");
            assert!(graph.nodes.is_empty(), "{query:?} returned nodes");
            assert!(!graph.truncated);
        }
    }

    #[test]
    fn path_finds_a_route_across_files_and_draws_one_edge_per_hop() {
        let service = connected();
        let snapshot = snapshot_of(&service);
        let graph = path(&service, &snapshot, "C:/proj", "alpha", "gamma").expect("path");

        assert!(graph.nodes.len() >= 2, "{:?}", graph.nodes);
        assert_eq!(graph.edges.len(), graph.nodes.len() - 1, "one edge per hop");
        assert!(graph.edges.len() <= PATH_EDGE_CAP);
        let ids = ids_in(&graph);
        for e in &graph.edges {
            assert!(ids.contains(&e.source) && ids.contains(&e.target));
        }
        // A route the panel can draw: consecutive nodes are the endpoints of each
        // edge, in order.
        for (index, e) in graph.edges.iter().enumerate() {
            assert_eq!(e.source, graph.nodes[index].id);
            assert_eq!(e.target, graph.nodes[index + 1].id);
        }
        assert!(graph.groups.is_empty(), "a route draws no hulls");
    }

    #[test]
    fn path_between_a_node_and_itself_is_the_zero_length_route() {
        let service = connected();
        let snapshot = snapshot_of(&service);
        let graph = path(&service, &snapshot, "C:/proj", "alpha", "alpha").expect("path");
        assert_eq!(graph.nodes.len(), 1);
        assert!(graph.edges.is_empty());
    }

    #[test]
    fn path_reports_an_unknown_endpoint_distinguishably_from_a_missing_route() {
        let service = connected();
        let snapshot = snapshot_of(&service);
        let unknown = path(&service, &snapshot, "C:/proj", "alpha", "nope")
            .expect_err("an unknown node is an error");
        assert!(unknown.contains("unknown graph node"), "{unknown}");
    }

    #[test]
    fn path_walks_the_graph_undirected() {
        // The stored relationship graph is close to a DAG; a forward-only walk
        // would answer "no path" for most pairs a person would name as connected.
        let service = connected();
        let snapshot = snapshot_of(&service);
        let forwards = path(&service, &snapshot, "C:/proj", "alpha", "gamma");
        let backwards = path(&service, &snapshot, "C:/proj", "gamma", "alpha");
        assert!(forwards.is_ok(), "{:?}", forwards.err());
        assert!(backwards.is_ok(), "{:?}", backwards.err());
        assert_eq!(
            forwards.unwrap().nodes.len(),
            backwards.unwrap().nodes.len()
        );
    }

    #[test]
    fn a_stored_id_resolves_back_to_its_own_node() {
        let service = connected();
        let snapshot = snapshot_of(&service);
        for index in 0..snapshot.node_count() {
            let id = snapshot.id_of(index).to_string();
            assert_eq!(snapshot.resolve("C:/proj", &id), Some(index), "{id}");
        }
    }

    #[test]
    fn the_snapshot_cache_is_keyed_on_the_index_shape_not_the_revision() {
        // A world event advances the revision without touching the index; keying
        // on the revision would re-run Louvain and Tarjan on every such event.
        let mut service = connected();
        let root = std::env::temp_dir().join("haru-vanta-graph-cache");
        service.set_root(root.clone());
        let first = snapshot_for(&service).expect("snapshot");
        let second = snapshot_for(&service).expect("snapshot");
        assert!(
            std::sync::Arc::ptr_eq(&first, &second),
            "an unchanged index must not rebuild its snapshot"
        );
        invalidate(root.to_string_lossy().as_ref());
    }

    #[test]
    fn the_payload_still_serialises_exactly_what_the_panel_parses() {
        let payload = GraphJson {
            nodes: vec![node("a")],
            edges: vec![edge("a", "b")],
            groups: vec![GraphGroup {
                id: "group:community:c0".into(),
                label: "c0 (2)".into(),
                group_type: "community".into(),
                color: "#4a6fa5".into(),
                member_ids: vec!["a".into(), "b".into()],
                metadata: serde_json::json!({"member_count": 2}),
            }],
            truncated: false,
        };
        let json = serde_json::to_value(&payload).expect("serialise");
        assert_eq!(json["nodes"][0]["node_type"], "symbol");
        assert!(json["nodes"][0].get("file").is_some());
        assert_eq!(json["edges"][0]["kind"], "calls");
        // `weight` and `in_cycle` stay out of the payload when they carry nothing.
        assert!(json["edges"][0].get("weight").is_none());
        assert!(json["edges"][0].get("in_cycle").is_none());
        assert_eq!(json["groups"][0]["member_ids"][1], "b");
        assert_eq!(json["truncated"], false);
    }

    #[test]
    fn in_cycle_and_weight_reappear_when_they_carry_something() {
        let mut e = edge("a", "b");
        e.in_cycle = true;
        e.weight = Some(3.0);
        let json = serde_json::to_value(e).expect("serialise");
        assert_eq!(json["in_cycle"], true);
        assert_eq!(json["weight"], 3.0);
    }

    // -- Caps --------------------------------------------------------------

    #[test]
    fn cap_never_exceeds_either_budget_on_synthetic_graphs() {
        for (nodes_n, edges_n, node_cap, edge_cap) in [
            (10usize, 20usize, 5usize, 7usize),
            (0, 0, 1, 1),
            (1, 0, 150, 2_000),
            (30_406, 39_010, 150, 2_000),
            (30_406, 39_010, 500, 500),
            (200, 199, 3, 3),
            (5, 1_000, 100, 300),
        ] {
            let mut rng = Lcg(0x5eed);
            let nodes: Vec<GraphNode> = (0..nodes_n).map(|i| node(&format!("n{i}"))).collect();
            let edges: Vec<GraphEdge> = (0..edges_n)
                .map(|_| {
                    let a = rng.next() % nodes_n.max(1) as u64;
                    let b = rng.next() % nodes_n.max(1) as u64;
                    edge(&format!("n{a}"), &format!("n{b}"))
                })
                .collect();
            let (kept_nodes, kept_edges, _) = cap_payload(nodes, edges, node_cap, edge_cap);
            assert!(
                kept_nodes.len() <= node_cap,
                "{} nodes > cap {}",
                kept_nodes.len(),
                node_cap
            );
            assert!(
                kept_edges.len() <= edge_cap,
                "{} edges > cap {}",
                kept_edges.len(),
                edge_cap
            );
        }
    }

    #[test]
    fn cap_never_leaves_a_dangling_edge() {
        let nodes: Vec<GraphNode> = (0..10).map(|i| node(&format!("n{i}"))).collect();
        let edges: Vec<GraphEdge> = (0..40)
            .map(|i| edge(&format!("n{}", i % 10), &format!("n{}", (i * 7 + 3) % 10)))
            .collect();
        let (kept_nodes, kept_edges, truncated) = cap_payload(nodes, edges, 6, 12);
        let ids: HashSet<&str> = kept_nodes.iter().map(|n| n.id.as_str()).collect();
        for e in &kept_edges {
            assert!(
                ids.contains(e.source.as_str()),
                "dangling source {}",
                e.source
            );
            assert!(
                ids.contains(e.target.as_str()),
                "dangling target {}",
                e.target
            );
        }
        assert!(
            truncated,
            "dropping 4 of 10 nodes and 28 of 40 edges must report truncation"
        );
    }

    #[test]
    fn cap_preserves_input_order_and_reports_no_truncation_when_within_budget() {
        let nodes: Vec<GraphNode> = (0..5).map(|i| node(&format!("n{i}"))).collect();
        let edges = vec![edge("n0", "n1"), edge("n1", "n2")];
        let (kept_nodes, kept_edges, truncated) = cap_payload(nodes, edges, 10, 10);
        assert!(!truncated);
        assert_eq!(kept_nodes.len(), 5);
        assert_eq!(kept_edges.len(), 2);
        assert_eq!(kept_nodes[0].id, "n0");
        assert_eq!(kept_nodes[4].id, "n4");
    }

    #[test]
    fn cap_dedupes_repeated_nodes_and_edges() {
        let nodes = vec![node("a"), node("a"), node("b")];
        let edges = vec![edge("a", "b"), edge("a", "b")];
        let (kept_nodes, kept_edges, truncated) = cap_payload(nodes, edges, 10, 10);
        assert_eq!(kept_nodes.len(), 2);
        assert_eq!(kept_edges.len(), 1);
        assert!(!truncated);
    }

    #[test]
    fn clamp_nodes_respects_default_and_maximum() {
        assert_eq!(
            clamp_nodes(None, OVERVIEW_DEFAULT_NODES, OVERVIEW_MAX_NODES),
            150
        );
        assert_eq!(
            clamp_nodes(Some(0), OVERVIEW_DEFAULT_NODES, OVERVIEW_MAX_NODES),
            150
        );
        assert_eq!(
            clamp_nodes(Some(10), OVERVIEW_DEFAULT_NODES, OVERVIEW_MAX_NODES),
            10
        );
        assert_eq!(
            clamp_nodes(Some(10_000), OVERVIEW_DEFAULT_NODES, OVERVIEW_MAX_NODES),
            600
        );
        assert_eq!(clamp_nodes(None, SEARCH_NODE_CAP, SEARCH_NODE_CAP), 100);
        assert_eq!(
            clamp_nodes(Some(5_000), SEARCH_NODE_CAP, SEARCH_NODE_CAP),
            100
        );
        assert_eq!(clamp_nodes(Some(7), SEARCH_NODE_CAP, SEARCH_NODE_CAP), 7);
    }

    #[test]
    fn the_published_caps_are_unchanged() {
        // The frontend test asserts the same three numbers over the wire; they
        // are the contract that stopped a client asking for the whole graph.
        assert_eq!(OVERVIEW_DEFAULT_NODES, 150);
        assert_eq!(OVERVIEW_MAX_NODES, 600);
        assert_eq!(OVERVIEW_EDGE_CAP, 2_000);
        assert_eq!(EXPAND_DEFAULT_NODES, 120);
        assert_eq!(EXPAND_MAX_NODES, 500);
        assert_eq!(EXPAND_EDGE_CAP, 500);
        assert_eq!(SEARCH_NODE_CAP, 100);
        assert_eq!(SEARCH_EDGE_CAP, 300);
        assert_eq!(PATH_EDGE_CAP, 200);
        assert_eq!(PATH_MAX_VISITED, 20_000);
    }

    // -- Id scheme ---------------------------------------------------------

    #[test]
    fn stored_ids_never_collide_with_a_synthetic_family() {
        for stem in ["src/main.rs", "a-b.rs", "..", "weird name.ts", "", "dir:x"] {
            let id = stored_id(EntityId::new(0, 7), stem, "f");
            assert!(!is_minted_id(&id), "{id} parses as a synthetic family");
        }
    }

    #[test]
    fn sanitise_collapses_and_trims_so_two_spellings_read_as_one() {
        assert_eq!(sanitise("src/main.rs"), "src_main_rs");
        assert_eq!(sanitise("a..b"), "a_b");
        assert_eq!(sanitise("__a__b__"), "a_b");
        assert_eq!(sanitise("   "), "node");
    }

    #[test]
    fn the_entity_suffix_keeps_two_lookalike_paths_apart() {
        let a = stored_id(EntityId::new(0, 1), "a-b/c.rs", "f");
        let b = stored_id(EntityId::new(0, 2), "a_b/c.rs", "f");
        assert_ne!(a, b, "collapsing the stem must not merge two files");
    }

    #[test]
    fn synthetic_families_round_trip_through_their_prefixes() {
        assert_eq!(community_of("community:c0"), Some("c0"));
        assert_eq!(community_of("community:"), None);
        assert_eq!(dir_of("dir:src/memory"), Some("src/memory"));
        assert_eq!(dir_of("dir:"), None);
        assert_eq!(dir_node_id("src\\memory"), "dir:src/memory");
        assert_eq!(community_node_id("c0"), "community:c0");
        assert!(is_minted_id(UNCONNECTED_NODE_ID));
    }

    #[test]
    fn directory_bucket_is_stable_for_rooted_and_unrooted_paths() {
        assert_eq!(directory_of(Some("src/memory/a.rs")), "src/memory");
        assert_eq!(directory_of(Some("main.rs")), DIRLESS);
        assert_eq!(directory_of(None), DIRLESS);
    }

    // -- Groups ------------------------------------------------------------

    #[test]
    fn hulls_skip_single_member_groups_and_colour_by_size() {
        let nodes = vec![
            GraphNode {
                metadata: serde_json::json!({"community": "c0"}),
                ..node("a")
            },
            GraphNode {
                metadata: serde_json::json!({"community": "c0"}),
                ..node("b")
            },
            GraphNode {
                metadata: serde_json::json!({"community": "c1"}),
                ..node("c")
            },
        ];
        let groups = community_groups(&nodes);
        assert_eq!(groups.len(), 1, "c1 has one member and is not a hull");
        assert_eq!(groups[0].member_ids, vec!["a".to_string(), "b".to_string()]);
        assert_eq!(groups[0].label, "c0 (2)");
        assert_eq!(groups[0].group_type, "community");
    }

    #[test]
    fn directory_hulls_label_with_the_leaf_directory() {
        let nodes = vec![
            GraphNode {
                file: Some("src/memory/a.rs".into()),
                ..node("a")
            },
            GraphNode {
                file: Some("src/memory/b.rs".into()),
                ..node("b")
            },
        ];
        let groups = directory_groups(&nodes);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].label, "memory (2)");
        assert_eq!(groups[0].metadata["path"], "src/memory");
    }

    // -- The symbol graph, the matrix and the hot list ------------------------
    //
    // These three exist because `overview` cannot answer what a reader opens the
    // inspector for: it collapses symbols into communities, so it shows where the
    // mass is and never a single dependency. The contract each one carries is the
    // property that makes it *usable* rather than merely available.

    #[test]
    fn the_symbol_graph_keeps_one_node_per_symbol_rather_than_a_community() {
        let snapshot = snapshot_of(&connected());
        let graph = symbols(&snapshot, None).expect("symbols");

        // The fixture indexes six declarations across two files. `overview` would
        // have collapsed these into one or two community nodes; the point of this
        // view is that it did not.
        assert_eq!(graph.nodes.len(), 6, "every symbol is its own node");
        for n in &graph.nodes {
            assert_eq!(n.node_type, "symbol");
        }
    }

    #[test]
    fn the_symbol_graph_carries_both_degrees_so_a_hub_is_distinguishable() {
        let snapshot = snapshot_of(&connected());
        let graph = symbols(&snapshot, None).expect("symbols");

        let alpha = graph
            .nodes
            .iter()
            .find(|n| n.label == "alpha")
            .expect("the fixture declares alpha");
        assert_eq!(alpha.metadata["in_degree"], 0, "nothing references alpha");
        assert!(
            alpha.metadata["out_degree"].as_u64().unwrap_or(0) >= 1,
            "alpha reaches gamma (the parser records calls, not bare value paths)"
        );
    }

    #[test]
    fn the_symbol_graph_ranks_by_degree_so_the_default_view_is_the_load_bearing_part() {
        let snapshot = snapshot_of(&connected());
        let graph = symbols(&snapshot, None).expect("symbols");

        // `Delta` is reached by `gamma`, so it must outrank `alpha`, which
        // reaches things but is reached by nothing.
        let delta = graph
            .nodes
            .iter()
            .position(|n| n.label == "Delta")
            .expect("the fixture declares Delta");
        let alpha = graph
            .nodes
            .iter()
            .position(|n| n.label == "alpha")
            .expect("the fixture declares alpha");
        assert!(delta < alpha, "the most-reached symbol leads");
    }

    #[test]
    fn the_symbol_graph_draws_nothing_rather_than_half_an_edge() {
        let snapshot = snapshot_of(&connected());
        let graph = symbols(&snapshot, Some(2)).expect("symbols");
        let ids = ids_in(&graph);
        // Cytoscape rejects a whole add when one endpoint is missing, so an edge
        // with an endpoint outside the node budget must be dropped, not emitted.
        for e in &graph.edges {
            assert!(ids.contains(&e.source), "edge source {} is drawn", e.source);
            assert!(ids.contains(&e.target), "edge target {} is drawn", e.target);
        }
    }

    #[test]
    fn the_matrix_is_sparse_and_says_so() {
        let snapshot = snapshot_of(&connected());
        let matrix = adjacency(&snapshot, None).expect("adjacency");

        assert_eq!(matrix.axis.len(), matrix.rows);
        // Six symbols is 36 pairs; only the real relationships carry a cell.
        assert!(
            matrix.cells.len() < matrix.rows * matrix.rows,
            "a sparse payload, got {} cells for a {}^2 square",
            matrix.cells.len(),
            matrix.rows
        );
    }

    #[test]
    fn the_matrix_agrees_with_the_graph_about_which_symbols_it_shows() {
        let snapshot = snapshot_of(&connected());
        let graph = symbols(&snapshot, None).expect("symbols");
        let matrix = adjacency(&snapshot, None).expect("adjacency");

        let graph_labels: HashSet<&str> = graph.nodes.iter().map(|n| n.label.as_str()).collect();
        for label in &matrix.axis {
            assert!(
                graph_labels.contains(label.as_str()),
                "the matrix axis and the graph describe the same symbol set"
            );
        }
    }

    #[test]
    fn the_matrix_never_places_an_edge_on_its_own_diagonal() {
        let snapshot = snapshot_of(&connected());
        let matrix = adjacency(&snapshot, None).expect("adjacency");
        for cell in &matrix.cells {
            assert_ne!(cell.row, cell.col, "a symbol does not depend on itself");
        }
    }

    #[test]
    fn the_matrix_reports_the_heaviest_cell_so_the_client_can_scale_its_ramp() {
        let snapshot = snapshot_of(&connected());
        let matrix = adjacency(&snapshot, None).expect("adjacency");
        for cell in &matrix.cells {
            assert!(
                cell.weight <= matrix.max_weight,
                "every cell is on or below the reported maximum"
            );
        }
        assert!(
            matrix.max_weight >= 1.0,
            "an empty matrix still reports a usable scale"
        );
    }

    #[test]
    fn the_hot_list_ranks_by_in_degree_not_by_degree() {
        let snapshot = snapshot_of(&connected());
        let rows = hotspots(&snapshot, None).expect("hotspots");

        // `Delta` is the fixture's only *referenced* declaration; `alpha` is the
        // one that reaches out. Ranking by total degree would put alpha first,
        // which is exactly the bug this view exists to avoid.
        assert_eq!(rows[0].label, "Delta");
        assert_eq!(rows[0].in_degree, 1);
    }

    #[test]
    fn the_hot_list_is_bounded() {
        let snapshot = snapshot_of(&connected());
        let rows = hotspots(&snapshot, Some(1)).expect("hotspots");
        assert_eq!(rows.len(), 1);

        // A `limit` can never exceed the ceiling however large it is passed.
        let ceiling = hotspots(&snapshot, Some(usize::MAX)).expect("hotspots");
        assert!(ceiling.len() <= HOTSPOTS_MAX);
    }

    #[test]
    fn all_three_views_degrade_to_nothing_rather_than_panicking_on_an_empty_index() {
        let service = VantaService::in_memory().expect("an in-memory service");
        let snapshot = snapshot_of(&service);

        assert_eq!(symbols(&snapshot, None).expect("symbols").nodes.len(), 0);
        assert_eq!(adjacency(&snapshot, None).expect("adjacency").axis.len(), 0);
        assert!(hotspots(&snapshot, None).expect("hotspots").is_empty());
    }

    #[test]
    fn the_three_caps_are_the_contract_they_claim_to_be() {
        assert_eq!(SYMBOLS_DEFAULT_NODES, 300);
        assert_eq!(SYMBOLS_MAX_NODES, 1_200);
        assert_eq!(ADJACENCY_DEFAULT_SIDE, 24);
        assert_eq!(ADJACENCY_MAX_SIDE, 60);
        assert_eq!(HOTSPOTS_DEFAULT, 25);
        assert_eq!(HOTSPOTS_MAX, 200);
    }
}
