//! Forwarding shim for the graph Tauri commands.
//!
//! `src/lib.rs` registers these six paths and is owned elsewhere, so the symbols
//! have to keep existing here. Each one forwards to
//! [`crate::vanta::commands`], which is where the work is: the Vanta index is the
//! graph, [`crate::vanta::ingest`] fills it, and [`crate::vanta::graph`] serves
//! the four bounded reads from it.
//!
//! Forwarding *functions* rather than `pub use` re-exports, deliberately: Tauri's
//! `generate_handler!` resolves a command through the macro the `#[tauri::command]`
//! attribute leaves beside the function, and that lookup is on the module path
//! the registration names. A re-export would make the registration depend on a
//! macro-export detail of `tauri`; a forwarding function depends on nothing.
//!
//! The signatures, the `Result<_, String>` error channel, the caps and the
//! payload types are all identical, so `GraphView.tsx` and
//! `lib/api/memory.ts` need no change and their wire test still pins the same
//! numbers.

use crate::vanta::digest::GraphDigest;
use crate::vanta::graph::GraphJson;
use crate::vanta::ingest::IngestReport;

/// Build (or rebuild) the knowledge graph for a project. Now an ingest: the
/// graph *is* the Vanta index, so building it means parsing the project.
#[tauri::command]
pub async fn graph_build(
    app_handle: tauri::AppHandle,
    dir: String,
) -> Result<IngestReport, String> {
    crate::vanta::commands::graph_build(app_handle, dir).await
}

/// The project knowledge digest, as data.
#[tauri::command]
pub async fn graph_digest(
    app_handle: tauri::AppHandle,
    dir: String,
) -> Result<GraphDigest, String> {
    crate::vanta::commands::graph_digest(app_handle, dir).await
}

/// Top communities plus the edges between them and the unconnected bucket.
#[tauri::command]
pub async fn graph_overview(dir: String, limit: Option<usize>) -> Result<GraphJson, String> {
    crate::vanta::commands::graph_overview(dir, limit).await
}

/// The one-hop neighbourhood of a node — a stored id, an aggregate, a path or a
/// name.
#[tauri::command]
pub async fn graph_expand(
    dir: String,
    node_id: String,
    limit: Option<usize>,
) -> Result<GraphJson, String> {
    crate::vanta::commands::graph_expand(dir, node_id, limit).await
}

/// Nodes matching a query, plus the edges that connect two of them.
#[tauri::command]
pub async fn graph_search(
    dir: String,
    query: String,
    limit: Option<usize>,
) -> Result<GraphJson, String> {
    crate::vanta::commands::graph_search(dir, query, limit).await
}

/// Shortest route between two nodes.
#[tauri::command]
pub async fn graph_path(dir: String, from: String, to: String) -> Result<GraphJson, String> {
    crate::vanta::commands::graph_path(dir, from, to).await
}

/// The symbol dependency graph itself: one node per indexed symbol, one edge
/// per resolved reference. The Graph panel's Code mode reads this; the Vanta
/// mode reads the community map above.
#[tauri::command]
pub async fn graph_symbols(dir: String, limit: Option<usize>) -> Result<GraphJson, String> {
    crate::vanta::commands::graph_symbols(dir, limit).await
}
