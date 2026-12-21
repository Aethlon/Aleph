//! The host boundary for the HARU agent loop.
//!
//! The desktop harness historically took `tauri::AppHandle` directly, which made
//! the loop impossible to run without a WebView. This crate is the seam:
//!
//! * workspace plus a data directory for artifacts and checkpoint indexes,
//! * read/write access mode, events, and cancellation,
//! * git checkpoints, so writes are undoable,
//! * the approval gate and the file read/write/run tool primitives,
//! * optional Vanta context, for hosts that have a graph.
//!
//! `haru-server` implements it as `LocalHost`; the desktop implements it as
//! `TauriHost` over `AppHandle`. Dependencies are `serde`, `serde_json` and
//! `async-trait` only: no Tauri, no rusqlite, no runtime. Hosts own their I/O.

use std::path::Path;

/// Re-export so hosts use the exact same macro version the trait was expanded
/// with, without adding a second dependency to every host crate.
pub use async_trait::async_trait;

pub mod scope;
pub use scope::{RootAccess, RootGrant, ScopeDenied, WorkspaceScope};

/// A git checkpoint created before a task writes to its workspace.
///
/// `commit` is a real commit object pinned at
/// `refs/haru/checkpoints/<id>`; it is never on a branch and never moves HEAD.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Checkpoint {
    pub id: String,
    pub commit: String,
    pub short: String,
    /// Branch name at creation time, if the workspace had one.
    pub branch: Option<String>,
}

/// What the agent loop is allowed to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    /// Inspect only. Write tools and command execution are refused by the host.
    ReadOnly,
    /// Read and write. The host still confines every path to the workspace.
    ReadWrite,
}

/// Host capabilities the loop cannot implement itself.
///
/// Path, access, events and checkpoints are synchronous: they are short local
/// operations. Tool I/O and the approval gate are async because the desktop
/// gate waits for the user and commands can outlive a turn.
#[async_trait::async_trait]
pub trait HaruHost: Send + Sync {
    /// Absolute, canonical workspace root. Every tool path resolves inside it.
    fn workspace(&self) -> &Path;

    /// Directory for artifacts and checkpoint index files. May be read-only for
    /// the workspace but must be writable for the host.
    fn data_dir(&self) -> &Path;

    /// Whether writes and command execution are allowed for this task.
    fn access(&self) -> Access;

    /// Publish one event. Must not block on a slow client; implementations
    /// buffer or broadcast and drop on backpressure.
    fn emit(&self, kind: &str, message: &str);

    /// Create a checkpoint of the current workspace state.
    ///
    /// Called before the first write and on explicit `checkpoint` tool calls.
    fn checkpoint(&self, label: &str) -> Result<Checkpoint, String>;

    /// Vanta context for a symbol, when the host has a Vanta service.
    ///
    /// This is the seam for the desktop graph: the server's host returns the
    /// default error and uses its bounded `repo_map` tool instead. Keeping the
    /// capability on the host, rather than in the tool arm, is what lets the
    /// same tool call reach the desktop graph and the headless server without
    /// either one depending on the other's index.
    fn vanta_context(&self, _name: &str, _include_content: bool) -> Result<String, String> {
        Err("Vanta context is not available on this host".to_string())
    }

    /// Authorize one tool call.
    ///
    /// The default is a policy-only gate: a read-only host refuses the tools
    /// that mutate the workspace or run commands. The desktop overrides this
    /// with the full saved-rule + risk + interactive approval gate; the server
    /// keeps the default because it has no user to ask.
    async fn authorize_tool(&self, tool: &str, _args: &serde_json::Value) -> Result<(), String> {
        if self.access() == Access::ReadOnly && is_mutating_tool(tool) {
            Err(
                "host policy: this task is read-only; write tools and command execution are disabled"
                    .to_string(),
            )
        } else {
            Ok(())
        }
    }

    /// Read a workspace-relative file, optionally capped to the first lines.
    async fn read_file(&self, _rel: &str, _max_lines: Option<usize>) -> Result<String, String> {
        Err("this host does not expose file reads".to_string())
    }

    /// Read an inclusive line range from a workspace-relative file.
    async fn read_lines(&self, _rel: &str, _start: usize, _end: usize) -> Result<String, String> {
        Err("this host does not expose line reads".to_string())
    }

    /// Write a workspace-relative file. The host owns path confinement.
    async fn write_file(&self, _rel: &str, _content: &str) -> Result<(), String> {
        Err("this host does not expose file writes".to_string())
    }

    /// Run a shell command in the workspace. `background` starts it and returns
    /// a handle/log path instead of waiting.
    async fn run_command(
        &self,
        _command: &str,
        _timeout_secs: u64,
        _background: bool,
    ) -> Result<String, String> {
        Err("this host does not expose command execution".to_string())
    }

    /// True once the client asked the task to stop. Checked at turn
    /// boundaries and after each command.
    fn cancelled(&self) -> bool {
        false
    }
}

/// Tools that change the workspace or execute arbitrary processes. Shared so a
/// read-only host can refuse them without knowing every desktop tool name.
pub fn is_mutating_tool(tool: &str) -> bool {
    matches!(
        tool,
        "write_to_file"
            | "write_file"
            | "apply_patch"
            | "edit_lines"
            | "apply_multi_patch"
            | "stage"
            | "run_command"
            | "checkpoint"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestHost;

    impl HaruHost for TestHost {
        fn workspace(&self) -> &Path {
            Path::new(".")
        }
        fn data_dir(&self) -> &Path {
            Path::new(".")
        }
        fn access(&self) -> Access {
            Access::ReadOnly
        }
        fn emit(&self, _kind: &str, _message: &str) {}
        fn checkpoint(&self, _label: &str) -> Result<Checkpoint, String> {
            Ok(Checkpoint {
                id: "cp-test".into(),
                commit: "0".repeat(40),
                short: "00000000".into(),
                branch: None,
            })
        }
    }

    #[test]
    fn host_trait_is_object_safe_and_defaults_to_not_cancelled() {
        let host: &dyn HaruHost = &TestHost;
        assert_eq!(host.access(), Access::ReadOnly);
        assert!(!host.cancelled());
        assert_eq!(host.checkpoint("x").unwrap().short.len(), 8);
    }
}
