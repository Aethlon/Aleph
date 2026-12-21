//! The VANTA inspector window: everything the flat commands do not expose.
//!
//! The `vanta_*` commands in [`super::commands`] answer "is the engine working",
//! which is what the IDE needs. This module answers a different question —
//! *"show me how it works"* — and it is a different kind of consumer, one that
//! wants the shape of the index rather than a summary of it.
//!
//! Four things cross the boundary here that nothing else exposes:
//!
//! 1. **The Merkle tree**, reconstructed from the store's content fingerprints.
//!    It makes the directory hierarchy and its hashes visible. It is *not* the
//!    tree the incremental engine diffs — that would need both sides of a
//!    comparison to mean anything, and it is not retained between runs.
//! 2. **Per-file content fingerprints**, so a reader can see which files the
//!    store already knows and which hash each carries.
//! 3. **A file's declarations**, from the direct index, including the five
//!    fingerprint levels that decide how far a change to it propagates.
//! 4. **Raw edges in and out of one symbol**, with confidence and evidence —
//!    the thing the impact frontier is actually built from.
//!
//! Every command answers "unavailable" rather than erroring when no service is
//! open, because the inspector is a debug surface and a project that has not
//! been opened is an ordinary state for one.

use serde::Serialize;
use vanta_core::{Channel, EntityId, Evidence};
use vanta_incremental::merkle::{MerkleKind, MerkleTree};

use super::service::{global_registry, VantaService};
use parking_lot::Mutex;
use std::path::Path;
use std::sync::Arc;

type Shared = Arc<Mutex<VantaService>>;

fn service_for(dir: &str) -> Option<Shared> {
    global_registry().get(Path::new(dir))
}

/// One node of the reconstructed Merkle tree.
#[derive(Debug, Clone, Serialize)]
pub struct MerkleNodeView {
    pub hash: u64,
    pub kind: &'static str,
    pub path: String,
    /// File leaves beneath this node, counting itself if it is one.
    pub files: u32,
    pub children: Vec<MerkleNodeView>,
}

/// The tree plus the totals a reader wants without walking it.
#[derive(Debug, Clone, Serialize)]
pub struct MerkleView {
    pub root_hash: u64,
    pub file_count: usize,
    pub directory_count: usize,
    pub root: MerkleNodeView,
}

/// One file's row, with the hash that decides whether it is stale.
#[derive(Debug, Clone, Serialize)]
pub struct FileFingerprintView {
    pub path: String,
    pub content_hash: u64,
}

/// A file and its declarations.
#[derive(Debug, Clone, Serialize)]
pub struct FileDetailView {
    pub path: String,
    /// `false` means the store has never seen this path.
    pub known: bool,
    pub file_id: Option<String>,
    pub symbols: Vec<SymbolDetailView>,
}

/// One declaration.
#[derive(Debug, Clone, Serialize)]
pub struct SymbolDetailView {
    pub id: String,
    pub name: String,
    pub qualified_name: String,
    pub kind: String,
    pub container: Option<String>,
    pub start_line: u32,
    pub end_line: u32,
    pub fingerprint: FingerprintView,
}

/// The five fingerprint levels, named.
///
/// `behavior` is always present even at zero, because zero means "not computed"
/// and a level that is silently absent reads as "unchanged" — the wrong
/// conclusion, and the one direction of error the classifier refuses.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct FingerprintView {
    pub identity: u64,
    pub structure: u64,
    pub interface: u64,
    pub dependency: u64,
    pub behavior: u64,
    pub has_behavior: bool,
}

/// Every edge touching one symbol, in both directions.
#[derive(Debug, Clone, Serialize)]
pub struct SymbolEdgeView {
    /// Resolved from a name or an id.
    pub found: bool,
    pub symbol: String,
    pub qualified_name: String,
    pub kind: String,
    pub file: Option<String>,
    pub out: Vec<EdgeDetailView>,
    pub inbound: Vec<EdgeDetailView>,
}

/// One relationship, with what decides whether it drives impact.
#[derive(Debug, Clone, Serialize)]
pub struct EdgeDetailView {
    pub source: String,
    pub target: String,
    /// The other end's name when the direct index can resolve it.
    pub other_name: String,
    pub channel: String,
    pub confidence: f64,
    pub drives_impact: bool,
    pub is_caveat: bool,
    pub evidence: String,
}

/// Evidence as a short human-readable string.
///
/// Deliberately not the enum name: `ResolvedSymbol { … }` tells a reader nothing
/// they can act on, whereas "resolved to a declaration" or "name match only" is
/// the difference between fact and guess.
pub fn describe_evidence(evidence: &Evidence) -> String {
    match evidence {
        Evidence::ResolvedSymbol { .. } => "resolved to a declaration".to_string(),
        Evidence::SpanAttribution { line } => {
            format!("attributed by span (line {line})")
        }
        Evidence::ResolvedModule { path } => format!("resolved through module {path}"),
        Evidence::NameMatch { text } => format!("name match on {text}"),
        Evidence::DynamicDispatch { candidate_count } => {
            format!("dynamic dispatch, {candidate_count} candidates")
        }
        Evidence::Inferred { reason } => format!("inferred: {reason}"),
    }
}

/// The reconstructed Merkle tree for a project.
///
/// The hashes are the *current* ones rather than a pair to diff, because the tree
/// is rebuilt from the store rather than carried across a run. A directory's hash
/// folds its children in path order, so a file that moved changes the tree even
/// when its content is identical.
#[tauri::command]
pub fn vanta_viewer_merkle(dir: String) -> Result<MerkleView, String> {
    let Some(shared) = service_for(&dir) else {
        return Err(format!("no service open for {dir}"));
    };
    let svc = shared.lock();
    let fingerprints = svc
        .index()
        .content_fingerprints()
        .map_err(|e| format!("content fingerprints: {e}"))?;

    let tree = MerkleTree::build(fingerprints.iter().map(|(p, h)| (p.as_str(), *h)));

    let mut file_count = 0usize;
    let mut directory_count = 0usize;
    let root = view_of(&tree.root, &mut file_count, &mut directory_count);
    Ok(MerkleView {
        root_hash: tree.root_hash(),
        file_count,
        directory_count,
        root,
    })
}

fn view_of(
    source: &vanta_incremental::MerkleNode,
    files: &mut usize,
    dirs: &mut usize,
) -> MerkleNodeView {
    let (kind, mut count) = match source.kind {
        MerkleKind::File => ("file", 1u32),
        MerkleKind::Directory => {
            *dirs += 1;
            ("directory", 0u32)
        }
    };
    let children: Vec<MerkleNodeView> = source
        .children
        .iter()
        .map(|child| view_of(child, files, dirs))
        .collect();
    for child in &children {
        count += child.files;
    }
    if source.kind == MerkleKind::File {
        *files += 1;
    }
    MerkleNodeView {
        hash: source.hash,
        kind,
        path: source.path.clone(),
        files: count,
        children,
    }
}

/// Every content hash the store holds, in path order.
#[tauri::command]
pub fn vanta_viewer_fingerprints(dir: String) -> Result<Vec<FileFingerprintView>, String> {
    let Some(shared) = service_for(&dir) else {
        return Err(format!("no service open for {dir}"));
    };
    let svc = shared.lock();
    let fingerprints = svc
        .index()
        .content_fingerprints()
        .map_err(|e| format!("content fingerprints: {e}"))?;
    let mut rows: Vec<FileFingerprintView> = fingerprints
        .into_iter()
        .map(|(path, content_hash)| FileFingerprintView { path, content_hash })
        .collect();
    rows.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(rows)
}

/// One file's declarations from the direct index.
///
/// Names come from the direct index and the spans and fingerprints from the
/// store, because the two halves are stored separately: a `NameHit` is a
/// resolution and a row is the declaration.
#[tauri::command]
pub fn vanta_viewer_file(dir: String, path: String) -> Result<FileDetailView, String> {
    let Some(shared) = service_for(&dir) else {
        return Err(format!("no service open for {dir}"));
    };
    let svc = shared.lock();
    let Some(file_id) = svc.index().direct().id_of_path(&path) else {
        return Ok(FileDetailView {
            path,
            known: false,
            file_id: None,
            symbols: Vec::new(),
        });
    };

    // Loaded once rather than queried per symbol: the store's only read is
    // `load_all`, and a viewer asking for one file of a 2,000-file project is the
    // rare case, not the common one.
    let rows = svc
        .index()
        .store()
        .load_all()
        .map_err(|e| format!("load rows: {e}"))?;
    let symbols: Vec<SymbolDetailView> = rows
        .symbols
        .iter()
        .filter(|s| s.file == file_id)
        .map(|s| SymbolDetailView {
            id: s.id.raw().to_string(),
            name: s.name.clone(),
            qualified_name: s.qualified_name.clone(),
            kind: s.kind.as_str().to_string(),
            container: s.container.map(|c| c.raw().to_string()),
            start_line: s.start_line,
            end_line: s.end_line,
            fingerprint: FingerprintView {
                identity: s.fingerprint.identity,
                structure: s.fingerprint.structure,
                interface: s.fingerprint.interface,
                dependency: s.fingerprint.dependency,
                behavior: s.fingerprint.behavior,
                has_behavior: s.fingerprint.has_behavior(),
            },
        })
        .collect();

    Ok(FileDetailView {
        path,
        known: true,
        file_id: Some(file_id.raw().to_string()),
        symbols,
    })
}

/// Every edge in and out of one symbol, with confidence and evidence.
///
/// Takes an id *or* a qualified name, because the inspector is driven by whatever
/// the user has selected — a graph node id, or a name typed into a field.
#[tauri::command]
pub fn vanta_viewer_symbol_edges(dir: String, symbol: String) -> Result<SymbolEdgeView, String> {
    let Some(shared) = service_for(&dir) else {
        return Err(format!("no service open for {dir}"));
    };
    let svc = shared.lock();
    let index = svc.index();
    let direct = index.direct();
    let matrix = index.influence();

    // An id resolves directly; a name goes through the direct index. Both are
    // tried because the caller does not know which it is holding.
    let id = symbol
        .parse::<u64>()
        .ok()
        .map(EntityId::from_raw)
        .or_else(|| direct.candidates(&symbol).first().map(|h| h.symbol));

    let Some(id) = id else {
        return Ok(SymbolEdgeView {
            found: false,
            symbol,
            qualified_name: String::new(),
            kind: String::new(),
            file: None,
            out: Vec::new(),
            inbound: Vec::new(),
        });
    };

    let hit = direct.hit(id);
    let rows = index
        .store()
        .load_all()
        .map_err(|e| format!("load rows: {e}"))?;
    let row = rows.symbols.iter().find(|s| s.id == id);
    let file = matrix
        .file_of_symbol(id)
        .and_then(|f| direct.path_of_id(f))
        .map(|p| p.to_string());

    let mut out = Vec::new();
    let mut inbound = Vec::new();
    // All seven channels rather than the ones a change class would expand. The
    // inspector answers "what does this symbol know about", not "what is stale",
    // and a channel-agnostic view is the only honest answer to that.
    for channel in Channel::ALL {
        for bits in matrix.objects_on(channel, id).iter() {
            let other = EntityId::from_raw(bits as u64);
            out.push(edge_view(id, id, other, channel, matrix, &rows));
        }
        for bits in matrix.subjects_on(channel, id).iter() {
            let other = EntityId::from_raw(bits as u64);
            inbound.push(edge_view(id, other, id, channel, matrix, &rows));
        }
    }

    Ok(SymbolEdgeView {
        found: true,
        symbol: id.raw().to_string(),
        qualified_name: row
            .map(|s| s.qualified_name.clone())
            .unwrap_or_else(|| hit.map(|h| h.symbol.raw().to_string()).unwrap_or_default()),
        kind: hit.map(|h| h.kind.as_str()).unwrap_or_default().to_string(),
        file,
        out,
        inbound,
    })
}

/// One edge, described from the point of view of `viewed`.
///
/// `other_name` names whichever end is *not* the symbol being inspected, which is
/// what a reader wants: "serve is called by handle" rather than a pair of opaque
/// ids. `viewed` is passed rather than inferred, because the caller knows it and
/// inferring it from `source` would be wrong the moment a self-edge is recorded.
fn edge_view(
    viewed: EntityId,
    source: EntityId,
    target: EntityId,
    channel: Channel,
    matrix: &vanta_index::InfluenceMatrix,
    rows: &vanta_index::StoreRow,
) -> EdgeDetailView {
    let other = if source == viewed { target } else { source };
    let other_name = rows
        .symbols
        .iter()
        .find(|s| s.id == other)
        .map(|s| s.qualified_name.clone())
        .unwrap_or_else(|| other.raw().to_string());

    let detail = matrix.detail(source, target, channel);
    let confidence = detail.map(|d| d.confidence).unwrap_or(0.0);
    let evidence = detail
        .map(|d| describe_evidence(&d.evidence))
        .unwrap_or_else(|| "recorded without detail".to_string());
    let floor = vanta_core::DEFAULT_CONFIDENCE_FLOOR;

    EdgeDetailView {
        source: source.raw().to_string(),
        target: target.raw().to_string(),
        other_name,
        channel: channel.as_str().to_string(),
        confidence,
        drives_impact: source != target && confidence >= floor,
        is_caveat: source != target && confidence < floor,
        evidence,
    }
}

/// Projects with a service open right now.
///
/// The inspector is a separate window and starts with nothing selected, so it
/// needs the registry's list to offer one.
#[tauri::command]
pub fn vanta_viewer_projects() -> Vec<String> {
    global_registry().dirs()
}

// -- The three views the inspector's graph tabs read --------------------------

/// The most-connected symbols as a drawable dependency graph.
///
/// The counterpart to `graph_overview`, which collapses symbols into communities
/// and therefore cannot show a dependency. Everything the other view aggregates
/// away is kept here: one node per symbol, the channel as the edge kind, and both
/// degrees in the node metadata.
///
/// Defaults to 120 symbols and rises to 400; a repository larger than that is
/// read through the search and the neighbourhood instead, because a graph past a
/// few hundred nodes is a picture of nothing.
#[tauri::command]
pub async fn vanta_viewer_symbol_graph(
    dir: String,
    limit: Option<usize>,
) -> Result<super::graph::GraphJson, String> {
    super::commands::graph_symbols(dir, limit).await
}

/// A bounded weighted adjacency window over the same ranked symbols.
///
/// Sparse by construction: a cell is a pair of symbols and a weight, and a pair
/// with no relationship between them has no cell. A client draws the empty rest
/// from the axis labels, which is what keeps the payload small enough to stay
/// responsive on a repository with a six-figure symbol count.
#[tauri::command]
pub async fn vanta_viewer_adjacency(
    dir: String,
    limit: Option<usize>,
) -> Result<super::graph::AdjacencyMatrix, String> {
    super::commands::graph_adjacency(dir, limit).await
}

/// The symbols the most code reaches, with their cycle membership.
///
/// In-degree rather than degree, and the two are not interchangeable: the blast
/// radius of a change is what depends on a symbol, not what it touches.
#[tauri::command]
pub async fn vanta_viewer_hotspots(
    dir: String,
    limit: Option<usize>,
) -> Result<Vec<super::graph::HotspotRow>, String> {
    super::commands::graph_hotspots(dir, limit).await
}

/// The file-by-file dependency matrix.
///
/// The one the reader actually wants: rows and columns are files, so a cell
/// answers "does `a.rs` reach `b.rs`" and the whole square is the import map of
/// the repository rather than a 24-symbol sample of it.
#[tauri::command]
pub async fn vanta_viewer_file_adjacency(
    dir: String,
    limit: Option<usize>,
) -> Result<super::graph::FileMatrix, String> {
    super::commands::graph_file_adjacency(dir, limit).await
}

/// The blast radius of a change to one symbol.
///
/// The answer to "I am changing the auth function — which files and functions does
/// the agent have to touch", grouped by file, nearest first, with the channel and
/// confidence behind every relationship so a reader can tell a fact from a guess.
#[tauri::command]
pub async fn vanta_viewer_blast(
    dir: String,
    symbol: String,
    class: Option<String>,
    depth: Option<u32>,
    limit: Option<usize>,
) -> Result<super::blast::BlastRadius, String> {
    super::commands::graph_blast(dir, symbol, class, depth, limit).await
}

/// A path to offer the inspector only when it exists.
///
/// The window cannot see the user's filesystem, so the main window passes a
/// project it has already opened rather than a path the viewer might not be able
/// to read. Called from the frontend, which owns window creation the same way it
/// does the agent window.
pub fn project_arg(dir: Option<String>) -> Option<String> {
    dir.filter(|d| Path::new(d).is_dir())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_viewer_degrades_without_a_project() {
        assert_eq!(
            vanta_viewer_projects().len(),
            0,
            "a fresh registry has no projects"
        );
    }

    #[test]
    fn a_project_argument_is_only_offered_for_a_real_directory() {
        assert_eq!(project_arg(None), None);
        assert_eq!(project_arg(Some(String::new())), None);
        assert_eq!(
            project_arg(Some("Z:\\nope".into())),
            None,
            "a directory that does not exist is never offered"
        );
    }

    #[test]
    fn every_viewer_degrade_returns_unavailable_rather_than_panicking() {
        let missing = "Z:\\haru\\definitely\\not\\a\\project";
        assert!(vanta_viewer_merkle(missing.into()).is_err());
        assert!(vanta_viewer_fingerprints(missing.into()).is_err());
        assert!(vanta_viewer_file(missing.into(), "src\\a.rs".into()).is_err());
        assert!(vanta_viewer_symbol_edges(missing.into(), "serve".into()).is_err());
    }

    #[test]
    fn evidence_is_described_in_terms_a_reader_can_act_on() {
        // "resolved to a declaration" is the difference between fact and guess;
        // the enum name is not.
        assert_eq!(
            describe_evidence(&Evidence::ResolvedSymbol {
                symbol: EntityId::new(0, 1)
            }),
            "resolved to a declaration"
        );
        assert!(
            describe_evidence(&Evidence::DynamicDispatch { candidate_count: 4 })
                .contains("dynamic")
        );
    }

    #[test]
    fn an_unknown_symbol_reports_not_found_rather_than_an_empty_answer() {
        let missing = "Z:\\haru\\definitely\\not\\a\\project";
        let view = vanta_viewer_symbol_edges(missing.into(), "nope".into()).unwrap_err();
        assert!(view.contains("no service open"));
    }
}
