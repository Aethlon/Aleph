//! Model Context Protocol integration.
//!
//! * [`client`] - one server subprocess: handshake, bounded requests, cleanup.
//! * [`manager`] - the `mcp.json` config and the lifetime of every client.
//! * [`watcher`] - boots the servers and hot-reloads them on config changes.

pub mod client;
pub mod jsonrpc;
pub mod manager;
pub mod watcher;

pub use client::{McpClient, McpToolSchema};
pub use manager::{McpConfigFile, McpManager, ServerConfig};
pub use watcher::start as start_background;

/// Stop every running MCP server - called from the app exit handler so a
/// server process never outlives HARU.
///
/// Never blocks: if a tool call is in flight the manager is busy, and holding
/// up the exit path (up to a request timeout) is worse than letting process
/// teardown clean up.
pub fn stop_all(app_handle: &tauri::AppHandle) {
    use tauri::Manager;

    let Some(state) = app_handle.try_state::<parking_lot::Mutex<McpManager>>() else {
        return;
    };
    let Some(guard) = state.try_lock() else {
        tracing::warn!("MCP manager busy at exit - skipping server shutdown");
        return;
    };
    guard.shutdown_all();
}
mod http;
