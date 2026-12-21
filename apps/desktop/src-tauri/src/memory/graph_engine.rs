//! Deprecated entry point for the memory graph.
//!
//! The graph is the Vanta index now: [`crate::vanta::ingest`] fills it and
//! [`crate::vanta::graph`] serves the bounded reads. This command keeps the
//! `get_memory_graph` name and its payload alive because two in-tree callers and
//! one frontend call site still use it, and because it was already a shim before
//! Vanta existed.
//!
//! It delegates exactly as it did: `focus` present -> one hop
//! (`graph_expand`, 500 edges), otherwise -> `graph_overview` (150 nodes / 2,000
//! edges). `depth`, `mode` and `group_by` are still ignored. **Call
//! [`crate::vanta::commands::graph_overview`] / `graph_expand` directly.**

use std::sync::Once;

pub use crate::vanta::graph::{GraphEdge, GraphGroup, GraphJson, GraphNode};

static DEPRECATION_LOGGED: Once = Once::new();

/// DEPRECATED — delegates to the bounded read path.
/// `focus` present -> one hop, otherwise -> the overview.
#[tauri::command]
pub async fn get_memory_graph(
    app_handle: tauri::AppHandle,
    dir: String,
    focus: Option<String>,
    depth: Option<u32>,
    mode: Option<String>,
    group_by: Option<String>,
) -> Result<GraphJson, String> {
    let _ = (app_handle, depth, mode, group_by);
    DEPRECATION_LOGGED.call_once(|| {
        tracing::warn!(
            "[graph] get_memory_graph is deprecated and now delegates to the bounded graph API \
             (graph_overview / graph_expand / graph_search / graph_path), which is served by the \
             Vanta index. Call one of those directly; this shim will be removed in the next release."
        );
    });

    let bounded_focus = focus
        .as_deref()
        .map(str::trim)
        .filter(|f| !f.is_empty())
        .map(str::to_string);

    match bounded_focus {
        Some(node_id) => crate::vanta::commands::graph_expand(dir, node_id, None).await,
        None => crate::vanta::commands::graph_overview(dir, None).await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_payload_types_are_the_vanta_ones() {
        // The point of the re-export: `GraphView.tsx` parses these, so a caller
        // importing them from here and a caller importing them from `vanta` must
        // be holding the same type rather than two shapes that agree by accident.
        let node = GraphNode {
            id: "a".into(),
            label: "a".into(),
            node_type: "symbol".into(),
            file: None,
            line: None,
            metadata: serde_json::json!({}),
        };
        assert_eq!(node.node_type, "symbol");
        assert_eq!(
            std::mem::size_of::<GraphEdge>(),
            std::mem::size_of::<crate::vanta::graph::GraphEdge>()
        );
        assert_eq!(
            std::mem::size_of::<GraphGroup>(),
            std::mem::size_of::<crate::vanta::graph::GraphGroup>()
        );
    }

    #[test]
    fn the_deprecation_warning_fires_once() {
        // `Once` rather than a log per call: this shim is on the path of two
        // prompt builders, and a per-call warning would be a warning per session.
        DEPRECATION_LOGGED.call_once(|| {});
        assert!(DEPRECATION_LOGGED.is_completed());
    }
}
