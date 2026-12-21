//! `TauriHost`: the desktop implementation of [`haru_host::HaruHost`].
//!
//! This is the counterpart to `haru-server`'s `LocalHost`. It owns the same
//! capabilities — workspace, data dir, access, events, checkpoints, Vanta
//! context, the approval gate, and the file read/write/run primitives — using
//! the Tauri app handle behind the trait instead of threading `AppHandle`
//! through the agent loop.
//!
//! Migrated callers:
//!
//! * `agent::run_loop` creates the pre-edit checkpoint through
//!   [`HaruHost::checkpoint`] and authorizes each tool through
//!   [`HaruHost::authorize_tool`]. The rich `ThreadCheckpoint` events are still
//!   published here, so the checkpoint UI does not change; the authorization
//!   hook is the same fail-closed `enforce_tool_gate` the harness used before.
//! * the `view_file` / `view_file_range` / `batch_read` / `write_to_file` /
//!   `run_command` tool arms call [`HaruHost::read_file`],
//!   [`HaruHost::read_lines`], [`HaruHost::write_file`] and
//!   [`HaruHost::run_command`].
//! * the `vanta` tool's `context` action calls [`HaruHost::vanta_context`].
//!
//! The remaining arms (patch, LSP, MCP, search) still use their existing
//! implementations. This module is the seam, not a rewrite of every call.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use haru_host::{Access, Checkpoint, HaruHost};
use serde_json::json;
use tauri::{AppHandle, Emitter, Manager};

pub struct TauriHost {
    app: AppHandle,
    workspace: PathBuf,
    project_dir: PathBuf,
    worktree: Option<String>,
    data_dir: PathBuf,
    access: Access,
    thread_id: Option<String>,
    session_id: Option<String>,
    cancel: Arc<AtomicBool>,
}

impl TauriHost {
    /// Host for a harness run. `project_dir` is the project root; `worktree`
    /// is the checkout tools write to when a thread is isolated.
    pub fn new(
        app: AppHandle,
        project_dir: PathBuf,
        worktree: Option<String>,
        access: Access,
        thread_id: Option<String>,
        session_id: Option<String>,
    ) -> Self {
        let workspace = worktree
            .as_deref()
            .map(PathBuf::from)
            .unwrap_or_else(|| project_dir.clone());
        let data_dir = app
            .path()
            .app_data_dir()
            .unwrap_or_else(|_| project_dir.clone());
        Self {
            app,
            workspace,
            project_dir,
            worktree,
            data_dir,
            access,
            thread_id,
            session_id,
            cancel: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Host for one tool call, scoped to the sandbox root the router resolved.
    /// No thread row: checkpoint creation is the harness's job, not a tool's.
    pub fn tool_host(app: &AppHandle, sandbox_root: &str) -> Self {
        Self::new(
            app.clone(),
            PathBuf::from(sandbox_root),
            None,
            Access::ReadWrite,
            None,
            None,
        )
    }

    /// Ask this host's loop to stop at the next checkpoint.
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
    }
}

#[haru_host::async_trait]
impl HaruHost for TauriHost {
    fn workspace(&self) -> &Path {
        &self.workspace
    }

    fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    fn access(&self) -> Access {
        self.access
    }

    fn emit(&self, kind: &str, message: &str) {
        let _ = self.app.emit(
            "haru:host",
            json!({
                "kind": kind,
                "message": message,
                "workspace": self.workspace.to_string_lossy(),
            }),
        );
    }

    fn checkpoint(&self, label: &str) -> Result<Checkpoint, String> {
        let thread_id = self
            .thread_id
            .clone()
            .unwrap_or_else(|| "haru-host".to_string());
        let checkpoint = crate::agent::checkpoints::create_auto_checkpoint(
            &self.app,
            &thread_id,
            &self.project_dir.to_string_lossy(),
            self.worktree.clone(),
            self.session_id.clone(),
            Some(label.to_string()),
        )?;

        // The UI contract: rich `ThreadCheckpoint` payloads on both names.
        // A run with a clean tree creates a checkpoint row with zero changes;
        // the existing UI deliberately stays quiet for those.
        if checkpoint.changed_files > 0 {
            if let Some(session_id) = self.session_id.as_deref() {
                crate::event_bus::session_event(
                    session_id,
                    "session.checkpoint.created",
                    serde_json::to_value(&checkpoint).unwrap_or(serde_json::Value::Null),
                );
            }
            crate::event_bus::publish(
                "agent-stream:checkpoint_created",
                json!({
                    "type": "checkpoint_created",
                    "checkpoint": checkpoint,
                    "session_id": self.session_id.clone(),
                }),
            );
        }

        let short = short_sha(&checkpoint.head);
        Ok(Checkpoint {
            id: checkpoint.id,
            commit: checkpoint.head,
            short,
            branch: checkpoint.branch,
        })
    }

    fn vanta_context(&self, name: &str, include_content: bool) -> Result<String, String> {
        let value = crate::vanta::commands::context_inner(
            &self.workspace.to_string_lossy(),
            name,
            Some(include_content),
        );
        if value.get("available").and_then(|v| v.as_bool()) == Some(true) {
            let text = value
                .get("text")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if text.trim().is_empty() {
                Err(format!(
                    "Vanta resolved '{name}' but produced no context (ambiguous or empty). \
                     Try a qualified name or id:<n>."
                ))
            } else {
                Ok(text)
            }
        } else {
            Err(value
                .get("error")
                .and_then(|v| v.as_str())
                .unwrap_or("no Vanta service")
                .to_string())
        }
    }

    async fn authorize_tool(&self, tool: &str, args: &serde_json::Value) -> Result<(), String> {
        // A read-only host (plan mode, a read-only PR task, a read-only remote
        // grant) refuses writes before any policy prompt: there is nothing to
        // ask about when the answer is already no.
        if let Some(denial) = read_only_denial(self.access, tool, args) {
            return Err(denial);
        }
        crate::agent::permissions::enforce_tool_gate(
            tool,
            args,
            &self.workspace.to_string_lossy(),
            self.session_id.as_deref(),
        )
        .await
    }

    async fn read_file(&self, rel: &str, max_lines: Option<usize>) -> Result<String, String> {
        let result = crate::agent_tools::agent_read_file(
            self.workspace.to_string_lossy().to_string(),
            rel.to_string(),
            max_lines,
        )
        .await?;
        Ok(result.content)
    }

    async fn read_lines(&self, rel: &str, start: usize, end: usize) -> Result<String, String> {
        let result = crate::agent_tools::agent_read_lines(
            self.workspace.to_string_lossy().to_string(),
            rel.to_string(),
            start,
            end,
        )
        .await?;
        Ok(result.content)
    }

    async fn write_file(&self, rel: &str, content: &str) -> Result<(), String> {
        let root = self.workspace.to_string_lossy().to_string();
        let full = if std::path::Path::new(rel).is_absolute() {
            std::path::PathBuf::from(rel)
        } else {
            self.workspace.join(rel)
        };
        crate::agent_tools::check_scope_access(&full, &root, haru_host::RootAccess::Write)?;
        crate::fs_ops::fs_write_file(
            full.to_string_lossy().to_string(),
            content.to_string(),
            Some(root),
        )
        .await?;
        Ok(())
    }

    async fn run_command(
        &self,
        command: &str,
        timeout_secs: u64,
        background: bool,
    ) -> Result<String, String> {
        crate::swarm::tools::run_host_command(
            &self.app,
            &self.workspace.to_string_lossy(),
            command,
            timeout_secs,
            background,
        )
        .await
    }

    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }
}

fn short_sha(head: &str) -> String {
    head.chars().take(8).collect()
}

/// Read-only refusal for one call, if the host is read-only and the call needs
/// write access. Kept pure so the policy is testable without an `AppHandle`.
fn read_only_denial(access: Access, tool: &str, args: &serde_json::Value) -> Option<String> {
    if access == Access::ReadOnly && crate::agent::permissions::requires_write_access(tool, args) {
        Some(
            "host policy: this task is read-only; write tools and command execution are disabled"
                .to_string(),
        )
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::{read_only_denial, short_sha};
    use haru_host::Access;

    #[test]
    fn short_sha_is_stable() {
        let head = "0123456789abcdef0123456789abcdef01234567";
        assert_eq!(short_sha(head), "01234567");
        assert_eq!(short_sha("abc"), "abc");
    }

    #[test]
    fn read_only_host_allows_reads_and_refuses_writes() {
        let args = serde_json::json!({ "path": "src/a.rs" });
        assert!(read_only_denial(Access::ReadOnly, "view_file", &args).is_none());
        assert!(read_only_denial(Access::ReadOnly, "lsp_definition", &args).is_none());
        assert!(read_only_denial(Access::ReadOnly, "browser_click", &args).is_none());
        for tool in [
            "write_to_file",
            "apply_patch",
            "run_command",
            "code_mode",
            "mcp__fs__write",
        ] {
            assert!(
                read_only_denial(Access::ReadOnly, tool, &args).is_some(),
                "{tool}"
            );
        }
        // A writable host has no opinion; the permission gate decides.
        assert!(read_only_denial(Access::ReadWrite, "write_to_file", &args).is_none());
    }
}
