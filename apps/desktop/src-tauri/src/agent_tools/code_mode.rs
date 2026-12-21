//! Code Mode MVP: run JavaScript/TypeScript in a Node subprocess whose tool
//! calls are executed by Rust.
//!
//! The public entry point is [`run`]. It validates the request, writes the
//! script and the embedded runner to a temp directory, starts `node` with a
//! per-run protocol token, and drives a JSON-lines RPC loop:
//!
//! ```text
//! script --haru.read(...)--> runner --call--> Rust callback
//! script <--promise value-- runner <--result-- Rust callback
//! ```
//!
//! Tool execution never happens in Node. That is what lets the eventual agent
//! runtime route Code Mode calls through the same permission gate and tool
//! router as a normal tool call, instead of maintaining a second policy in a
//! JavaScript harness.
//!
//! The one exception is the batch swarm scheduler (`haru.swarm`, canonical
//! `swarm_batch`): `drive` routes those calls into `code_mode_swarm`, which
//! keeps its durable keyed batches in the Aleph database and dispatches every
//! item through the host callback as a canonical `delegate_task` call — the
//! same permission gate, active session and supervision board as a direct
//! delegation. `docs/ALEPH_SWARMS.md` documents the API.
//!
//! The Node process is also started under Node's permission model when the
//! installed Node supports it (22.5+): reads are limited to the project cwd and
//! the per-run temp directory, and filesystem writes, child processes and
//! sockets are denied. Scripts that need those effects must use `haru.write`,
//! `haru.run` and the other tools, which are the calls the host can gate.
//! Set `HARU_CODE_MODE_DISABLE_PERMISSION=1` only for debugging a Node build
//! whose permission model is broken.
//!
//! The script is imported as one ES module, so Node parses it completely before
//! evaluating it: a syntax error anywhere - even after an early side effect -
//! means no statement and no tool call runs. Failures carry a stable
//! machine-readable code ([`CodeModeErrorCode`]) next to the model-facing text.

use std::collections::VecDeque;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::process::Child;
use uuid::Uuid;

mod code_mode_protocol;
mod code_mode_swarm;

pub use code_mode_protocol::{
    catalog_json, find_tool, parse_host_line, parse_runner_line, resolve_call, usage_prompt,
    AliasSpec, CodeModeError, CodeModeErrorCode, HostMessage, OutputStream, ResolvedCall,
    RunnerMessage, ScriptLanguage, ToolSpec, ALIASES, DEFAULT_MAX_OUTPUT_BYTES,
    DEFAULT_TIMEOUT_SECS, MAX_SCRIPT_BYTES, MAX_TIMEOUT_SECS, PROTOCOL_VERSION, TOOL_CATALOG,
};
pub use code_mode_swarm::{
    execute_op as execute_swarm_op, handle_code_mode_call as handle_swarm_call, is_allowed_kind,
    parse_request as parse_swarm_request, BoardView as SwarmBoardView, DispatchOutcome,
    MemorySwarmStore, SqliteSwarmStore, SupervisionHost, SwarmBatch, SwarmHost, SwarmItem,
    SwarmItemSpec, SwarmOp, SwarmRequest, SwarmScope, SwarmStore, ALLOWED_KINDS,
    DEFAULT_CONCURRENCY, DEFAULT_DRAIN_MS, MAX_BATCH_ITEMS, MAX_CONCURRENCY, MAX_DRAIN_MS,
    MAX_RETRIES, SWARM_TOOL,
};

/// A thrown script error or tool failure is model-facing text, not a log file.
const MAX_ERROR_BYTES: usize = 16 * 1024;

/// Per-call cap for a structured result. It is deliberately below the agent
/// bridge's 10 KB rendered-output budget: a single directory listing plus its
/// call-summary line must fit without a second, mid-JSON byte clip.
pub const MAX_STRUCTURED_RESULT_BYTES: usize = 8 * 1024;

/// Per-call cap for plain text results. This matches the old sub-agent bound so
/// existing file-read callers see the same payload size.
pub const MAX_CALL_RESULT_BYTES: usize = 12_000;

/// V8 old-space cap for the runner, in MiB. See `build_command`.
const NODE_MAX_OLD_SPACE_MB: u32 = 512;

/// One Code Mode run.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CodeModeRequest {
    /// `javascript`/`js`/`node` or `typescript`/`ts`. Anything else is refused;
    /// Code Mode never falls back to a shell interpreter.
    pub language: String,
    /// Script source. It is written to a temp file, so argv length limits do
    /// not apply; the size is capped by [`MAX_SCRIPT_BYTES`].
    pub script: String,
    /// Project working directory. Relative paths resolve against the app's
    /// current directory.
    pub cwd: String,
    /// Overall wall-clock limit, including tool callbacks. `0` uses
    /// [`DEFAULT_TIMEOUT_SECS`]; values above [`MAX_TIMEOUT_SECS`] are clamped.
    #[serde(default)]
    pub timeout_secs: u64,
}

impl CodeModeRequest {
    pub fn new(
        language: impl Into<String>,
        script: impl Into<String>,
        cwd: impl Into<String>,
    ) -> Self {
        Self {
            language: language.into(),
            script: script.into(),
            cwd: cwd.into(),
            timeout_secs: DEFAULT_TIMEOUT_SECS,
        }
    }

    pub fn with_timeout(mut self, timeout_secs: u64) -> Self {
        self.timeout_secs = timeout_secs;
        self
    }
}

/// A tool call made by the script, including calls the host refused before
/// invoking the callback.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CodeModeCall {
    /// Runner-assigned call id.
    pub id: u64,
    /// Name as the script used it (`haru.read`, or a canonical tool name).
    pub requested: String,
    /// Canonical tool that was (or would have been) executed.
    pub tool: String,
    /// Normalized canonical arguments.
    pub args: Value,
    pub ok: bool,
    /// Tool result when `ok`; omitted from JSON otherwise.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    /// Error text when not `ok`; omitted from JSON otherwise.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Machine-readable class of `error`, for telemetry and history. The text
    /// above stays the model-facing explanation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_code: Option<CodeModeErrorCode>,
    pub duration_ms: u64,
}

/// Tools whose successful call changes the working tree. Kept in sync with
/// `swarm::tools::modified_files_of` and the router's write classification.
const MUTATING_TOOLS: &[&str] = &[
    "write_to_file",
    "edit_file",
    "apply_patch",
    "edit_lines",
    "apply_multi_patch",
];

/// Whether a successful call to `tool` can change the working tree.
///
/// The single source of truth for the Code Mode mutation list: the result
/// accounting here and the host callback's checkpoint decision in
/// `swarm::tools` both read it, so a new mutating tool cannot be added to one
/// and forgotten in the other.
pub fn mutates_workspace(tool: &str) -> bool {
    MUTATING_TOOLS.contains(&tool)
}

/// Authoritative classification of a Code Mode run.
///
/// This is derived from the per-call outcomes the host recorded, not from the
/// script's stdout, so telemetry, history and the UI can agree on whether a run
/// was a clean success, a partial mutation, or a plain failure. A script that
/// caught a failed call and continued is not a clean success either: it is
/// reported as `CompletedWithFailures`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CodeModeOutcome {
    /// The script finished and every tool call it made succeeded.
    Completed,
    /// The script finished, but one or more tool calls failed.
    CompletedWithFailures,
    /// At least one mutating call succeeded, then the script failed.
    Partial,
    /// The script failed without changing the workspace.
    Failed,
}

impl CodeModeOutcome {
    /// True when the run must not be presented as a clean `ok`.
    pub fn is_partial(self) -> bool {
        matches!(self, Self::CompletedWithFailures | Self::Partial)
    }

    /// True when the script itself failed (as opposed to a handled call).
    pub fn script_failed(self) -> bool {
        matches!(self, Self::Partial | Self::Failed)
    }
}

/// Outcome of a Code Mode run.
///
/// `error` is `Some` for a script-level failure (thrown exception, non-zero
/// runner exit, timeout). Setup and protocol failures are returned as
/// [`CodeModeError`] instead, because no script outcome exists in those cases.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CodeModeResult {
    /// Script stdout, with a `[stderr]` section appended when the script wrote
    /// anything to stderr. Bounded to [`DEFAULT_MAX_OUTPUT_BYTES`].
    pub output: String,
    /// Every call the script made, in order, including failed ones.
    pub calls: Vec<CodeModeCall>,
    pub error: Option<String>,
    /// Machine-readable class of `error`, when there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_code: Option<CodeModeErrorCode>,
}

impl CodeModeResult {
    pub fn succeeded(&self) -> bool {
        self.error.is_none()
    }

    /// Authoritative run outcome, from the host-recorded call table.
    pub fn outcome(&self) -> CodeModeOutcome {
        let mutated = self.mutated_paths();
        let some_call_failed = self.calls.iter().any(|call| !call.ok);
        if self.error.is_some() {
            if mutated.is_empty() {
                CodeModeOutcome::Failed
            } else {
                CodeModeOutcome::Partial
            }
        } else if some_call_failed {
            CodeModeOutcome::CompletedWithFailures
        } else {
            CodeModeOutcome::Completed
        }
    }

    /// Workspace paths changed by calls the host actually completed.
    ///
    /// This is intentionally independent of the script's final status: a script
    /// that wrote two files and then threw still changed those files, and the
    /// run loop must checkpoint, verify and report them. Tools that return an
    /// `Ok` string for an unapplied patch are checked by their result prefix so
    /// a refusal is not counted as a mutation.
    pub fn mutated_paths(&self) -> Vec<String> {
        let mut paths: Vec<String> = Vec::new();
        for call in &self.calls {
            for path in mutated_paths_for_call(call) {
                if !paths.contains(&path) {
                    paths.push(path);
                }
            }
        }
        paths
    }

    /// Compact model-facing result: the script's own output, a failure reason,
    /// and a per-call status table. Full result payloads are only included when
    /// the script printed nothing, because otherwise they duplicate what the
    /// script chose to report and burn context for no gain.
    pub fn render_for_model(&self, max_bytes: usize) -> String {
        let mut text = String::new();
        let output = self.output.trim();
        if !output.is_empty() {
            text.push_str(output);
            if output.len() > 4_000 {
                text.push_str(
                    "\n\n[Large output. For the next call, print counts, names, or only the lines you need.]",
                );
            }
        }
        if let Some(error) = &self.error {
            if !text.is_empty() {
                text.push_str("\n\n");
            }
            text.push_str("Code Mode failed: ");
            text.push_str(&bound_text(error.clone(), MAX_ERROR_BYTES));
            let mutated = self.mutated_paths();
            if !mutated.is_empty() {
                text.push_str("\n\nFiles changed before the failure: ");
                text.push_str(&mutated.join(", "));
            }
        } else if self.calls.iter().any(|call| !call.ok) {
            if !text.is_empty() {
                text.push_str("\n\n");
            }
            text.push_str("Code Mode completed, but some tool calls failed.");
        }
        if !self.calls.is_empty() {
            if !text.is_empty() {
                text.push_str("\n\n");
            }
            text.push_str(&format!("Code Mode calls ({})\n", self.calls.len()));
            for call in &self.calls {
                text.push_str(&format!(
                    "- [{}] {} {} ({} ms)",
                    call.id,
                    call.tool,
                    if call.ok { "ok" } else { "failed" },
                    call.duration_ms
                ));
                if let Some(error) = &call.error {
                    text.push_str(": ");
                    if let Some(code) = call.error_code {
                        text.push_str(&format!("[{code}] "));
                    }
                    text.push_str(&bound_text(error.clone(), 500));
                } else if output.is_empty() {
                    if let Some(result) = &call.result {
                        // A listing is JSON; embedding a byte-clipped JSON
                        // string in the fallback table reproduces the exact
                        // unparseable fragment this change exists to remove.
                        // Summarize it instead, and keep the old bounded form
                        // for every other tool.
                        let rendered = if call.tool == "list_dir" {
                            summarize_listing_result(result).unwrap_or_else(|| result.to_string())
                        } else {
                            result.to_string()
                        };
                        text.push_str("\n  ");
                        text.push_str(&bound_text(rendered, 1200));
                    }
                }
                text.push('\n');
            }
        }
        if text.trim().is_empty() {
            text.push_str(
                "Code Mode completed with no output. Print a compact result next time so the next turn has the data.",
            );
        }
        bound_text(text, max_bytes)
    }
}

/// Paths changed by one host-recorded call, or an empty list when the call was
/// not a successful workspace mutation.
fn mutated_paths_for_call(call: &CodeModeCall) -> Vec<String> {
    if !call.ok || !mutates_workspace(&call.tool) {
        return Vec::new();
    }
    let result_text = call.result.as_ref().and_then(Value::as_str);
    match call.tool.as_str() {
        "apply_multi_patch" => {
            let Some(patches) = call.args.get("patches").and_then(Value::as_array) else {
                return Vec::new();
            };
            let text = result_text.unwrap_or_default();
            patches
                .iter()
                .filter_map(|patch| patch.get("path").and_then(Value::as_str))
                .filter(|path| {
                    // `apply_multi_patch` reports per-entry status as
                    // `OK path (...)` or `FAIL path: ...`; only the OK lines
                    // are mutations. The parenthesis avoids matching a path
                    // that is a prefix of another.
                    text.lines()
                        .any(|line| line.starts_with(&format!("OK {path} (")))
                })
                .map(str::to_string)
                .collect()
        }
        "apply_patch" => result_text
            .filter(|text| text.starts_with("Patch applied"))
            .and_then(|_| call.args.get("path").and_then(Value::as_str))
            .map(|path| vec![path.to_string()])
            .unwrap_or_default(),
        "edit_lines" => result_text
            .filter(|text| text.starts_with("Lines ") && text.contains(" edited"))
            .and_then(|_| call.args.get("path").and_then(Value::as_str))
            .map(|path| vec![path.to_string()])
            .unwrap_or_default(),
        "write_to_file" | "edit_file" => call
            .args
            .get("path")
            .and_then(Value::as_str)
            .map(|path| vec![path.to_string()])
            .unwrap_or_default(),
        _ => Vec::new(),
    }
}

/// Run one Code Mode script.
///
/// `call_tool` is the only way a script can affect the workspace. It receives
/// the canonical tool name and validated arguments, and may return any JSON
/// value (the runner resolves the script's promise with it). An `Err` rejects
/// the script's promise; it does not abort the run unless the script leaves it
/// uncaught.
///
/// The callback is invoked sequentially. The whole run — including a callback
/// that never resolves — is bounded by `request.timeout_secs`, after which the
/// Node process tree is killed.
pub async fn run<F, Fut>(
    request: CodeModeRequest,
    call_tool: F,
) -> Result<CodeModeResult, CodeModeError>
where
    F: Fn(String, Value) -> Fut + Send + Sync,
    Fut: Future<Output = Result<Value, String>> + Send,
{
    let language = ScriptLanguage::parse(&request.language)?;
    if request.script.trim().is_empty() {
        return Err(CodeModeError::InvalidRequest(
            "script must not be empty".to_string(),
        ));
    }
    if request.script.len() > MAX_SCRIPT_BYTES {
        return Err(CodeModeError::ScriptTooLarge {
            size: request.script.len(),
            max: MAX_SCRIPT_BYTES,
        });
    }

    let timeout_secs = normalize_timeout(request.timeout_secs);
    let cwd = resolve_cwd(&request.cwd)?;
    let runtime = resolve_node().ok_or_else(|| {
        tracing::warn!("code_mode: no Node runtime found");
        CodeModeError::NodeUnavailable
    })?;
    tracing::debug!(
        language = language.as_str(),
        timeout_secs,
        "code_mode: starting run"
    );

    if language == ScriptLanguage::TypeScript && !supports_typescript(&runtime.version) {
        return Err(CodeModeError::TypeScriptUnsupported(runtime.version));
    }

    let run_dir = TempRunDir::create()?;
    let runner_path = run_dir.path.join("runner.mjs");
    let script_path = run_dir
        .path
        .join(format!("script.{}", language.file_extension()));
    std::fs::write(&runner_path, include_str!("code_mode_runner.js"))?;
    std::fs::write(&script_path, &request.script)?;
    // `.ts` follows the nearest package.json's module type. Force ESM so
    // top-level await behaves like it does for the `.mjs` JavaScript path.
    std::fs::write(run_dir.path.join("package.json"), "{\"type\":\"module\"}\n")?;

    let token = Uuid::new_v4().simple().to_string();
    let mut command = build_command(
        &runtime,
        language,
        &cwd,
        &run_dir.path,
        &runner_path,
        &script_path,
        &token,
    );

    let mut child = command
        .spawn()
        .map_err(|error| CodeModeError::RunnerSpawn(format!("{}: {error}", runtime.program())))?;

    let (Some(mut stdin), Some(stdout), Some(stderr)) =
        (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        let _ = stop_child(&mut child).await;
        return Err(CodeModeError::RunnerSpawn(
            "child stdio was not piped".to_string(),
        ));
    };

    let stderr_task = tokio::spawn(capture_stderr(stderr));
    let mut state = RunState::new(DEFAULT_MAX_OUTPUT_BYTES);
    let deadline = Instant::now() + Duration::from_secs(timeout_secs);
    let drive_result = tokio::time::timeout(
        Duration::from_secs(timeout_secs),
        drive(
            &mut stdin, stdout, &token, &cwd, deadline, &mut state, &call_tool,
        ),
    )
    .await;

    let mut timed_out = false;
    let mut drive_error = None;
    let mut done = None;
    match drive_result {
        Ok(Ok(outcome)) => done = outcome,
        Ok(Err(error)) => drive_error = Some(error),
        Err(_) => {
            timed_out = true;
            tracing::warn!(timeout_secs, "code_mode: timed out; stopping Node runner");
        }
    }

    // Closing stdin also tells the runner that no more results are coming if
    // it somehow outlived the protocol.
    drop(stdin);

    let exit_status = if timed_out || drive_error.is_some() {
        stop_child(&mut child).await
    } else {
        match tokio::time::timeout(Duration::from_secs(5), child.wait()).await {
            Ok(Ok(status)) => Some(status),
            _ => stop_child(&mut child).await,
        }
    };

    let native_stderr = match tokio::time::timeout(Duration::from_secs(5), stderr_task).await {
        Ok(Ok(text)) => text,
        // The reader task failed or outlived its process. Output already
        // forwarded through the protocol is still in `state`.
        _ => String::new(),
    };

    if let Some(error) = drive_error {
        tracing::warn!(error = %error, "code_mode: runner failure");
        return Err(error);
    }

    let RunState {
        stdout,
        stderr,
        calls,
    } = state;
    let output = bound_text(
        combine_output(stdout.finish(), stderr.finish(), native_stderr),
        DEFAULT_MAX_OUTPUT_BYTES,
    );

    let (error, error_code) = if timed_out {
        (
            Some(format!(
                "Code Mode timed out after {timeout_secs}s and the Node runner was stopped"
            )),
            Some(CodeModeErrorCode::Timeout),
        )
    } else if let Some(done) = done {
        if done.ok {
            (None, None)
        } else {
            let message = bound_text(
                done.error.unwrap_or_else(|| {
                    "Code Mode script failed without reporting an error message".to_string()
                }),
                MAX_ERROR_BYTES,
            );
            let code = CodeModeErrorCode::from_script_error(&message);
            (Some(message), Some(code))
        }
    } else {
        let status = exit_status
            .map(|status| status.to_string())
            .unwrap_or_else(|| "unknown exit status".to_string());
        (
            Some(format!(
                "Code Mode runner exited before reporting a result ({status})"
            )),
            Some(CodeModeErrorCode::RunnerExited),
        )
    };

    tracing::debug!(
        calls = calls.len(),
        output_bytes = output.len(),
        failed = error.is_some(),
        "code_mode: finished"
    );

    Ok(CodeModeResult {
        output,
        calls,
        error,
        error_code,
    })
}

/// Whether a usable Node runtime can be found for Code Mode.
pub fn node_available() -> bool {
    resolve_node().is_some()
}

/// Version reported by the Node runtime Code Mode would use, if any.
pub fn node_version() -> Option<String> {
    resolve_node().map(|runtime| runtime.version)
}

fn normalize_timeout(timeout_secs: u64) -> u64 {
    match timeout_secs {
        0 => DEFAULT_TIMEOUT_SECS,
        secs => secs.min(MAX_TIMEOUT_SECS),
    }
}

fn resolve_cwd(raw: &str) -> Result<PathBuf, CodeModeError> {
    let requested = if raw.trim().is_empty() {
        std::env::current_dir()?
    } else {
        let path = PathBuf::from(raw);
        if path.is_absolute() {
            path
        } else {
            std::env::current_dir()?.join(path)
        }
    };
    let canonical = requested.canonicalize().map_err(|error| {
        CodeModeError::InvalidRequest(format!(
            "working directory '{}' is not accessible: {error}",
            requested.display()
        ))
    })?;
    if !canonical.is_dir() {
        return Err(CodeModeError::InvalidRequest(format!(
            "working directory '{}' is not a directory",
            canonical.display()
        )));
    }
    Ok(crate::shell::strip_unc_prefix(canonical))
}

fn resolve_node() -> Option<crate::lsp::managed::node::NodeRuntime> {
    if let Ok(explicit) = std::env::var("HARU_CODE_MODE_NODE") {
        let path = PathBuf::from(explicit);
        if path.is_file() {
            let version = crate::lsp::managed::node::run_version_probe(&path)
                .unwrap_or_else(|| "unknown".to_string());
            return Some(crate::lsp::managed::node::NodeRuntime {
                version,
                executable: path,
                sha256: String::new(),
                managed: false,
            });
        }
    }
    if let Some(runtime) = crate::lsp::managed::node::installed() {
        return Some(runtime);
    }
    if let Some(runtime) = crate::lsp::managed::node::system_runtime() {
        return Some(runtime);
    }
    crate::lsp::managed::node::which("node").map(|path| {
        let executable = PathBuf::from(path);
        let version = crate::lsp::managed::node::run_version_probe(&executable)
            .unwrap_or_else(|| "unknown".to_string());
        crate::lsp::managed::node::NodeRuntime {
            version,
            executable,
            sha256: String::new(),
            managed: false,
        }
    })
}

fn build_command(
    runtime: &crate::lsp::managed::node::NodeRuntime,
    language: ScriptLanguage,
    cwd: &Path,
    run_dir: &Path,
    runner_path: &Path,
    script_path: &Path,
    token: &str,
) -> tokio::process::Command {
    let mut args: Vec<std::ffi::OsString> = Vec::new();

    // Tool results are already bounded (12 KB per call, 200 KB of output), so
    // a script that needs more than this is runaway. The cap turns that into a
    // fast V8 OOM instead of multi-gigabyte pressure on the machine.
    args.push(format!("--max-old-space-size={NODE_MAX_OLD_SPACE_MB}").into());

    if permission_model_enabled() && supports_permission_model(&runtime.version) {
        args.push("--permission".into());
        args.push(format!("--allow-fs-read={}", path_arg(cwd)).into());
        args.push(format!("--allow-fs-read={}", path_arg(run_dir)).into());
    }
    if language == ScriptLanguage::TypeScript && needs_strip_types_flag(&runtime.version) {
        args.push("--experimental-strip-types".into());
    }
    args.push(runner_path.as_os_str().to_owned());

    let mut command = crate::proc::hidden_cmd(&runtime.program());
    command
        .args(&args)
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // Do not hand the app's environment (provider keys, session tokens) to
    // model-written code. OS basics stay so Node and module loading work;
    // anything secret must travel through the tool callback.
    apply_isolated_env(&mut command);
    command
        .env("HARU_CODE_MODE_TOKEN", token)
        .env("HARU_CODE_MODE_SCRIPT", script_path)
        .env("HARU_CODE_MODE_LANGUAGE", language.as_str());

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // A dedicated process group lets the timeout path kill every process
        // the script started, not just the Node leader.
        command.process_group(0);
    }

    let mut tokio_command = tokio::process::Command::from(command);
    // If the caller's task is cancelled, do not leave a Node process behind.
    // The timeout path additionally kills the whole tree.
    tokio_command.kill_on_drop(true);
    tokio_command
}

fn path_arg(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// The only parent environment a Code Mode script may see. Everything else —
/// provider keys, session tokens, `NODE_OPTIONS`, proxy credentials — is
/// dropped before the child starts. `HARU_CODE_MODE_*` is added separately.
///
/// The names are the OS basics Node and its module loader need; secrets belong
/// behind the Rust tool callback, not in `process.env`.
const PRESERVED_ENV_VARS: &[&str] = &[
    "PATH",
    "SystemRoot",
    "WINDIR",
    "SystemDrive",
    "TEMP",
    "TMP",
    "TMPDIR",
    "HOME",
    "USERPROFILE",
    "HOMEDRIVE",
    "HOMEPATH",
    "APPDATA",
    "LOCALAPPDATA",
    "PATHEXT",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "TZ",
];

/// Give a child only the OS basics Node and its module loader need.
///
/// Provider keys, session tokens, `NODE_OPTIONS` and proxy credentials never
/// reach model-written code. Used by the runner's command builder so every
/// child it starts shares one environment policy.
fn apply_isolated_env(command: &mut std::process::Command) {
    command.env_clear();
    for key in PRESERVED_ENV_VARS {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
}

fn permission_model_enabled() -> bool {
    !matches!(
        std::env::var("HARU_CODE_MODE_DISABLE_PERMISSION")
            .unwrap_or_default()
            .as_str(),
        "1" | "true" | "TRUE"
    )
}

fn semver_major_minor(version: &str) -> Option<(u32, u32)> {
    let core = version.trim().trim_start_matches('v');
    let mut parts = core.split(['.', '-', '+']);
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next().and_then(|part| part.parse().ok()).unwrap_or(0);
    Some((major, minor))
}

fn supports_permission_model(version: &str) -> bool {
    matches!(semver_major_minor(version), Some((major, minor)) if major > 22 || (major == 22 && minor >= 5))
}

fn supports_typescript(version: &str) -> bool {
    match semver_major_minor(version) {
        Some((major, minor)) => major > 22 || (major == 22 && minor >= 6),
        // An unknown version came from a probe that could not run `--version`.
        // Try the import; Node will produce the clearer error if it is too old.
        None => true,
    }
}

fn needs_strip_types_flag(version: &str) -> bool {
    match semver_major_minor(version) {
        Some((22, minor)) => minor >= 6,
        Some((23, minor)) => minor < 6,
        _ => false,
    }
}

struct DoneOutcome {
    ok: bool,
    error: Option<String>,
}

struct RunState {
    stdout: BoundedOutput,
    stderr: BoundedOutput,
    calls: Vec<CodeModeCall>,
}

impl RunState {
    fn new(max_output_bytes: usize) -> Self {
        Self {
            stdout: BoundedOutput::new(max_output_bytes),
            stderr: BoundedOutput::new(max_output_bytes),
            calls: Vec::new(),
        }
    }

    fn push_output(&mut self, stream: OutputStream, text: &str) {
        match stream {
            OutputStream::Stdout => self.stdout.push(text),
            OutputStream::Stderr => self.stderr.push(text),
        }
    }
}

async fn drive<F, Fut, W, R>(
    stdin: &mut W,
    stdout: R,
    token: &str,
    project_dir: &Path,
    deadline: Instant,
    state: &mut RunState,
    call_tool: &F,
) -> Result<Option<DoneOutcome>, CodeModeError>
where
    W: AsyncWrite + Unpin,
    R: AsyncRead + Unpin,
    F: Fn(String, Value) -> Fut + Send + Sync,
    Fut: Future<Output = Result<Value, String>> + Send,
{
    let mut lines = BufReader::new(stdout);
    let mut line_buffer = Vec::new();
    loop {
        let line = match next_lossy_line(&mut lines, &mut line_buffer).await? {
            Some(line) => line,
            None => return Ok(None),
        };

        match parse_runner_line(&line, token)? {
            None => {
                // Raw output not wrapped by the runner (for example a V8
                // diagnostic written before the stream was patched).
                state.stdout.push(&line);
                state.stdout.push("\n");
            }
            Some(RunnerMessage::Ready { version }) => {
                if version != PROTOCOL_VERSION {
                    return Err(CodeModeError::Protocol(format!(
                        "runner protocol version {version} does not match host version {PROTOCOL_VERSION}"
                    )));
                }
            }
            Some(RunnerMessage::Out { stream, text }) => state.push_output(stream, &text),
            Some(RunnerMessage::Call { id, tool, args }) => {
                let started = Instant::now();
                let requested = tool.clone();
                let original_args = args.clone();

                let (ok, value, error, canonical, error_code) = match resolve_call(&tool, args) {
                    Ok(call) => {
                        // The batch swarm scheduler lives in the host process:
                        // it persists batches and routes every item through the
                        // host callback as a canonical `delegate_task` call, so
                        // each item passes the same permission gate and session
                        // context as a direct call. It never reaches the tool
                        // router as its own tool.
                        let outcome = if call.tool == code_mode_swarm::SWARM_TOOL {
                            code_mode_swarm::handle_code_mode_call(
                                project_dir,
                                call.args.clone(),
                                call_tool,
                                Some(deadline),
                            )
                            .await
                        } else {
                            call_tool(call.tool.clone(), call.args.clone()).await
                        };
                        match outcome {
                            Ok(value) => (true, Some(value), None, call.tool, None),
                            Err(error) => (
                                false,
                                None,
                                Some(bound_text(error, MAX_ERROR_BYTES)),
                                call.tool,
                                Some(CodeModeErrorCode::ToolError),
                            ),
                        }
                    }
                    Err(error) => (
                        false,
                        None,
                        Some(error.to_string()),
                        requested.clone(),
                        Some(CodeModeErrorCode::InvalidCall),
                    ),
                };

                let message = HostMessage::Result {
                    id,
                    ok,
                    value: value.clone(),
                    error: error.clone(),
                };
                let encoded = message.encode()?;
                let delivered = match stdin.write_all(encoded.as_bytes()).await {
                    Ok(()) => stdin.flush().await,
                    Err(error) => Err(error),
                };
                if let Err(error) = delivered {
                    // The runner's stdin is gone (it exited or crashed) before
                    // this result could be delivered. Keep the call in the
                    // table and keep reading: a `done` line already in the pipe
                    // is still the script's real outcome, and a closed channel
                    // is not a reason to discard the mutations this run made.
                    tracing::debug!(%error, "code_mode: tool result could not be delivered");
                }

                let duration_ms = started.elapsed().as_millis() as u64;
                tracing::debug!(tool = %canonical, ok, duration_ms, "code_mode: tool call");
                state.calls.push(CodeModeCall {
                    id,
                    requested,
                    tool: canonical,
                    args: original_args,
                    ok,
                    result: value,
                    error,
                    error_code,
                    duration_ms,
                });
            }
            Some(RunnerMessage::Done { ok, error }) => {
                return Ok(Some(DoneOutcome { ok, error }));
            }
        }
    }
}

/// Read one line as lossy UTF-8.
///
/// [`AsyncBufReadExt::lines`] turns invalid UTF-8 into an I/O error, which
/// aborts the whole run when a script writes a binary buffer to fd 1 (a write
/// that bypasses the runner's patched `process.stdout`). Output is diagnostic
/// text, so replacement characters are the right answer; only a real read
/// failure stays an error.
async fn next_lossy_line<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    buffer: &mut Vec<u8>,
) -> std::io::Result<Option<String>> {
    buffer.clear();
    if reader.read_until(b'\n', buffer).await? == 0 {
        return Ok(None);
    }
    if buffer.last() == Some(&b'\n') {
        buffer.pop();
        if buffer.last() == Some(&b'\r') {
            buffer.pop();
        }
    }
    Ok(Some(String::from_utf8_lossy(buffer).into_owned()))
}

async fn capture_stderr(stderr: tokio::process::ChildStderr) -> String {
    let mut output = BoundedOutput::new(DEFAULT_MAX_OUTPUT_BYTES);
    let mut lines = BufReader::new(stderr);
    let mut line_buffer = Vec::new();
    loop {
        match next_lossy_line(&mut lines, &mut line_buffer).await {
            Ok(Some(line)) => {
                output.push(&line);
                output.push("\n");
            }
            Ok(None) | Err(_) => break,
        }
    }
    output.finish()
}

async fn stop_child(child: &mut Child) -> Option<ExitStatus> {
    if let Some(pid) = child.id() {
        kill_process_tree(pid).await;
    }
    match tokio::time::timeout(Duration::from_secs(5), child.wait()).await {
        Ok(Ok(status)) => Some(status),
        _ => {
            let _ = child.start_kill();
            let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
            None
        }
    }
}

async fn kill_process_tree(pid: u32) {
    #[cfg(windows)]
    {
        // `child.kill()` only terminates the Node leader. A script that used a
        // child process before the permission model was available must not
        // leave grandchildren behind, so use taskkill's tree switch.
        let _ = tokio::task::spawn_blocking(move || {
            crate::proc::hidden_cmd("taskkill.exe")
                .args(["/PID", &pid.to_string(), "/T", "/F"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
        })
        .await;
    }

    #[cfg(unix)]
    {
        // The child was started as its own process-group leader.
        unsafe {
            libc::kill(-(pid as i32), libc::SIGKILL);
        }
    }

    #[cfg(not(any(windows, unix)))]
    {
        let _ = pid;
    }
}

fn combine_output(stdout: String, stderr: String, native_stderr: String) -> String {
    let mut stderr = stderr;
    if !native_stderr.trim().is_empty() {
        if !stderr.is_empty() && !stderr.ends_with('\n') {
            stderr.push('\n');
        }
        stderr.push_str(&native_stderr);
    }
    if stderr.is_empty() {
        return stdout;
    }
    let mut output = stdout;
    if !output.is_empty() && !output.ends_with('\n') {
        output.push('\n');
    }
    output.push_str("[stderr]\n");
    output.push_str(&stderr);
    output
}

/// Final ceiling for [`CodeModeResult::output`]. stdout, stderr and native
/// process stderr are captured separately, so the combined text can exceed one
/// stream's budget; this is the one bound the caller sees.
fn bound_text(text: String, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text;
    }
    let mut output = BoundedOutput::new(max_bytes);
    output.push(&text);
    output.finish()
}

/// Convert one raw tool result into the value the runner resolves the script's
/// promise with.
///
/// `list_dir` is the one catalog result whose host form is JSON. The generic
/// sub-agent bound used to slice that text at a byte offset, which cut the JSON
/// mid-token and left the script with a string `JSON.parse` could not read. A
/// failed parse made the model retry the listing instead of using it.
///
/// This keeps a complete listing byte-for-byte (so existing `JSON.parse` and
/// `haru.tool('list_dir')` callers are unchanged), and truncates an oversized
/// listing at entry boundaries into a self-describing envelope
/// `{path, entries, total, returned, truncated, note}`. The result is always
/// valid JSON.
pub fn tool_result_value(tool: &str, args: &Value, output: String) -> Value {
    if tool == "list_dir" {
        if let Some(valid_json) = bound_listing_json(&output, args, MAX_STRUCTURED_RESULT_BYTES) {
            return Value::String(valid_json);
        }
    }
    Value::String(bound_text(output, MAX_CALL_RESULT_BYTES))
}

/// One-line fallback summary for a directory listing, used when the script
/// printed nothing and the result table would otherwise embed clipped JSON.
fn summarize_listing_result(result: &Value) -> Option<String> {
    let parsed: Value = serde_json::from_str(result.as_str()?).ok()?;
    let (entries, total, truncated) = match &parsed {
        Value::Array(entries) => (entries, entries.len(), false),
        Value::Object(_) => {
            let entries = parsed.get("entries")?.as_array()?;
            let total = parsed
                .get("total")
                .and_then(Value::as_u64)
                .unwrap_or(entries.len() as u64) as usize;
            let truncated = parsed
                .get("truncated")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            (entries, total, truncated)
        }
        _ => return None,
    };
    let mut summary = if entries.len() == total {
        format!("{total} entries")
    } else {
        format!("{} of {total} entries", entries.len())
    };
    if truncated {
        summary.push_str(" (truncated)");
    }
    let names: Vec<&str> = entries
        .iter()
        .take(5)
        .filter_map(|entry| entry.get("name").and_then(Value::as_str))
        .collect();
    if !names.is_empty() {
        summary.push_str("; first: ");
        summary.push_str(&names.join(", "));
    }
    Some(summary)
}

/// Return `raw` unchanged when it is a complete, in-budget directory listing;
/// otherwise parse it and keep only whole entries. `None` means the host did
/// not return a JSON array, so the caller falls back to plain-text truncation.
fn bound_listing_json(raw: &str, args: &Value, max_bytes: usize) -> Option<String> {
    let entries: Vec<Value> = serde_json::from_str(raw).ok()?;
    if raw.len() <= max_bytes {
        return Some(raw.to_string());
    }
    Some(bound_listing_entries(entries, args, max_bytes))
}

fn bound_listing_entries(entries: Vec<Value>, args: &Value, max_bytes: usize) -> String {
    let total = entries.len();
    let path = args
        .get("path")
        .and_then(Value::as_str)
        .unwrap_or(".")
        .to_string();
    let note = "Directory listing truncated: showing {shown} of {total} entries. \
                List a subdirectory or use find_files with a narrower pattern.";

    // Reserve room for the envelope, numbers, path and note. The estimate is
    // only a fast prefilter; the loop below verifies the serialized envelope
    // fits before returning it.
    let overhead = 320usize;
    let mut kept: Vec<Value> = Vec::new();
    let mut used = 0usize;
    for entry in entries {
        let entry_bytes = serde_json::to_string(&entry)
            .map(|text| text.len() + 1)
            .unwrap_or(usize::MAX);
        if !kept.is_empty() && used.saturating_add(entry_bytes).saturating_add(overhead) > max_bytes
        {
            break;
        }
        used = used.saturating_add(entry_bytes);
        kept.push(entry);
    }

    let mut shown = kept.len();
    let mut envelope = serde_json::json!({
        "path": path,
        "entries": kept,
        "total": total,
        "returned": shown,
        "truncated": shown < total,
        "note": note.replace("{shown}", &shown.to_string()).replace("{total}", &total.to_string()),
    });

    // A long path or many digits can still push the envelope over the cap.
    while serde_json::to_vec(&envelope)
        .map(|bytes| bytes.len())
        .unwrap_or(usize::MAX)
        > max_bytes
    {
        let empty = match envelope.get_mut("entries").and_then(Value::as_array_mut) {
            Some(items) if !items.is_empty() => {
                items.pop();
                shown = items.len();
                false
            }
            _ => true,
        };
        if empty {
            break;
        }
        envelope["returned"] = serde_json::json!(shown);
        envelope["truncated"] = serde_json::json!(true);
    }

    serde_json::to_string(&envelope).unwrap_or_else(|_| {
        "{\"entries\":[],\"total\":0,\"returned\":0,\"truncated\":true,\
         \"note\":\"Directory listing could not be encoded.\"}"
            .to_string()
    })
}

/// Drop a trailing incomplete UTF-8 sequence produced by cutting `bytes`.
///
/// Only an incomplete-at-end error is trimmed. Real invalid bytes in the source
/// still go through `from_utf8_lossy`, so a malformed child stream is reported
/// rather than silently hidden.
fn trim_partial_utf8_head(bytes: &[u8]) -> &[u8] {
    match std::str::from_utf8(bytes) {
        Ok(_) => bytes,
        Err(error) if error.error_len().is_none() => &bytes[..error.valid_up_to()],
        Err(_) => bytes,
    }
}

/// Drop leading continuation bytes left when a tail buffer starts mid-character.
fn trim_partial_utf8_tail(bytes: &[u8]) -> &[u8] {
    let mut start = 0;
    while start < bytes.len() && (bytes[start] & 0b1100_0000) == 0b1000_0000 {
        start += 1;
    }
    &bytes[start..]
}

/// Output buffer that keeps the head and tail and drops the middle. Keeping
/// both ends matters for a build log: the first error and the final failure are
/// usually more useful than the middle of the compiler's progress spam.
struct BoundedOutput {
    max_bytes: usize,
    head_limit: usize,
    tail_limit: usize,
    head: Vec<u8>,
    tail: VecDeque<u8>,
    total_bytes: usize,
}

impl BoundedOutput {
    fn new(max_bytes: usize) -> Self {
        let max_bytes = max_bytes.max(1);
        let head_limit = max_bytes * 3 / 4;
        let tail_limit = max_bytes - head_limit;
        Self {
            max_bytes,
            head_limit,
            tail_limit,
            head: Vec::new(),
            tail: VecDeque::new(),
            total_bytes: 0,
        }
    }

    fn push(&mut self, text: &str) {
        let bytes = text.as_bytes();
        self.total_bytes = self.total_bytes.saturating_add(bytes.len());
        for &byte in bytes {
            if self.head.len() < self.head_limit {
                self.head.push(byte);
            } else {
                self.tail.push_back(byte);
                if self.tail.len() > self.tail_limit {
                    self.tail.pop_front();
                }
            }
        }
    }

    fn finish(mut self) -> String {
        let truncated = self.total_bytes > self.max_bytes;
        // The byte budget can land inside a multi-byte character. Trim the
        // split sequence at each edge before decoding so truncation never
        // introduces a U+FFFD into otherwise valid script output.
        let head = String::from_utf8_lossy(trim_partial_utf8_head(&self.head)).into_owned();
        let tail = String::from_utf8_lossy(trim_partial_utf8_tail(self.tail.make_contiguous()))
            .into_owned();
        if truncated {
            format!(
                "{head}\n… [code mode output truncated: {} bytes total, limit {} bytes] …\n{tail}",
                self.total_bytes, self.max_bytes
            )
        } else {
            let mut output = head;
            output.push_str(&tail);
            output
        }
    }
}

struct TempRunDir {
    path: PathBuf,
}

impl TempRunDir {
    fn create() -> Result<Self, CodeModeError> {
        let base = std::env::temp_dir().join("haru-code-mode");
        std::fs::create_dir_all(&base)?;
        let path = base.join(Uuid::new_v4().simple().to_string());
        std::fs::create_dir_all(&path)?;
        // Node's permission model compares the canonical path of the imported
        // script with the `--allow-fs-read` entries. On macOS `/var` is a
        // symlink to `/private/var`; an uncanonicalised temp path would make
        // the runner deny its own script.
        let path = path.canonicalize()?;
        Ok(Self {
            path: crate::shell::strip_unc_prefix(path),
        })
    }
}

impl Drop for TempRunDir {
    fn drop(&mut self) {
        // Best effort: a killed child can hold a file handle for a moment on
        // Windows. A leftover temp directory is preferable to failing a run.
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// Legacy editor command path.
///
/// This is not the agent-facing Code Mode entry point. It runs a script from
/// the editor's "run code" action and has no `haru` object, no tool callback
/// and no protocol. Agent Code Mode uses [`run`].
pub struct CodeModeRunner;

impl CodeModeRunner {
    /// Executes a temporary programmatic script (Python/Node/PowerShell) in a
    /// single turn.
    pub fn run_script(language: &str, code: &str, cwd: &str) -> anyhow::Result<String> {
        let (cmd_name, arg_flag) = match language {
            "python" | "py" => ("python", "-c"),
            "javascript" | "js" | "node" => ("node", "-e"),
            "powershell" | "ps1" => ("powershell.exe", "-Command"),
            other => {
                return Err(anyhow::anyhow!(
                    "Unsupported code-mode language '{}'. Supported: python, javascript, powershell.",
                    other
                ));
            }
        };

        let output = crate::proc::hidden_cmd(cmd_name)
            .arg(arg_flag)
            .arg(code)
            .current_dir(cwd)
            .output()?;

        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);

        if output.status.success() {
            Ok(format!("=== CODE MODE SUCCESS ===\n{}", stdout))
        } else {
            Ok(format!(
                "=== CODE MODE ERROR ===\nSTDOUT:\n{}\nSTDERR:\n{}",
                stdout, stderr
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::{Arc, Mutex};

    fn script_request(language: &str, script: &str, timeout_secs: u64) -> CodeModeRequest {
        CodeModeRequest {
            language: language.to_string(),
            script: script.to_string(),
            cwd: env!("CARGO_MANIFEST_DIR").to_string(),
            timeout_secs,
        }
    }

    // ── pure unit tests ──────────────────────────────────────────────────────

    #[test]
    fn output_buffer_keeps_head_and_tail_and_is_bounded() {
        let mut small = BoundedOutput::new(64);
        small.push("hello");
        assert_eq!(small.finish(), "hello");

        let mut large = BoundedOutput::new(64);
        large.push(&"a".repeat(1000));
        let text = large.finish();
        assert!(text.contains("truncated"), "{text}");
        assert!(text.starts_with("aaaa"), "{text}");
        assert!(text.ends_with("aaaa"), "{text}");
        // 64 bytes of payload plus the marker and its numbers.
        assert!(text.len() < 300, "unexpected length {}", text.len());
    }

    #[test]
    fn bounded_output_does_not_split_multibyte_characters() {
        for unit in ["é", "字", "🚀"] {
            let mut output = BoundedOutput::new(64);
            output.push(&unit.repeat(200));
            let text = output.finish();
            assert!(
                !text.contains('\u{FFFD}'),
                "truncation split {unit:?}: {text}"
            );
            assert!(text.contains("truncated"), "{text}");
        }
    }

    #[test]
    fn complete_listing_keeps_its_existing_json_array_shape() {
        let raw = serde_json::to_string_pretty(&json!([
            { "name": "a.rs", "path": "src/a.rs", "is_dir": false, "size_bytes": 12, "extension": "rs" },
            { "name": "src", "path": "src", "is_dir": true, "size_bytes": null, "extension": null }
        ]))
        .unwrap();
        let value = tool_result_value("list_dir", &json!({ "path": "." }), raw.clone());
        assert_eq!(value.as_str(), Some(raw.as_str()));
        let parsed: Vec<Value> = serde_json::from_str(value.as_str().unwrap()).unwrap();
        assert_eq!(parsed.len(), 2);
    }

    #[test]
    fn oversized_unicode_listing_is_valid_json_truncated_at_entries() {
        let entries: Vec<Value> = (0..5_000)
            .map(|index| {
                json!({
                    "name": format!("文件-{index}-🚀.rs"),
                    "path": format!("C:/项目/文件-{index}-🚀.rs"),
                    "is_dir": index % 2 == 0,
                    "size_bytes": index,
                    "extension": "rs",
                })
            })
            .collect();
        let raw = serde_json::to_string_pretty(&entries).unwrap();
        assert!(raw.len() > MAX_STRUCTURED_RESULT_BYTES);

        let value = tool_result_value("list_dir", &json!({ "path": "." }), raw);
        let text = value.as_str().expect("listing is JSON text");
        assert!(
            text.len() <= MAX_STRUCTURED_RESULT_BYTES,
            "{} bytes exceeds cap",
            text.len()
        );
        assert!(!text.contains('\u{FFFD}'), "unicode was split");

        let parsed: Value = serde_json::from_str(text).expect("valid JSON envelope");
        assert_eq!(parsed["total"], 5_000);
        assert_eq!(parsed["truncated"], true);
        let returned = parsed["entries"].as_array().unwrap().len();
        assert_eq!(parsed["returned"], returned);
        assert!(returned > 0 && returned < 5_000, "returned {returned}");
        for entry in parsed["entries"].as_array().unwrap() {
            assert!(entry["name"].as_str().unwrap().ends_with(".rs"));
            assert!(entry["path"].as_str().unwrap().starts_with("C:/项目/"));
        }
    }

    #[test]
    fn malformed_listing_falls_back_to_bounded_text_not_invalid_json() {
        let raw = "[{\"name\":\"a\"},".repeat(2_000);
        let value = tool_result_value("list_dir", &json!({ "path": "." }), raw);
        let text = value.as_str().expect("fallback text");
        assert!(text.len() < MAX_CALL_RESULT_BYTES + 300, "{}", text.len());
        assert!(text.contains("code mode output truncated"), "{text}");
    }

    #[test]
    fn plain_tool_results_keep_the_previous_text_bound() {
        let value = tool_result_value("view_file", &json!({ "path": "a.rs" }), "x".repeat(50_000));
        let text = value.as_str().expect("text result");
        assert!(text.contains("code mode output truncated"), "{text}");
        assert!(text.len() < MAX_CALL_RESULT_BYTES + 300, "{}", text.len());
        assert_eq!(
            tool_result_value("view_file", &json!({ "path": "a.rs" }), "short".to_string())
                .as_str(),
            Some("short")
        );
    }

    #[test]
    fn model_rendering_includes_failures_and_call_status() {
        let result = CodeModeResult {
            output: "{\"files\":2}".to_string(),
            calls: vec![
                CodeModeCall {
                    id: 1,
                    requested: "haru.read".to_string(),
                    tool: "view_file".to_string(),
                    args: json!({ "path": "a.rs" }),
                    ok: true,
                    result: Some(Value::String("ok".to_string())),
                    error: None,
                    error_code: None,
                    duration_ms: 3,
                },
                CodeModeCall {
                    id: 2,
                    requested: "haru.run".to_string(),
                    tool: "run_command".to_string(),
                    args: json!({ "command": "false" }),
                    ok: false,
                    result: None,
                    error: Some("exit code 1".to_string()),
                    error_code: Some(CodeModeErrorCode::ToolError),
                    duration_ms: 9,
                },
            ],
            error: Some("script threw".to_string()),
            error_code: Some(CodeModeErrorCode::ScriptError),
        };
        let rendered = result.render_for_model(4096);
        assert!(rendered.contains("{\"files\":2}"), "{rendered}");
        assert!(
            rendered.contains("Code Mode failed: script threw"),
            "{rendered}"
        );
        assert!(rendered.contains("[1] view_file ok"), "{rendered}");
        assert!(rendered.contains("[2] run_command failed"), "{rendered}");
        assert!(rendered.contains("[tool_error] exit code 1"), "{rendered}");
    }

    fn recorded_call(
        id: u64,
        tool: &str,
        args: Value,
        ok: bool,
        result: Option<Value>,
        error: Option<&str>,
    ) -> CodeModeCall {
        CodeModeCall {
            id,
            requested: format!("haru.{tool}"),
            tool: tool.to_string(),
            args,
            ok,
            result,
            error: error.map(str::to_string),
            error_code: None,
            duration_ms: 1,
        }
    }

    #[test]
    fn quality_check_calls_are_not_workspace_mutations() {
        let call = recorded_call(
            1,
            "quality.check",
            json!({ "scope": "changed_files" }),
            true,
            Some(json!({ "findings": [] })),
            None,
        );
        assert!(mutated_paths_for_call(&call).is_empty());
        let result = CodeModeResult {
            output: String::new(),
            calls: vec![call],
            error: None,
            error_code: None,
        };
        assert!(result.mutated_paths().is_empty());
        assert_eq!(result.outcome(), CodeModeOutcome::Completed);
    }

    #[test]
    fn partial_mutation_remains_accounted_when_the_script_throws() {
        let result = CodeModeResult {
            output: String::new(),
            calls: vec![recorded_call(
                1,
                "write_to_file",
                json!({ "path": "hello.txt", "content": "pre-existing dirty content" }),
                true,
                Some(json!("File written successfully: hello.txt")),
                None,
            )],
            error: Some("boom".to_string()),
            error_code: Some(CodeModeErrorCode::ScriptError),
        };

        assert_eq!(result.outcome(), CodeModeOutcome::Partial);
        assert_eq!(result.mutated_paths(), vec!["hello.txt".to_string()]);
        let rendered = result.render_for_model(4_096);
        assert!(
            rendered.contains("Files changed before the failure: hello.txt"),
            "{rendered}"
        );
        assert!(rendered.contains("Code Mode failed: boom"), "{rendered}");
    }

    #[test]
    fn a_handled_failed_call_is_not_a_clean_success() {
        let result = CodeModeResult {
            output: "caught".to_string(),
            calls: vec![
                recorded_call(
                    1,
                    "view_file",
                    json!({ "path": "a.rs" }),
                    true,
                    Some(json!("content")),
                    None,
                ),
                recorded_call(
                    2,
                    "edit_file",
                    json!({ "path": "a.rs", "old_text": "x", "new_text": "y" }),
                    false,
                    None,
                    Some("old_text not found"),
                ),
            ],
            error: None,
            error_code: None,
        };

        assert_eq!(result.outcome(), CodeModeOutcome::CompletedWithFailures);
        assert!(result.mutated_paths().is_empty());
        assert!(
            result
                .render_for_model(4_096)
                .contains("Code Mode completed, but some tool calls failed."),
            "{}",
            result.render_for_model(4_096)
        );
    }

    #[test]
    fn a_nonmutating_run_has_no_paths_and_is_a_clean_success() {
        let result = CodeModeResult {
            output: "ok".to_string(),
            calls: vec![recorded_call(
                1,
                "view_file",
                json!({ "path": "a.rs" }),
                true,
                Some(json!("content")),
                None,
            )],
            error: None,
            error_code: None,
        };

        assert_eq!(result.outcome(), CodeModeOutcome::Completed);
        assert!(result.mutated_paths().is_empty());
    }

    #[test]
    fn a_refused_patch_is_not_counted_as_a_mutation() {
        let result = CodeModeResult {
            output: String::new(),
            calls: vec![recorded_call(
                1,
                "apply_patch",
                json!({ "path": "a.rs", "patch": "..." }),
                true,
                Some(json!("Patch failed: context did not match")),
                None,
            )],
            error: Some("script followed the refusal with a throw".to_string()),
            error_code: Some(CodeModeErrorCode::ScriptError),
        };

        assert_eq!(result.outcome(), CodeModeOutcome::Failed);
        assert!(result.mutated_paths().is_empty());
    }

    #[test]
    fn multi_patch_reports_only_the_paths_that_applied() {
        let result = CodeModeResult {
            output: String::new(),
            calls: vec![recorded_call(
                1,
                "apply_multi_patch",
                json!({ "patches": [
                    { "path": "src/a.rs", "old_text": "a", "new_text": "b" },
                    { "path": "src/b.rs", "old_text": "c", "new_text": "d" }
                ] }),
                true,
                Some(json!(
                    "OK src/a.rs (exact)\nFAIL src/b.rs: old_text not found"
                )),
                None,
            )],
            error: Some("boom".to_string()),
            error_code: Some(CodeModeErrorCode::ScriptError),
        };

        assert_eq!(result.outcome(), CodeModeOutcome::Partial);
        assert_eq!(result.mutated_paths(), vec!["src/a.rs".to_string()]);
    }

    #[test]
    fn fallback_call_table_summarizes_a_listing_instead_of_clipping_json() {
        let envelope = json!({
            "path": ".",
            "entries": [
                { "name": "a.rs", "path": "a.rs", "is_dir": false, "size_bytes": 1, "extension": "rs" },
                { "name": "b.rs", "path": "b.rs", "is_dir": false, "size_bytes": 2, "extension": "rs" }
            ],
            "total": 5_000,
            "returned": 2,
            "truncated": true,
            "note": "truncated"
        });
        let result = CodeModeResult {
            output: String::new(),
            calls: vec![CodeModeCall {
                id: 1,
                requested: "haru.list".to_string(),
                tool: "list_dir".to_string(),
                args: json!({ "path": "." }),
                ok: true,
                result: Some(Value::String(serde_json::to_string(&envelope).unwrap())),
                error: None,
                error_code: None,
                duration_ms: 2,
            }],
            error: None,
            error_code: None,
        };
        let rendered = result.render_for_model(4096);
        assert!(
            rendered.contains("2 of 5000 entries (truncated)"),
            "{rendered}"
        );
        assert!(rendered.contains("first: a.rs, b.rs"), "{rendered}");
        assert!(!rendered.contains("\"name\""), "{rendered}");
    }

    #[test]
    fn combined_output_is_bounded_after_streams_are_merged() {
        let text = bound_text("x".repeat(1000), 128);
        assert!(text.contains("truncated"), "{text}");
        assert!(
            text.len() < 128 + 256,
            "unexpected combined length {}",
            text.len()
        );
        assert_eq!(bound_text("short".to_string(), 128), "short");
    }

    #[test]
    fn timeout_is_clamped_and_zero_means_default() {
        assert_eq!(normalize_timeout(0), DEFAULT_TIMEOUT_SECS);
        assert_eq!(normalize_timeout(1), 1);
        assert_eq!(normalize_timeout(MAX_TIMEOUT_SECS + 10), MAX_TIMEOUT_SECS);
    }

    #[test]
    fn node_feature_gates_are_conservative() {
        assert!(supports_permission_model("24.11.0"));
        assert!(supports_permission_model("22.5.0"));
        assert!(!supports_permission_model("22.4.9"));
        assert!(!supports_permission_model("unknown"));
        assert!(supports_typescript("24.0.0"));
        assert!(supports_typescript("22.6.0"));
        assert!(!supports_typescript("22.5.0"));
        assert!(needs_strip_types_flag("22.6.0"));
        assert!(needs_strip_types_flag("23.5.0"));
        assert!(!needs_strip_types_flag("23.6.0"));
        assert!(!needs_strip_types_flag("24.0.0"));
    }

    #[tokio::test]
    async fn non_javascript_languages_fail_before_node_is_started() {
        for language in ["python", "powershell", "sh"] {
            let error = run(script_request(language, "print(1)", 5), |_, _| async {
                Ok(Value::Null)
            })
            .await
            .expect_err(language);
            assert!(
                matches!(error, CodeModeError::UnsupportedLanguage(_)),
                "{language}: {error}"
            );
        }
    }

    #[tokio::test]
    async fn empty_and_oversized_scripts_are_refused() {
        let error = run(script_request("js", "   ", 5), |_, _| async {
            Ok(Value::Null)
        })
        .await
        .expect_err("empty script");
        assert!(matches!(error, CodeModeError::InvalidRequest(_)));

        let mut request = script_request("js", "x", 5);
        request.script = "x".repeat(MAX_SCRIPT_BYTES + 1);
        let error = run(request, |_, _| async { Ok(Value::Null) })
            .await
            .expect_err("oversized script");
        assert!(matches!(error, CodeModeError::ScriptTooLarge { .. }));
    }

    #[test]
    fn legacy_runner_refuses_unknown_languages_without_shelling_out() {
        let error = CodeModeRunner::run_script("ruby", "puts 1", ".").unwrap_err();
        assert!(error.to_string().contains("Unsupported code-mode language"));
    }

    // ── Node integration tests ───────────────────────────────────────────────
    //
    // These skip (rather than fail) on a machine without Node, because Code
    // Mode's setup path already reports that clearly at runtime.

    #[tokio::test]
    async fn node_runner_routes_haru_calls_through_the_callback() {
        if node_version().is_none() {
            eprintln!("skipping: no Node runtime available");
            return;
        }

        let seen = Arc::new(Mutex::new(Vec::<String>::new()));
        let seen_for_callback = Arc::clone(&seen);
        std::env::set_var("HARU_CODE_MODE_TEST_SECRET", "must-not-leak");
        let result = run(
            script_request(
                "js",
                r#"
const text = await haru.read("src/main.rs", { start_line: 1, end_line: 4 });
console.log("READ=" + text);
const hits = await haru.search("TODO", { path: "src", include_globs: ["src/**/*.ts"] });
process.stdout.write("SEARCH=" + hits + "\n");
console.error("stderr-marker");
console.log("ENV=" + (process.env.HARU_CODE_MODE_TEST_SECRET ?? "absent"));
const status = await haru.git("status");
console.log("GIT=" + status);
const listing = await haru.tool("list_dir", { path: "." });
console.log("LIST=" + listing);
const saved = await haru.save_memory_item({ key: "release", value: "workflow" });
console.log("SAVED=" + saved);
try {
  await haru.tool("definitely_not_a_tool", {});
} catch (error) {
  console.log("CAUGHT=" + error.message);
}
try {
  await haru.read("src/main.rs", { startLine: 2 });
} catch (error) {
  console.log("TYPO=" + error.message);
}
"#,
                20,
            ),
            move |tool, args| {
                let seen = Arc::clone(&seen_for_callback);
                async move {
                    seen.lock().unwrap().push(tool.clone());
                    match tool.as_str() {
                        "view_file_range" => Ok(json!("first four lines")),
                        "rg_search" => Ok(json!(format!(
                            "hits for {}",
                            args["query"].as_str().unwrap_or_default()
                        ))),
                        "git_status" => Ok(json!("clean")),
                        "list_dir" => Ok(json!("a.rs\nb.rs")),
                        "save_memory_item" => Ok(json!("saved")),
                        other => Ok(json!(format!("stub:{other}"))),
                    }
                }
            },
        )
        .await
        .expect("code mode run");
        std::env::remove_var("HARU_CODE_MODE_TEST_SECRET");

        assert_eq!(result.error, None, "output: {}", result.output);
        assert!(
            result.output.contains("ENV=absent"),
            "environment leaked: {}",
            result.output
        );
        assert!(
            result.output.contains("READ=first four lines"),
            "{}",
            result.output
        );
        assert!(
            result.output.contains("SEARCH=hits for TODO"),
            "{}",
            result.output
        );
        assert!(result.output.contains("GIT=clean"), "{}", result.output);
        assert!(result.output.contains("LIST=a.rs"), "{}", result.output);
        assert!(result.output.contains("SAVED=saved"), "{}", result.output);
        assert!(result.output.contains("CAUGHT="), "{}", result.output);
        assert!(result.output.contains("TYPO="), "{}", result.output);
        assert!(result.output.contains("startLine"), "{}", result.output);
        assert!(result.output.contains("[stderr]"), "{}", result.output);
        assert!(result.output.contains("stderr-marker"), "{}", result.output);

        assert_eq!(
            *seen.lock().unwrap(),
            vec![
                "view_file_range",
                "rg_search",
                "git_status",
                "list_dir",
                "save_memory_item"
            ]
        );
        assert_eq!(result.calls.len(), 7, "{:?}", result.calls);
        assert_eq!(result.calls[0].requested, "haru.read");
        assert_eq!(result.calls[0].tool, "view_file_range");
        assert!(result.calls[0].ok);
        assert_eq!(result.calls[1].tool, "rg_search");
        assert_eq!(result.calls[1].args["query"], "TODO");
        assert_eq!(result.calls[2].tool, "git_status");
        assert_eq!(result.calls[3].tool, "list_dir");
        assert_eq!(result.calls[4].requested, "save_memory_item");
        assert_eq!(result.calls[4].tool, "save_memory_item");
        assert_eq!(result.calls[4].args["key"], "release");
        assert_eq!(result.calls[4].args["value"], "workflow");
        assert!(result.calls[4].ok);
        assert_eq!(result.calls[5].requested, "definitely_not_a_tool");
        assert!(!result.calls[5].ok);
        assert!(result.calls[5]
            .error
            .as_deref()
            .unwrap_or_default()
            .contains("not available"));
        assert_eq!(result.calls[6].requested, "haru.read");
        assert!(!result.calls[6].ok);
        assert!(result.calls[6]
            .error
            .as_deref()
            .unwrap_or_default()
            .contains("startLine"));
    }

    #[tokio::test]
    async fn node_runner_normalizes_listing_strings_to_arrays_with_metadata() {
        if node_version().is_none() {
            eprintln!("skipping: no Node runtime available");
            return;
        }

        let small = serde_json::to_string(&json!([
            { "name": "a.rs", "path": "src/a.rs", "is_dir": false, "size_bytes": 1, "extension": "rs" }
        ]))
        .unwrap();
        let entries: Vec<Value> = (0..400)
            .map(|index| {
                json!({
                    "name": format!("文件-{index}-🚀.rs"),
                    "path": format!("C:/项目/文件-{index}-🚀.rs"),
                    "is_dir": false,
                    "size_bytes": index,
                    "extension": "rs",
                })
            })
            .collect();
        let huge_raw = serde_json::to_string_pretty(&entries).unwrap();
        let huge = tool_result_value("list_dir", &json!({ "path": "huge" }), huge_raw);

        let result = run(
            script_request(
                "js",
                r#"
const small = await haru.list("small");
const huge = await haru.list("huge");
console.log("SMALL=" + [Array.isArray(small), small.length, small.truncated].join("|"));
console.log("SMALL_JOIN=" + small.map((entry) => entry.name).join(","));
console.log("HUGE=" + [Array.isArray(huge), huge.length > 0, huge.truncated, huge.total].join("|"));
console.log("HUGE_FIRST=" + huge[0].name);
console.log("HUGE_MAP=" + huge.map((entry) => entry.name).length);
const viaTool = await haru.tool("list_dir", { path: "small" });
const viaDirect = await haru.list_dir({ path: "small" });
console.log("TOOL=" + [Array.isArray(viaTool), viaTool.length].join("|"));
console.log("DIRECT=" + [Array.isArray(viaDirect), viaDirect.length].join("|"));
"#,
                20,
            ),
            move |tool, args| {
                let small = small.clone();
                let huge = huge.clone();
                async move {
                    assert_eq!(tool, "list_dir");
                    match args["path"].as_str() {
                        Some("small") => Ok(Value::String(small)),
                        Some("huge") => Ok(huge.clone()),
                        other => panic!("unexpected list path: {other:?}"),
                    }
                }
            },
        )
        .await
        .expect("code mode run");

        assert_eq!(result.error, None, "output: {}", result.output);
        assert!(
            result.output.contains("SMALL=true|1|false"),
            "{}",
            result.output
        );
        assert!(
            result.output.contains("SMALL_JOIN=a.rs"),
            "{}",
            result.output
        );
        assert!(
            result.output.contains("HUGE=true|true|true|400"),
            "{}",
            result.output
        );
        assert!(
            result.output.contains("HUGE_FIRST=文件-0-🚀.rs"),
            "{}",
            result.output
        );
        assert!(
            result.output.contains("HUGE_MAP=") && !result.output.contains("not a function"),
            "{}",
            result.output
        );
        assert!(result.output.contains("TOOL=true|1"), "{}", result.output);
        assert!(result.output.contains("DIRECT=true|1"), "{}", result.output);
        assert_eq!(result.calls.len(), 4);
        assert!(result
            .calls
            .iter()
            .all(|call| call.tool == "list_dir" && call.ok));
    }

    #[tokio::test]
    async fn node_runner_returns_non_json_listing_as_text_instead_of_crashing() {
        if node_version().is_none() {
            eprintln!("skipping: no Node runtime available");
            return;
        }

        let result = run(
            script_request(
                "js",
                r#"
const items = await haru.list("broken");
console.log("TYPE=" + typeof items);
console.log("TEXT=" + String(items).includes("[{\"name\""));
"#,
                20,
            ),
            |_, _| async { Ok(Value::String("[{\"name\":".to_string())) },
        )
        .await
        .expect("code mode run");

        assert_eq!(result.error, None, "output: {}", result.output);
        assert!(result.output.contains("TYPE=string"), "{}", result.output);
        assert!(result.output.contains("TEXT=true"), "{}", result.output);
    }

    #[tokio::test]
    async fn hanging_tool_callback_is_stopped_by_the_run_timeout() {
        if node_version().is_none() {
            eprintln!("skipping: no Node runtime available");
            return;
        }

        let started = Instant::now();
        let result = run(
            script_request(
                "js",
                r#"
console.log("before-hang");
await haru.list("slow");
console.log("after-hang");
"#,
                1,
            ),
            |_, _| async {
                tokio::time::sleep(Duration::from_secs(60)).await;
                Ok(json!([]))
            },
        )
        .await
        .expect("code mode run");

        assert!(
            result
                .error
                .as_deref()
                .unwrap_or_default()
                .contains("timed out"),
            "{:?}",
            result.error
        );
        assert!(result.output.contains("before-hang"), "{}", result.output);
        assert!(!result.output.contains("after-hang"), "{}", result.output);
        assert!(
            started.elapsed() < Duration::from_secs(15),
            "timeout took {:?}",
            started.elapsed()
        );
    }

    #[tokio::test]
    async fn node_runner_keeps_mutation_accounting_after_a_script_failure() {
        if node_version().is_none() {
            eprintln!("skipping: no Node runtime available");
            return;
        }

        let result = run(
            script_request(
                "js",
                r#"
await haru.write("hello.txt", "pre-existing dirty content");
throw new Error("boom after write");
"#,
                20,
            ),
            |tool, args| async move {
                assert_eq!(tool, "write_to_file");
                assert_eq!(args["path"], "hello.txt");
                Ok(json!("File written successfully: hello.txt"))
            },
        )
        .await
        .expect("code mode run");

        assert_eq!(result.outcome(), CodeModeOutcome::Partial);
        assert_eq!(result.mutated_paths(), vec!["hello.txt".to_string()]);
        assert!(result
            .error
            .as_deref()
            .unwrap_or_default()
            .contains("boom after write"));
        assert!(result.calls[0].ok);
    }

    #[tokio::test]
    async fn node_runner_times_out_and_kills_the_child() {
        if node_version().is_none() {
            eprintln!("skipping: no Node runtime available");
            return;
        }

        let started = Instant::now();
        let result = run(
            script_request(
                "js",
                r#"
await haru.read("src/main.rs");
console.log("before-timeout");
await new Promise((resolve) => setTimeout(resolve, 30000));
"#,
                1,
            ),
            |tool, _| async move { Ok(json!(format!("stub:{tool}"))) },
        )
        .await
        .expect("code mode run");

        assert!(
            result
                .error
                .as_deref()
                .unwrap_or_default()
                .contains("timed out"),
            "{:?}",
            result.error
        );
        assert!(
            result.output.contains("before-timeout"),
            "{}",
            result.output
        );
        assert_eq!(result.calls.len(), 1);
        assert!(
            started.elapsed() < Duration::from_secs(15),
            "timeout took {:?}",
            started.elapsed()
        );
    }

    #[tokio::test]
    async fn typescript_script_runs_when_node_supports_stripping() {
        let Some(version) = node_version() else {
            eprintln!("skipping: no Node runtime available");
            return;
        };
        if !supports_typescript(&version) {
            eprintln!("skipping: Node {version} cannot strip types");
            return;
        }

        let result = run(
            script_request(
                "ts",
                r#"
interface Answer { value: string }
const read: Answer = await haru.read("README.md");
console.log("TS=" + read);
"#,
                20,
            ),
            |_, _| async { Ok(json!("typed-result")) },
        )
        .await
        .expect("code mode run");

        assert_eq!(result.error, None, "output: {}", result.output);
        assert!(
            result.output.contains("TS=typed-result"),
            "{}",
            result.output
        );
        assert_eq!(result.calls.len(), 1);
        assert_eq!(result.calls[0].tool, "view_file");
    }

    // ── adversarial coverage ────────────────────────────────────────────────
    //
    // Every case below is written from the caller's contract, not from the
    // current implementation: a bad script must fail as a script, a sandbox
    // escape must be denied, and nothing may hang or take the host down.

    fn has_node(test: &str) -> bool {
        if node_version().is_none() {
            eprintln!("skipping {test}: no Node runtime available");
            return false;
        }
        true
    }

    #[tokio::test]
    async fn syntax_errors_fail_the_script_without_hanging() {
        if !has_node("syntax_errors_fail_the_script_without_hanging") {
            return;
        }
        let cases = [
            ("unbalanced braces", "function broken( {"),
            ("stray comma", "const value = 1,;"),
            ("stray closing brace", "}"),
            ("typescript-only syntax in js", "const value: number = 1;"),
        ];
        for (label, script) in cases {
            let started = Instant::now();
            let result = run(script_request("js", script, 10), |_, _| async {
                Ok(Value::Null)
            })
            .await
            .unwrap_or_else(|error| panic!("{label}: setup error {error}"));
            assert!(
                result.calls.is_empty(),
                "{label}: a call ran for a script that never parsed"
            );
            let error = result
                .error
                .unwrap_or_else(|| panic!("{label}: expected a script failure"));
            assert!(error.contains("SyntaxError"), "{label}: {error}");
            assert!(
                error
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .starts_with("SyntaxError:"),
                "{label}: the reason must lead the message, got {error}"
            );
            assert!(
                started.elapsed() < Duration::from_secs(10),
                "{label}: took {:?}",
                started.elapsed()
            );
        }
    }

    #[tokio::test]
    async fn top_level_await_and_unicode_round_trip() {
        if !has_node("top_level_await_and_unicode_round_trip") {
            return;
        }
        let result = run(
            script_request(
                "js",
                r#"
const café = "héllo 🚀 日本語";
await Promise.resolve();
const value = await haru.read("README.md");
console.log("UNICODE=" + café);
console.log("TOOL=" + value);
console.log("NUL=" + ("a\u0000b" === "a\u0000b"));
"#,
                10,
            ),
            |_, _| async { Ok(json!("ok-✓")) },
        )
        .await
        .expect("code mode run");

        assert_eq!(result.error, None, "output: {}", result.output);
        assert!(
            result.output.contains("UNICODE=héllo 🚀 日本語"),
            "{}",
            result.output
        );
        assert!(result.output.contains("TOOL=ok-✓"), "{}", result.output);
        assert!(result.output.contains("NUL=true"), "{}", result.output);
    }

    #[tokio::test]
    async fn infinite_loop_is_stopped_by_the_run_timeout() {
        if !has_node("infinite_loop_is_stopped_by_the_run_timeout") {
            return;
        }
        let started = Instant::now();
        let result = run(script_request("js", "while (true) {}", 1), |_, _| async {
            Ok(Value::Null)
        })
        .await
        .expect("code mode run");

        assert!(
            result
                .error
                .as_deref()
                .unwrap_or_default()
                .contains("timed out"),
            "{:?}",
            result.error
        );
        assert!(
            started.elapsed() < Duration::from_secs(15),
            "timeout took {:?}",
            started.elapsed()
        );
    }

    #[tokio::test]
    async fn binary_output_is_decoded_lossily_instead_of_aborting_the_run() {
        if !has_node("binary_output_is_decoded_lossily_instead_of_aborting_the_run") {
            return;
        }
        let result = run(
            script_request(
                "js",
                r#"
import { writeSync } from 'node:fs';
writeSync(1, Buffer.from([0xff, 0xfe, 0x0a]));
writeSync(2, Buffer.from([0x80, 0x0a]));
console.log('after-binary');
"#,
                10,
            ),
            |_, _| async { Ok(Value::Null) },
        )
        .await
        .unwrap_or_else(|error| panic!("binary output aborted the run: {error}"));

        assert_eq!(result.error, None, "output: {}", result.output);
        assert!(result.output.contains("after-binary"), "{}", result.output);
        assert!(
            result.output.contains('\u{FFFD}'),
            "invalid bytes should be replaced, not dropped: {}",
            result.output
        );
    }

    #[tokio::test]
    async fn unawaited_call_is_finished_before_the_runner_exits() {
        if !has_node("unawaited_call_is_finished_before_the_runner_exits") {
            return;
        }
        let result = run(
            script_request(
                "js",
                "haru.write('hello.txt', 'x'); console.log('script-done');",
                10,
            ),
            |tool, args| async move {
                assert_eq!(tool, "write_to_file");
                assert_eq!(args["path"], "hello.txt");
                // Slow enough that the runner would have exited long before
                // the result is delivered if it did not wait for the call.
                tokio::time::sleep(Duration::from_millis(400)).await;
                Ok(json!("File written successfully: hello.txt"))
            },
        )
        .await
        .expect("code mode run");

        assert_eq!(result.error, None, "output: {}", result.output);
        assert!(result.output.contains("script-done"), "{}", result.output);
        assert_eq!(result.calls.len(), 1, "{:?}", result.calls);
        assert_eq!(result.mutated_paths(), vec!["hello.txt".to_string()]);
        assert_eq!(result.outcome(), CodeModeOutcome::Completed);
    }

    #[tokio::test]
    async fn parallel_helper_calls_all_resolve_in_order() {
        if !has_node("parallel_helper_calls_all_resolve_in_order") {
            return;
        }
        let result = run(
            script_request(
                "js",
                r#"
const [a, b, c] = await Promise.all([
  haru.read("a.txt"),
  haru.search("needle"),
  haru.list("."),
]);
console.log("A=" + a);
console.log("B=" + b);
console.log("C=" + c.length);
"#,
                10,
            ),
            |tool, _args| async move {
                match tool.as_str() {
                    "view_file" => Ok(json!("file-a")),
                    "rg_search" => Ok(json!("hit-1")),
                    "list_dir" => Ok(json!("[{\"name\":\"x\"}]")),
                    other => Ok(json!(format!("stub:{other}"))),
                }
            },
        )
        .await
        .expect("code mode run");

        assert_eq!(result.error, None, "output: {}", result.output);
        assert!(result.output.contains("A=file-a"), "{}", result.output);
        assert!(result.output.contains("B=hit-1"), "{}", result.output);
        assert!(result.output.contains("C=1"), "{}", result.output);
        let tools: Vec<&str> = result.calls.iter().map(|call| call.tool.as_str()).collect();
        assert_eq!(tools, vec!["view_file", "rg_search", "list_dir"]);
        assert!(result.calls.iter().all(|call| call.ok));
    }

    #[tokio::test]
    async fn failing_tool_rejects_only_its_promise() {
        if !has_node("failing_tool_rejects_only_its_promise") {
            return;
        }
        let result = run(
            script_request(
                "js",
                r#"
const results = await Promise.allSettled([haru.read("missing.txt"), haru.read("ok.txt")]);
console.log(results.map((entry) => entry.status === "fulfilled"
  ? "ok:" + entry.value
  : "err:" + entry.reason.message).join("|"));
"#,
                10,
            ),
            |_, args| async move {
                if args["path"] == "missing.txt" {
                    Err("No such file: missing.txt".to_string())
                } else {
                    Ok(json!("content"))
                }
            },
        )
        .await
        .expect("code mode run");

        assert_eq!(result.error, None, "output: {}", result.output);
        assert!(
            result
                .output
                .contains("err:No such file: missing.txt|ok:content"),
            "{}",
            result.output
        );
        assert_eq!(result.calls.len(), 2);
        assert!(!result.calls[0].ok);
        assert!(result.calls[1].ok);
        assert_eq!(result.outcome(), CodeModeOutcome::CompletedWithFailures);
    }

    #[tokio::test]
    async fn many_sequential_calls_are_all_recorded_and_resolved() {
        if !has_node("many_sequential_calls_are_all_recorded_and_resolved") {
            return;
        }
        let result = run(
            script_request(
                "js",
                r#"
for (let index = 0; index < 40; index++) {
  const value = await haru.read("f" + index);
  if (value !== "rf" + index) throw new Error("bad result for " + index);
}
console.log("ALL_OK");
"#,
                20,
            ),
            |_, args| async move {
                let path = args["path"].as_str().unwrap_or_default();
                Ok(json!(format!("r{path}")))
            },
        )
        .await
        .expect("code mode run");

        assert_eq!(result.error, None, "output: {}", result.output);
        assert!(result.output.contains("ALL_OK"), "{}", result.output);
        assert_eq!(result.calls.len(), 40);
        assert!(result.calls.iter().all(|call| call.ok));
    }

    #[tokio::test]
    async fn huge_console_output_is_bounded() {
        if !has_node("huge_console_output_is_bounded") {
            return;
        }
        let result = run(
            script_request(
                "js",
                r#"
for (let index = 0; index < 20000; index++) {
  console.log("line-" + index + "-" + "x".repeat(40));
}
"#,
                30,
            ),
            |_, _| async { Ok(Value::Null) },
        )
        .await
        .expect("code mode run");

        assert_eq!(result.error, None, "output: {}", result.output);
        assert!(
            result.output.len() <= DEFAULT_MAX_OUTPUT_BYTES + 512,
            "unbounded output: {} bytes",
            result.output.len()
        );
        assert!(
            result.output.contains("code mode output truncated"),
            "missing truncation marker"
        );
        assert!(result.output.contains("line-"), "no head output kept");
    }

    #[tokio::test]
    async fn circular_values_are_logged_and_circular_args_are_rejected() {
        if !has_node("circular_values_are_logged_and_circular_args_are_rejected") {
            return;
        }
        let result = run(
            script_request(
                "js",
                r#"
const loop = {};
loop.self = loop;
console.log(loop);
console.log("CIRCULAR=" + (loop.self === loop));
try {
  await haru.tool("view_file", loop);
  console.log("ARGS_REJECTED=false");
} catch (error) {
  console.log("ARGS_REJECTED=" + /JSON-serializable/.test(error.message));
}
"#,
                10,
            ),
            |_, _| async { Ok(json!("stub")) },
        )
        .await
        .expect("code mode run");

        assert_eq!(result.error, None, "output: {}", result.output);
        assert!(result.output.contains("Circular"), "{}", result.output);
        assert!(result.output.contains("CIRCULAR=true"), "{}", result.output);
        assert!(
            result.output.contains("ARGS_REJECTED=true"),
            "{}",
            result.output
        );
        assert!(result.calls.is_empty(), "{:?}", result.calls);
    }

    #[tokio::test]
    async fn prototype_pollution_attempts_stay_local_to_the_script() {
        if !has_node("prototype_pollution_attempts_stay_local_to_the_script") {
            return;
        }
        let result = run(
            script_request(
                "js",
                r#"
const evil = JSON.parse('{"key": "k", "value": {"__proto__": {"polluted": true}}}');
const value = await haru.save_memory_item(evil);
console.log("POLLUTED=" + ({}).polluted);
console.log("RESULT=" + value);
const withUnknownArg = JSON.parse('{"__proto__": {"polluted": true}, "path": "README.md"}');
try {
  await haru.tool("view_file", withUnknownArg);
  console.log("UNKNOWN_ARG=accepted");
} catch (error) {
  console.log("UNKNOWN_ARG=" + /__proto__/.test(error.message));
}
try {
  haru.__proto__.read("x");
} catch (error) {
  console.log("PROTO_CALL=" + error.name);
}
console.log("THEN=" + typeof haru.then);
"#,
                10,
            ),
            |tool, args| async move {
                // The argument object crosses the JSON boundary as data; the
                // `__proto__` key is an ordinary JSON property, not a JS
                // prototype assignment.
                assert_eq!(tool, "save_memory_item");
                assert_eq!(args["key"], "k");
                assert!(args["value"].get("__proto__").is_some());
                Ok(json!("saved"))
            },
        )
        .await
        .expect("code mode run");

        assert_eq!(result.error, None, "output: {}", result.output);
        assert!(
            result.output.contains("POLLUTED=undefined"),
            "{}",
            result.output
        );
        assert!(result.output.contains("RESULT=saved"), "{}", result.output);
        assert!(
            result.output.contains("UNKNOWN_ARG=true"),
            "{}",
            result.output
        );
        assert!(
            result.output.contains("PROTO_CALL=TypeError"),
            "{}",
            result.output
        );
        // `await haru` must not trip over a thenable-looking proxy.
        assert!(
            result.output.contains("THEN=undefined"),
            "{}",
            result.output
        );
    }

    #[tokio::test]
    async fn oversized_call_arguments_are_rejected_before_the_host() {
        if !has_node("oversized_call_arguments_are_rejected_before_the_host") {
            return;
        }
        let result = run(
            script_request(
                "js",
                r#"
try {
  await haru.read("x".repeat(4 * 1024 * 1024 + 1));
} catch (error) {
  console.log("ARGS_LIMIT=" + error.message.includes("limit is"));
}
"#,
                20,
            ),
            |_, _| async { Ok(json!("should-not-run")) },
        )
        .await
        .expect("code mode run");

        assert_eq!(result.error, None, "output: {}", result.output);
        assert!(
            result.output.contains("ARGS_LIMIT=true"),
            "{}",
            result.output
        );
        assert!(result.calls.is_empty(), "{:?}", result.calls);
    }

    #[tokio::test]
    async fn node_permission_model_denies_fs_escape_writes_and_child_processes() {
        let Some(version) = node_version() else {
            eprintln!("skipping sandbox test: no Node runtime available");
            return;
        };
        if !permission_model_enabled() || !supports_permission_model(&version) {
            eprintln!("skipping sandbox test: Node {version} has no permission model");
            return;
        }
        let result = run(
            script_request(
                "js",
                r#"
import { readFileSync, writeFileSync } from 'node:fs';
import { spawnSync } from 'node:child_process';
function attempt(label, fn) {
  try {
    const value = fn();
    console.log(label + "=allowed:" + String(value).length);
  } catch (error) {
    console.log(label + "=" + (error.code || error.name));
  }
}
attempt("ESCAPE", () => readFileSync("../../Cargo.toml", "utf8"));
attempt("ABSOLUTE", () => readFileSync(process.platform === "win32" ? "C:/Windows/System32/drivers/etc/hosts" : "/etc/hosts", "utf8"));
attempt("WRITE", () => writeFileSync("code-mode-escape.txt", "x"));
attempt("SPAWN", () => spawnSync(process.execPath, ["-e", "1"]));
attempt("INSIDE", () => readFileSync("Cargo.toml", "utf8"));
"#,
                20,
            ),
            |_, _| async { Ok(Value::Null) },
        )
        .await
        .expect("code mode run");

        assert_eq!(result.error, None, "output: {}", result.output);
        for expected in [
            "ESCAPE=ERR_ACCESS_DENIED",
            "ABSOLUTE=ERR_ACCESS_DENIED",
            "WRITE=ERR_ACCESS_DENIED",
            "SPAWN=ERR_ACCESS_DENIED",
        ] {
            assert!(
                result.output.contains(expected),
                "missing {expected} in {}",
                result.output
            );
        }
        assert!(
            result.output.contains("INSIDE=allowed:"),
            "project files must stay readable: {}",
            result.output
        );
    }

    #[tokio::test]
    async fn concurrent_runs_are_isolated() {
        if !has_node("concurrent_runs_are_isolated") {
            return;
        }
        let first = run(
            script_request(
                "js",
                "globalThis.leak = 'first'; await new Promise((r) => setTimeout(r, 50)); console.log('FIRST');",
                10,
            ),
            |_, _| async { Ok(Value::Null) },
        );
        let second = run(
            script_request(
                "js",
                "console.log('SECOND=' + (globalThis.leak ?? 'clean'));",
                10,
            ),
            |_, _| async { Ok(Value::Null) },
        );
        let (first, second) = tokio::join!(first, second);

        let first = first.expect("first run");
        let second = second.expect("second run");
        assert_eq!(first.error, None, "{}", first.output);
        assert_eq!(second.error, None, "{}", second.output);
        assert!(first.output.contains("FIRST"), "{}", first.output);
        assert!(
            second.output.contains("SECOND=clean"),
            "state leaked between runs: {}",
            second.output
        );
    }

    #[tokio::test]
    async fn cancelling_a_run_mid_call_does_not_hang_the_next_run() {
        if !has_node("cancelling_a_run_mid_call_does_not_hang_the_next_run") {
            return;
        }
        let started = Arc::new(tokio::sync::Notify::new());
        let started_for_callback = Arc::clone(&started);
        let mut pending = Box::pin(run(
            script_request("js", "await haru.read('slow'); console.log('late');", 30),
            move |_, _| {
                let started = Arc::clone(&started_for_callback);
                async move {
                    started.notify_one();
                    tokio::time::sleep(Duration::from_secs(30)).await;
                    Ok(json!("late"))
                }
            },
        ));
        tokio::select! {
            _ = started.notified() => {}
            result = &mut pending => panic!("run finished before the callback: {:?}", result.map(|r| r.output)),
        }
        // Dropping the run future must tear the child down (kill_on_drop)
        // instead of leaving it to block the next run.
        drop(pending);

        let next = run(
            script_request("js", "console.log('NEXT')", 10),
            |_, _| async { Ok(Value::Null) },
        )
        .await
        .expect("next run");
        assert_eq!(next.error, None, "{}", next.output);
        assert!(next.output.contains("NEXT"), "{}", next.output);
    }

    #[tokio::test]
    async fn runaway_heap_allocation_hits_the_node_heap_limit() {
        if !has_node("runaway_heap_allocation_hits_the_node_heap_limit") {
            return;
        }
        let started = Instant::now();
        let result = run(
            script_request(
                "js",
                "const held = []; while (true) held.push(new Array(262144).fill(held.length));",
                30,
            ),
            |_, _| async { Ok(Value::Null) },
        )
        .await
        .expect("code mode run");

        assert!(
            result.error.is_some(),
            "an OOM abort must not look like success: {:?}",
            result.output
        );
        assert!(
            result.output.to_lowercase().contains("heap"),
            "expected a heap-limit diagnostic, got: {}",
            result.output
        );
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "heap limit took {:?}",
            started.elapsed()
        );
    }

    #[tokio::test]
    async fn deeply_nested_arguments_are_rejected_as_a_call_not_a_protocol_abort() {
        if !has_node("deeply_nested_arguments_are_rejected_as_a_call_not_a_protocol_abort") {
            return;
        }
        let result = run(
            script_request(
                "js",
                r#"
let deep = {};
let cursor = deep;
for (let index = 0; index < 300; index++) { cursor.next = {}; cursor = cursor.next; }
try {
  await haru.tool("view_file", deep);
  console.log("DEEP=accepted");
} catch (error) {
  console.log("DEEP=" + /nested deeper/.test(error.message));
}
console.log("STILL_ALIVE");
"#,
                10,
            ),
            |_, _| async { Ok(json!("stub")) },
        )
        .await
        .expect("code mode run");

        assert_eq!(result.error, None, "output: {}", result.output);
        assert!(result.output.contains("DEEP=true"), "{}", result.output);
        assert!(result.output.contains("STILL_ALIVE"), "{}", result.output);
        assert!(result.calls.is_empty(), "{:?}", result.calls);
    }

    #[tokio::test]
    async fn structured_tool_results_round_trip_json() {
        if !has_node("structured_tool_results_round_trip_json") {
            return;
        }
        let result = run(
            script_request(
                "js",
                r#"
const value = await haru.tool("memory_graph", { depth: 2 });
const text = JSON.stringify(value);
const parsed = JSON.parse(text);
console.log("ROUND_TRIP=" + (text === JSON.stringify(parsed)));
console.log("NAME=" + value.name);
console.log("NESTED=" + value.nested.list.map((entry) => (entry === null ? "null" : typeof entry)).join(","));
console.log("MAX_SAFE=" + (value.max_safe === Number.MAX_SAFE_INTEGER));
"#,
                10,
            ),
            |tool, args| async move {
                assert_eq!(tool, "memory_graph");
                assert_eq!(args["depth"], 2);
                Ok(json!({
                    "name": "文件-🚀",
                    "nested": { "list": [1, 2.5, null, true] },
                    "max_safe": 9007199254740991u64,
                }))
            },
        )
        .await
        .expect("code mode run");

        assert_eq!(result.error, None, "output: {}", result.output);
        assert!(
            result.output.contains("ROUND_TRIP=true"),
            "{}",
            result.output
        );
        assert!(result.output.contains("NAME=文件-🚀"), "{}", result.output);
        assert!(
            result.output.contains("NESTED=number,number,null,boolean"),
            "{}",
            result.output
        );
        assert!(result.output.contains("MAX_SAFE=true"), "{}", result.output);
    }

    #[test]
    fn inner_call_scope_gate_rejects_traversal_and_outside_absolute_paths() {
        let root = std::env::temp_dir().join(format!("haru-code-mode-scope-{}", Uuid::new_v4()));
        std::fs::create_dir_all(root.join("src")).unwrap();
        let outside =
            std::env::temp_dir().join(format!("haru-code-mode-outside-{}.txt", Uuid::new_v4()));
        std::fs::write(&outside, "secret").unwrap();
        let root_text = root.to_string_lossy().to_string();

        // This is the scope check the host gate applies to every path an inner
        // call names (enforce_tool_gate -> tool_paths -> check_scope).
        assert!(
            crate::agent_tools::check_scope(&root.join("src").join("main.rs"), &root_text).is_ok()
        );
        assert!(
            crate::agent_tools::check_scope(std::path::Path::new("src/main.rs"), &root_text)
                .is_ok()
        );
        for escape in [
            PathBuf::from("../outside.txt"),
            PathBuf::from("src/../../outside.txt"),
            outside.clone(),
        ] {
            let error = crate::agent_tools::check_scope(&escape, &root_text)
                .expect_err(&format!("{} must be rejected", escape.display()));
            assert!(error.contains("outside the project sandbox"), "{error}");
        }

        let _ = std::fs::remove_file(&outside);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn runner_hides_the_protocol_token_and_run_environment() {
        if !has_node("runner_hides_the_protocol_token_and_run_environment") {
            return;
        }
        let result = run(
            script_request(
                "js",
                r#"
console.log("TOKEN=" + (process.env.HARU_CODE_MODE_TOKEN === undefined));
console.log("SCRIPT_ENV=" + (process.env.HARU_CODE_MODE_SCRIPT === undefined));
console.log("LANG_ENV=" + (process.env.HARU_CODE_MODE_LANGUAGE === undefined));
console.log("REQUIRE=" + typeof require);
console.log("HARU=" + typeof haru);
"#,
                10,
            ),
            |_, _| async { Ok(Value::Null) },
        )
        .await
        .expect("code mode run");

        assert_eq!(result.error, None, "output: {}", result.output);
        for expected in [
            "TOKEN=true",
            "SCRIPT_ENV=true",
            "LANG_ENV=true",
            "REQUIRE=undefined",
            "HARU=object",
        ] {
            assert!(
                result.output.contains(expected),
                "missing {expected} in {}",
                result.output
            );
        }
    }

    // ── structured errors ───────────────────────────────────────────────────

    #[test]
    fn script_errors_are_classified_for_structured_reporting() {
        assert_eq!(
            CodeModeErrorCode::from_script_error("SyntaxError: Unexpected end of input"),
            CodeModeErrorCode::ScriptSyntax
        );
        assert_eq!(
            CodeModeErrorCode::from_script_error(
                "  SyntaxError: missing ) after argument list (line 2)"
            ),
            CodeModeErrorCode::ScriptSyntax
        );
        assert_eq!(
            CodeModeErrorCode::from_script_error(
                "TypeError: html.split is not a function\n  at script.mjs:7:9"
            ),
            CodeModeErrorCode::ScriptError
        );
        assert_eq!(
            CodeModeErrorCode::from_script_error(""),
            CodeModeErrorCode::ScriptError
        );
        assert_eq!(CodeModeErrorCode::InvalidCall.as_str(), "invalid_call");
        assert_eq!(CodeModeErrorCode::ToolError.to_string(), "tool_error");
    }

    #[test]
    fn workspace_mutation_classification_is_shared_and_conservative() {
        for tool in [
            "write_to_file",
            "edit_file",
            "apply_patch",
            "edit_lines",
            "apply_multi_patch",
        ] {
            assert!(mutates_workspace(tool), "{tool}");
        }
        // `run_command` can write files, but it is a command, not an edit: the
        // run loop gives it the same checkpoint boundary as outside Code Mode.
        for tool in ["run_command", "view_file", "quality.check", "vanta_memory"] {
            assert!(!mutates_workspace(tool), "{tool}");
        }
    }

    #[tokio::test]
    async fn trailing_syntax_error_prevents_earlier_side_effects() {
        if !has_node("trailing_syntax_error_prevents_earlier_side_effects") {
            return;
        }
        // The module is parsed in full before any of it is evaluated, so an
        // early side effect followed by a syntax error on the last line must
        // produce neither output nor a tool call.
        let calls = Arc::new(Mutex::new(0usize));
        let calls_for_callback = Arc::clone(&calls);
        let result = run(
            script_request(
                "js",
                "console.log('EARLY');\nawait haru.write('a.txt', 'x');\nconst broken = ;",
                10,
            ),
            move |_, _| {
                let calls = Arc::clone(&calls_for_callback);
                async move {
                    *calls.lock().unwrap() += 1;
                    Ok(Value::Null)
                }
            },
        )
        .await
        .expect("a syntax error is a script failure, not a setup error");

        assert_eq!(result.error_code, Some(CodeModeErrorCode::ScriptSyntax));
        assert!(result.calls.is_empty(), "{:?}", result.calls);
        assert_eq!(
            *calls.lock().unwrap(),
            0,
            "no tool may run for an unparsable script"
        );
        assert!(!result.output.contains("EARLY"), "{}", result.output);
        let error = result.error.clone().unwrap_or_default();
        assert!(error.starts_with("SyntaxError:"), "{error}");
        assert_eq!(result.outcome(), CodeModeOutcome::Failed);
    }

    #[tokio::test]
    async fn runtime_script_errors_are_classified_as_script_errors() {
        if !has_node("runtime_script_errors_are_classified_as_script_errors") {
            return;
        }
        let result = run(
            script_request("js", "throw new Error('boom')", 10),
            |_, _| async { Ok(Value::Null) },
        )
        .await
        .expect("code mode run");

        assert_eq!(result.error_code, Some(CodeModeErrorCode::ScriptError));
        assert!(result
            .error
            .as_deref()
            .unwrap_or_default()
            .starts_with("Error: boom"));
        assert!(result.calls.is_empty());
    }

    #[tokio::test]
    async fn failed_and_invalid_calls_carry_structured_codes() {
        if !has_node("failed_and_invalid_calls_carry_structured_codes") {
            return;
        }
        let result = run(
            script_request(
                "js",
                r#"
await Promise.allSettled([
  haru.read("a.txt"),
  haru.tool("view_file", { path: "a.txt", startLine: 2 }),
]);
"#,
                10,
            ),
            |_, _| async { Err("Blocked by saved permission rule".to_string()) },
        )
        .await
        .expect("code mode run");

        assert_eq!(result.calls.len(), 2, "{:?}", result.calls);
        assert_eq!(
            result.calls[0].error_code,
            Some(CodeModeErrorCode::ToolError)
        );
        assert_eq!(
            result.calls[1].error_code,
            Some(CodeModeErrorCode::InvalidCall)
        );
        assert!(result.calls[1]
            .error
            .as_deref()
            .unwrap_or_default()
            .contains("startLine"));
        let rendered = result.render_for_model(4_096);
        assert!(rendered.contains("[tool_error]"), "{rendered}");
        assert!(rendered.contains("[invalid_call]"), "{rendered}");
    }
}
