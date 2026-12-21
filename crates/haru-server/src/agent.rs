//! Thin headless adapter over [`haru_runtime`].
//!
//! The multi-turn loop, turn limits, deadline, cancellation, repeated-call
//! detection, JSON action fallback and transcript live in the shared
//! `haru-runtime` crate. This module supplies the three host-specific pieces:
//!
//! * an OpenAI-compatible [`Provider`],
//! * a [`ToolExecutor`] backed by `haru_host::HaruHost`,
//! * an [`EventSink`] that updates the task view and SSE bus.
//!
//! Verification and the artifact/checkpoint bookkeeping stay here because they
//! are host policy, not loop mechanics.

use std::path::Path;

use haru_gateway::TaskKind;
use haru_host::async_trait;
use haru_host::{Access, Checkpoint, HaruHost};
use haru_runtime::{cap, EventSink, ExecutorSnapshot, RunEvent, RunRequest, ToolExecutor};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::provider::{self, OpenAiProvider};
use crate::tools::{self, ToolContext};
use crate::{update_view, Config, CreateTask, TaskStore};

const MAX_CONTEXT_DIFF: usize = 25_000;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Verification {
    pub command: String,
    pub passed: bool,
    pub exit_code: i32,
    pub output_tail: String,
}

pub struct RunOutcome {
    pub answer: String,
    pub turns: u32,
    pub tool_calls: u32,
    pub checkpoint: Option<Checkpoint>,
    pub verification: Option<Verification>,
    pub transcript: Vec<String>,
    pub cancelled: bool,
}

/// Tool calls run through the existing server tool layer, which already
/// enforces path confinement, read-only refusal and checkpoints.
struct ServerExecutor<'a> {
    ctx: ToolContext<'a>,
}

#[async_trait]
impl ToolExecutor for ServerExecutor<'_> {
    async fn execute(&mut self, name: &str, args: &Value) -> Result<String, String> {
        Ok(tools::execute(&mut self.ctx, name, args).await)
    }

    fn cancelled(&self) -> bool {
        self.ctx.host.cancelled()
    }

    fn snapshot(&self) -> ExecutorSnapshot {
        ExecutorSnapshot {
            tool_calls: self.ctx.tool_calls,
            writes: self.ctx.writes,
            checkpoint: self.ctx.checkpoint.as_ref().map(|cp| cp.id.clone()),
            checkpoint_short: self.ctx.checkpoint.as_ref().map(|cp| cp.short.clone()),
        }
    }
}

/// Streams loop progress into the task view and the SSE bus.
struct TaskEventSink<'a> {
    host: &'a dyn HaruHost,
    tasks: &'a TaskStore,
    task_id: &'a str,
}

impl EventSink for TaskEventSink<'_> {
    fn event(&self, event: RunEvent<'_>) {
        match event {
            RunEvent::Turn { turn } => {
                update_view(self.tasks, self.task_id, |view| view.turns = turn);
                self.host.emit("turn", &format!("turn {turn}: model"));
            }
            RunEvent::Tool {
                name,
                ok,
                json_fallback,
                snapshot,
                ..
            } => {
                let message = if json_fallback {
                    format!("{name} (json fallback)")
                } else {
                    format!("{name} {}", if ok { "ok" } else { "error" })
                };
                self.host.emit("tool", &message);
                update_view(self.tasks, self.task_id, |view| {
                    view.tool_calls = snapshot.tool_calls;
                    view.checkpoint = snapshot.checkpoint;
                    view.checkpoint_short = snapshot.checkpoint_short;
                });
            }
            RunEvent::EmptyReply { .. } => {}
        }
    }
}

/// Run one task to completion through the shared runtime.
pub async fn run(
    config: &Config,
    request: &CreateTask,
    host: &dyn HaruHost,
    tasks: &TaskStore,
    task_id: &str,
) -> Result<RunOutcome, String> {
    let writable = request.apply && request.kind != "pr";
    let access = if writable {
        Access::ReadWrite
    } else {
        Access::ReadOnly
    };
    let target = provider::resolve(
        config,
        request.model.as_deref(),
        if writable {
            TaskKind::Coding
        } else {
            TaskKind::General
        },
        writable,
    )?;
    let provider = OpenAiProvider::new(&target)?;
    let mut executor = ServerExecutor {
        ctx: ToolContext {
            host,
            checkpoint: None,
            tool_calls: 0,
            writes: 0,
            ran_command: false,
        },
    };
    let sink = TaskEventSink {
        host,
        tasks,
        task_id,
    };

    let mut run_request = RunRequest::new(
        system_prompt(&request.kind, access),
        initial_message(request, host.workspace()),
    )
    .with_tools(tools::schemas(access));
    run_request.max_turns = request.max_turns.unwrap_or(haru_runtime::DEFAULT_MAX_TURNS);
    run_request.timeout_ms = request
        .timeout_ms
        .unwrap_or(haru_runtime::DEFAULT_TIMEOUT_MS);

    let outcome = haru_runtime::run(&provider, &mut executor, &sink, run_request).await?;
    let mut ctx = executor.ctx;
    let model_tool_calls = ctx.tool_calls;

    let mut verification = None;
    if writable && ctx.writes > 0 {
        if let Some(command) = request
            .verify_command
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            host.emit("verification", command);
            let result = tools::execute(
                &mut ctx,
                "run_command",
                &json!({ "command": command, "timeout_ms": 300_000 }),
            )
            .await;
            let (exit_code, passed) = parse_exit_code(&result);
            verification = Some(Verification {
                command: command.to_string(),
                passed,
                exit_code,
                output_tail: cap(&result, 4_000),
            });
            host.emit("verification", if passed { "passed" } else { "failed" });
        }
    }

    Ok(RunOutcome {
        answer: outcome.answer,
        turns: outcome.turns,
        tool_calls: model_tool_calls,
        checkpoint: ctx.checkpoint,
        verification,
        transcript: outcome.transcript,
        cancelled: outcome.cancelled,
    })
}

fn system_prompt(kind: &str, access: Access) -> String {
    let role = match kind {
        "pr" => {
            "You are HARU PR Reviewer. Review the working-tree change for correctness, regressions, security, performance, API compatibility, error handling, missing tests and repository conventions. Every finding must cite file:line, a severity (blocker/major/minor) and a concrete fix. Do not invent line numbers or test results. End with exactly one of: APPROVE, REQUEST CHANGES, BLOCKED."
        }
        "bug" => {
            "You are HARU Bug Hunter. Reproduce or precisely locate the bug, explain the root cause, make the smallest correct fix, then verify it by running the relevant command or test. Never claim a command passed unless you ran it and saw the output. If evidence is insufficient, say BLOCKED and list exactly what to capture."
        }
        _ => {
            "You are HARU Editor. Implement the goal with the smallest correct change. Read before you write, preserve existing behavior and style, and do not rewrite unrelated code. Verify with a build, test or check command when one exists. Never claim verification you did not run."
        }
    };
    let write_rules = match access {
        Access::ReadOnly => {
            "This task is READ-ONLY: write_file, apply_patch, run_command and checkpoint are disabled. Produce an analysis or a proposed diff in your answer; do not claim you changed files."
        }
        Access::ReadWrite => {
            "Writes and commands are enabled. A git checkpoint is created automatically before the first write. Prefer apply_patch for small edits and write_file for new files. Use run_command for builds and tests."
        }
    };
    format!(
        "{role}\n\n{write_rules}\n\nTools return real command output or file content. Work in short steps: inspect, change, verify. When you are done, reply with a final answer and no tool calls. Use these sections when they apply: ## Summary, ## Changes, ## Verification. Do not paste whole files back unless asked."
    )
}

fn initial_message(request: &CreateTask, workspace: &Path) -> String {
    let context = gather_context(workspace);
    let verify = request
        .verify_command
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|command| {
            format!("\nThe harness will run `{command}` after your edits; make sure it can pass.")
        })
        .unwrap_or_default();
    format!(
        "## Goal\n{}\n{verify}\n\n## Repository state\n{context}\n\nStart by inspecting anything you need. When the change is complete and verified, reply with the final answer and no tool call.",
        request.goal.trim()
    )
}

fn gather_context(workspace: &Path) -> String {
    let mut out = String::new();
    out.push_str("### git status\n");
    out.push_str(&git(workspace, &["status", "--porcelain=v1", "--branch"]));
    out.push_str("\n### diffstat\n");
    out.push_str(&git(workspace, &["diff", "--stat"]));
    out.push_str("\n### diff (truncated)\n");
    let diff = git(workspace, &["diff", "--no-ext-diff", "--no-color"]);
    out.push_str(&cap(&diff, MAX_CONTEXT_DIFF));
    out.push_str("\n### untracked files\n");
    out.push_str(&git(
        workspace,
        &["ls-files", "--others", "--exclude-standard"],
    ));
    out.push_str("\n### top level\n");
    if let Ok(entries) = std::fs::read_dir(workspace) {
        let mut names: Vec<String> = entries
            .filter_map(Result::ok)
            .map(|entry| {
                let mut name = entry.file_name().to_string_lossy().to_string();
                if entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false) {
                    name.push('/');
                }
                name
            })
            .filter(|name| name != ".git")
            .collect();
        names.sort();
        out.push_str(&names.join("\n"));
    }
    cap(&out, 40_000)
}

fn git(workspace: &Path, args: &[&str]) -> String {
    match crate::gitcmd::std_git(workspace).args(args).output() {
        Ok(output) => {
            let text = String::from_utf8_lossy(&output.stdout).to_string();
            if text.trim().is_empty() {
                "(empty)".to_string()
            } else {
                text
            }
        }
        Err(error) => format!("(git failed: {error})"),
    }
}

fn parse_exit_code(result: &str) -> (i32, bool) {
    let first = result.lines().next().unwrap_or_default();
    let code = first
        .strip_prefix("exit code:")
        .and_then(|value| value.trim().parse::<i32>().ok())
        .unwrap_or(-1);
    (code, code == 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exit_code_parses_the_tool_result_header() {
        assert_eq!(parse_exit_code("exit code: 0\nstdout: ok"), (0, true));
        assert_eq!(parse_exit_code("exit code: 2\nstderr: no"), (2, false));
        assert_eq!(parse_exit_code("error: timeout"), (-1, false));
    }

    #[test]
    fn read_only_prompt_forbids_claims_of_edits() {
        let prompt = system_prompt("pr", Access::ReadOnly);
        assert!(prompt.contains("READ-ONLY"));
        assert!(prompt.contains("do not claim you changed files"));
    }
}
