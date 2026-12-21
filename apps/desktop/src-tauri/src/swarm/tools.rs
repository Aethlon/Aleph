//! Sub-agent tool execution (Rust port of the frontend sub-agent tool switch).
//! Every tool is scoped to the project sandbox and returns a bounded string
//! so the sub-agent loop can feed it back as the next turn's history.

use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tauri::{AppHandle, Manager};

use crate::agent::kernel::dispatch::TurnAction;
use crate::agent::kernel::engine::Kernel as KernelEngine;
use crate::agent::kernel::profile::{KernelBudget, KernelProfile, PermissionSubset, WriteScope};
use crate::agent::kernel::signals::{
    Observation, ProviderErrorObservation, ProviderTurnObservation, TurnStart,
};
use crate::agent::kernel::state::{RetryPolicy, TerminalOutcome};
use crate::agent::kernel::tools::{SettleReason, ToolBatchAction, ToolCallSpec};
use haru_host::HaruHost;
use haru_runtime::retry::RetrySchedule;

/// Authoritative result of one tool call.
///
/// The model-facing text is not the source of truth: `apply_patch` reports an
/// unapplied patch as an `Ok` string, and Code Mode can change files and then
/// fail. Telemetry, history and the UI read this enum instead of re-parsing the
/// output prefix.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolOutcome {
    #[default]
    Succeeded,
    /// The call changed the workspace, but the operation as a whole failed or
    /// left some work undone.
    Partial,
    Failed,
}

impl ToolOutcome {
    /// True for every outcome that must not be presented as a clean `ok`.
    pub fn is_error(self) -> bool {
        !matches!(self, Self::Succeeded)
    }

    /// The status vocabulary the UI and persisted history already understand.
    /// `Partial` is an error: a half-applied edit is not a success.
    pub fn status(self) -> &'static str {
        if self.is_error() {
            "error"
        } else {
            "ok"
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Succeeded => "succeeded",
            Self::Partial => "partial",
            Self::Failed => "failed",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ToolOutput {
    pub name: String,
    pub output: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modified_file: Option<String>,
    /// Every workspace path this call actually changed. Code Mode and
    /// `apply_multi_patch` can touch more than one; the single-file tools keep
    /// `modified_file` populated for existing consumers.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub modified_files: Vec<String>,
    /// Typed outcome, independent of the model-facing text.
    #[serde(default)]
    pub outcome: ToolOutcome,
    /// Where the full (pre-truncation) output was spilled when it exceeded
    /// [`MAX_TOOL_OUTPUT_BYTES`]. `None` for outputs that fit, and for spills
    /// that failed best-effort. The model-facing `output` then ends with the
    /// `[showing first N of M chars; full output saved to <path>]` marker
    /// naming this same path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) full_output_path: Option<String>,
}

impl ToolOutput {
    fn failed(name: &str, sandbox_root: &str, output: String) -> Self {
        let (output, full_output_path) = finalized_tool_output(sandbox_root, name, &output);
        Self {
            name: name.to_string(),
            output,
            modified_file: None,
            modified_files: Vec::new(),
            outcome: ToolOutcome::Failed,
            full_output_path,
        }
    }

    /// The structured value the bridge hands to the router for Code Mode.
    /// Without it the router's normalizer keeps only the output string, which
    /// would erase the typed outcome and the multi-path accounting.
    pub fn router_value(&self) -> serde_json::Value {
        // The router normalizer caps the whole envelope at 20k characters. The
        // rendered script output already uses up to 10k, so keep the path list
        // compact enough that the typed outcome always survives the trip.
        const MAX_ROUTER_PATHS: usize = 32;
        let modified_files: Vec<&String> =
            self.modified_files.iter().take(MAX_ROUTER_PATHS).collect();
        let truncated = self.modified_files.len() > modified_files.len();
        serde_json::json!({
            "haru_tool_result": true,
            "output": self.output,
            "outcome": self.outcome,
            "modified_files": modified_files,
            "modified_files_truncated": truncated,
            "full_output_path": self.full_output_path,
        })
    }
}

/// Byte budget for one tool result fed back into the sub-agent loop. It is a
/// byte count, not a character count: the loop pays for UTF-8 bytes, and the
/// old name made the `&s[..n]` chop look char-safe when it was not.
const MAX_TOOL_OUTPUT_BYTES: usize = 12_000;

/// The largest char boundary at or before `idx`, clamped to `s.len()`.
fn floor_char_boundary(s: &str, idx: usize) -> usize {
    let mut idx = idx.min(s.len());
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

/// The smallest char boundary at or after `idx`, clamped to `s.len()`.
fn ceil_char_boundary(s: &str, idx: usize) -> usize {
    let mut idx = idx.min(s.len());
    while idx < s.len() && !s.is_char_boundary(idx) {
        idx += 1;
    }
    idx
}

/// The head/tail slices [`bound`] keeps, cut on char boundaries. Only
/// meaningful when `s.len() > MAX_TOOL_OUTPUT_BYTES`.
fn truncated_head_tail(s: &str) -> (&str, &str) {
    (
        &s[..floor_char_boundary(s, MAX_TOOL_OUTPUT_BYTES / 2)],
        &s[ceil_char_boundary(s, s.len() - MAX_TOOL_OUTPUT_BYTES / 2)..],
    )
}

fn bound(s: &str) -> String {
    if s.len() <= MAX_TOOL_OUTPUT_BYTES {
        s.to_string()
    } else {
        let (head, tail) = truncated_head_tail(s);
        format!("{head}\n... output truncated ...\n{tail}")
    }
}

/// Chars of `s` that survive [`bound`]: everything when it fits, otherwise
/// the head and tail only. This is the `N` in the spill marker.
fn preserved_char_count(s: &str) -> usize {
    if s.len() <= MAX_TOOL_OUTPUT_BYTES {
        s.chars().count()
    } else {
        let (head, tail) = truncated_head_tail(s);
        head.chars().count() + tail.chars().count()
    }
}

/// Ceiling on the on-disk spill store. Spilled outputs accumulate under the
/// project `.haru/tool-output/` folder; once the folder passes this, the
/// oldest files are deleted on the next spill.
const MAX_TOOL_OUTPUT_STORE_BYTES: u64 = 200 * 1024 * 1024;

/// The spill folder for a sandbox root: `<root>/.haru/tool-output/`, the
/// same project-local `.haru` storage the attachment import uses
/// (`agent::attachments`), so the spilled file stays readable with the
/// agent's own file tools and out of git (`.haru/` is ignored).
fn tool_output_dir(sandbox_root: &str) -> std::path::PathBuf {
    std::path::Path::new(sandbox_root)
        .join(".haru")
        .join("tool-output")
}

fn spill_file_name(tool: &str) -> String {
    let safe: String = tool
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let safe = if safe.is_empty() {
        "tool"
    } else {
        safe.as_str()
    };
    format!("tool_{}_{}.txt", uuid::Uuid::new_v4(), safe)
}

/// Oldest-first eviction set that brings `files` (path, size, modified) to
/// `cap_bytes`; empty when already within it. Pure so the rotation policy is
/// testable without filesystem timestamps.
fn tool_output_evictions(
    files: &[(std::path::PathBuf, u64, std::time::SystemTime)],
    cap_bytes: u64,
) -> Vec<std::path::PathBuf> {
    let total: u64 = files.iter().map(|file| file.1).sum();
    if total <= cap_bytes {
        return Vec::new();
    }
    let mut oldest_first: Vec<&(std::path::PathBuf, u64, std::time::SystemTime)> =
        files.iter().collect();
    oldest_first.sort_by_key(|file| file.2);
    let mut remaining = total;
    let mut evict = Vec::new();
    for file in oldest_first {
        if remaining <= cap_bytes {
            break;
        }
        remaining = remaining.saturating_sub(file.1);
        evict.push(file.0.clone());
    }
    evict
}

/// Delete oldest spill files until the folder is within `cap_bytes`.
/// `keep` (the file just written) counts toward the total but is never
/// deleted, so the marker handed back with it always resolves.
fn enforce_tool_output_cap(dir: &std::path::Path, cap_bytes: u64, keep: Option<&std::path::Path>) {
    let keep_len = keep
        .and_then(|path| std::fs::metadata(path).ok())
        .map(|meta| meta.len())
        .unwrap_or(0);
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut files = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if keep == Some(path.as_path()) {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        files.push((
            path,
            meta.len(),
            meta.modified().unwrap_or(std::time::SystemTime::UNIX_EPOCH),
        ));
    }
    for path in tool_output_evictions(&files, cap_bytes.saturating_sub(keep_len)) {
        let _ = std::fs::remove_file(path);
    }
}

/// Write the full output to the spill folder and rotate it to the cap.
/// Best-effort: any IO failure yields `None` and the caller keeps the plain
/// truncated text.
fn spill_full_tool_output(
    sandbox_root: &str,
    tool: &str,
    full: &str,
) -> Option<std::path::PathBuf> {
    let dir = tool_output_dir(sandbox_root);
    std::fs::create_dir_all(&dir).ok()?;
    let path = dir.join(spill_file_name(tool));
    std::fs::write(&path, full).ok()?;
    enforce_tool_output_cap(&dir, MAX_TOOL_OUTPUT_STORE_BYTES, Some(&path));
    Some(path)
}

/// Finalize one raw tool text for the model: unchanged when it fits the cap;
/// otherwise the [`bound`] head/tail with the full text spilled to disk and
/// a trailing marker, `\n[showing first N of M chars; full output saved to
/// <path>]`, where N is the chars [`bound`] preserved and M the full char
/// count. On a spill failure the plain [`bound`] text is returned with no
/// path, exactly as before spill existed.
fn finalized_tool_output(sandbox_root: &str, tool: &str, raw: &str) -> (String, Option<String>) {
    if raw.len() <= MAX_TOOL_OUTPUT_BYTES {
        return (raw.to_string(), None);
    }
    let bounded = bound(raw);
    let Some(path) = spill_full_tool_output(sandbox_root, tool, raw) else {
        return (bounded, None);
    };
    let path = path.to_string_lossy().into_owned();
    let shown_chars = preserved_char_count(raw);
    let total_chars = raw.chars().count();
    (
        format!(
            "{bounded}\n[showing first {shown_chars} of {total_chars} chars; \
             full output saved to {path}]"
        ),
        Some(path),
    )
}

/// A 1500-byte preview of the file a patch failed against: 750 bytes at each
/// end, cut on char boundaries so a multi-byte character at either edge cannot
/// panic.
fn failed_patch_preview(content: &str) -> String {
    if content.len() <= 1_500 {
        return content.to_string();
    }
    let head = &content[..floor_char_boundary(content, 750)];
    let tail = &content[ceil_char_boundary(content, content.len() - 750)..];
    format!("{head}\n...[truncated]...\n{tail}")
}

fn join_paths(root: &str, path: &str) -> String {
    if std::path::Path::new(path).is_absolute() {
        path.to_string()
    } else {
        // Join with the native separator: a Windows root can be a verbatim
        // `\\?\C:\...` path, and verbatim paths do not accept `/` as a
        // separator (`is_dir()` on `\\?\C:/proj/src` is false).
        std::path::Path::new(root)
            .join(path)
            .to_string_lossy()
            .into_owned()
    }
}

/// Execute a sub-agent tool call as `agent_id`, through the Tool Router.
///
/// Routing is the point. Every tool path that went straight to `run_tool`
/// bypassed `router::claims`, and the claims store is the only thing that
/// *refuses* a write to a file another agent holds — so two `delegate`
/// sub-agents, or a sub-agent and the main agent, both patched the same file and
/// the second silently won. Going through [`crate::router::bridge::dispatch_tool`]
/// buys three things the direct call did not have: schema validation, unknown-tool
/// denial, and the write claim.
///
/// `agent_id` must be the **sub-agent's** id, not the session's. The claim store
/// keys on it, so passing the session id would make every sub-agent in a turn
/// look like the same writer to itself and to its siblings.
///
/// The permission gate is *not* run here: `dispatch_tool` runs it, exactly once,
/// inside the router's policy stage (`GateAuthority::Legacy`). Running it here as
/// well would prompt the user twice for the same `Confirm`-class call.
pub async fn execute_sub_agent_tool_as(
    app_handle: &AppHandle,
    sandbox_root: &str,
    agent_id: &str,
    name: &str,
    args: &serde_json::Value,
) -> ToolOutput {
    let routed = with_active_agent(
        agent_id,
        crate::router::bridge::dispatch_tool(
            app_handle,
            agent_id,
            active_tool_session(),
            name,
            args.clone(),
            sandbox_root,
        ),
    )
    .await;
    match routed {
        crate::router::DispatchOutcome::Completed { result, .. } => {
            if let Some(mut decoded) = decode_routed_result(&result) {
                decoded.name = name.to_string();
                let (output, full_output_path) =
                    finalized_tool_output(sandbox_root, name, &decoded.output);
                decoded.output = output;
                if full_output_path.is_some() {
                    decoded.full_output_path = full_output_path;
                }
                return decoded;
            }
            let output = result
                .as_str()
                .map(str::to_string)
                .unwrap_or_else(|| result.to_string());
            let raw = raw_result_text(&result).unwrap_or(&output);
            let mut modified_files = modified_files_of(name, args);
            if name == "apply_multi_patch" {
                modified_files = successful_multi_patch_paths(modified_files, raw);
            }
            let outcome = classify_tool_outcome(name, raw);
            if outcome == ToolOutcome::Failed {
                modified_files.clear();
            }
            let (output, full_output_path) = finalized_tool_output(sandbox_root, name, &output);
            ToolOutput {
                name: name.to_string(),
                output,
                modified_file: modified_files.first().cloned(),
                modified_files,
                outcome,
                full_output_path,
            }
        }
        crate::router::DispatchOutcome::Denied { reason } => {
            ToolOutput::failed(name, sandbox_root, format!("Tool error: {}", reason))
        }
        // Sub-agents have no approval round trip of their own: the legacy gate
        // inside the router is the authority and it has already had its say by
        // the time this is reachable. Reported rather than treated as success.
        crate::router::DispatchOutcome::NeedsApproval { reason, .. } => ToolOutput::failed(
            name,
            sandbox_root,
            format!(
                "Tool error: '{}' needs approval, which a sub-agent cannot ask for. Finish the work \
                 that does not need it and report the rest. ({reason})",
                name
            ),
        ),
        crate::router::DispatchOutcome::Failed { error } => {
            ToolOutput::failed(name, sandbox_root, format!("Tool error: {}", error))
        }
    }
}

/// Execute a tool with no permission gate in front of it.
///
/// Reached only through the router (`HarnessExecutor`), whose policy stage runs
/// `enforce_tool_gate` first because `GateAuthority::Legacy` makes it the
/// authority. The ungated entry point exists so the harness run loop can gate,
/// stream a denial into the turn history, and *then* dispatch without the gate
/// being consulted twice for the same `Confirm`-class call.
pub async fn execute_sub_agent_tool_ungated(
    app_handle: &AppHandle,
    sandbox_root: &str,
    name: &str,
    args: &serde_json::Value,
) -> ToolOutput {
    let mut code_mode_meta = None;
    let result =
        run_tool_with_meta(app_handle, sandbox_root, name, args, &mut code_mode_meta).await;
    match result {
        Ok(output) => {
            let (outcome, modified_files) = match code_mode_meta {
                Some(meta) => (meta.outcome, meta.modified_files),
                None => {
                    let mut modified_files = modified_files_of(name, args);
                    if name == "apply_multi_patch" {
                        modified_files = successful_multi_patch_paths(modified_files, &output);
                    }
                    let outcome = classify_tool_outcome(name, &output);
                    if outcome == ToolOutcome::Failed {
                        modified_files.clear();
                    }
                    (outcome, modified_files)
                }
            };
            let (output, full_output_path) = finalized_tool_output(sandbox_root, name, &output);
            ToolOutput {
                name: name.to_string(),
                output,
                modified_file: modified_files.first().cloned(),
                modified_files,
                outcome,
                full_output_path,
            }
        }
        Err(e) => {
            let output = format!("Tool error: {}", e);
            // A Code Mode failure after a successful inner edit still changed
            // the workspace. Keep the typed partial outcome and paths.
            let (outcome, modified_files) = match code_mode_meta {
                Some(meta) => (meta.outcome, meta.modified_files),
                None => (ToolOutcome::Failed, Vec::new()),
            };
            let (output, full_output_path) = finalized_tool_output(sandbox_root, name, &output);
            ToolOutput {
                name: name.to_string(),
                output,
                modified_file: modified_files.first().cloned(),
                modified_files,
                outcome,
                full_output_path,
            }
        }
    }
}

pub fn modified_file_of(name: &str, args: &serde_json::Value) -> Option<String> {
    modified_files_of(name, args).into_iter().next()
}

/// The typed scope a `quality.check` call asks for.
///
/// Kept out of the executor match arm so the mapping is testable without
/// running the gate. `paths` wins over `scope`; an unknown scope is the safe
/// default (changed files), never the whole project by accident.
pub fn quality_scope_from_args(args: &serde_json::Value) -> crate::quality::QualityScope {
    use crate::quality::QualityScope;
    if let Some(paths) = args.get("paths").and_then(|value| value.as_array()) {
        let paths: Vec<String> = paths
            .iter()
            .filter_map(|path| path.as_str())
            .take(500)
            .map(str::to_string)
            .collect();
        if !paths.is_empty() {
            return QualityScope::Explicit { paths };
        }
    }
    match args
        .get("scope")
        .and_then(|value| value.as_str())
        .unwrap_or("changed_files")
    {
        "project" => QualityScope::Project,
        _ => QualityScope::ChangedFiles,
    }
}

/// Every workspace path a direct (non-Code-Mode) write tool names. The router
/// and the run loop need all of them: `apply_multi_patch` can touch eight files
/// in one call, and a partial success must still report the files it changed.
pub fn modified_files_of(name: &str, args: &serde_json::Value) -> Vec<String> {
    match name {
        "write_to_file" | "edit_file" | "apply_patch" | "edit_lines" => args
            .get("path")
            .and_then(|p| p.as_str())
            .map(|path| vec![path.to_string()])
            .unwrap_or_default(),
        "apply_multi_patch" => args
            .get("patches")
            .and_then(|patches| patches.as_array())
            .map(|patches| {
                patches
                    .iter()
                    .filter_map(|patch| patch.get("path").and_then(|p| p.as_str()))
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default(),
        _ => Vec::new(),
    }
}

/// Classify a direct tool result from its model-facing text.
///
/// Code Mode gets its outcome from the per-call table in
/// `agent_tools::code_mode::CodeModeResult`; this fallback exists for the
/// legacy arms whose only return value is a string. It deliberately recognises
/// the refusal shapes those arms already use so a failed patch is not reported
/// as an optimistic `ok`.
pub fn classify_tool_outcome(name: &str, output: &str) -> ToolOutcome {
    if output.starts_with("Tool error:") {
        return ToolOutcome::Failed;
    }
    match name {
        "apply_patch" if output.starts_with("Patch failed:") => ToolOutcome::Failed,
        "edit_lines" if output.starts_with("Edit failed:") => ToolOutcome::Failed,
        "apply_multi_patch" => {
            let mut ok = 0usize;
            let mut failed = 0usize;
            for line in output.lines() {
                if line.starts_with("OK ") {
                    ok += 1;
                } else if line.starts_with("FAIL ") {
                    failed += 1;
                }
            }
            if failed == 0 {
                ToolOutcome::Succeeded
            } else if ok == 0 {
                ToolOutcome::Failed
            } else {
                ToolOutcome::Partial
            }
        }
        _ => ToolOutcome::Succeeded,
    }
}

/// Keep only the paths accepted by `apply_multi_patch`'s per-entry status.
pub fn successful_multi_patch_paths(paths: Vec<String>, output: &str) -> Vec<String> {
    paths
        .into_iter()
        .filter(|path| {
            output
                .lines()
                .any(|line| line.starts_with(&format!("OK {path} (")))
        })
        .collect()
}

/// Decode the structured envelope the bridge sends through the router for Code
/// Mode. The router's normalizer wraps it once more as
/// `{ok, output, truncated, original_chars}`, so both layers are unwrapped.
pub fn decode_routed_result(result: &serde_json::Value) -> Option<ToolOutput> {
    let payload = if result.get("haru_tool_result").is_some() {
        result
    } else {
        result.get("output").unwrap_or(result)
    };
    if payload
        .get("haru_tool_result")
        .and_then(serde_json::Value::as_bool)
        != Some(true)
    {
        return None;
    }
    let output = payload
        .get("output")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_string();
    let outcome = payload
        .get("outcome")
        .and_then(|value| serde_json::from_value(value.clone()).ok())
        .unwrap_or_default();
    let modified_files: Vec<String> = payload
        .get("modified_files")
        .and_then(serde_json::Value::as_array)
        .map(|paths| {
            paths
                .iter()
                .filter_map(serde_json::Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let modified_file = modified_files.first().cloned();
    let full_output_path = payload
        .get("full_output_path")
        .and_then(serde_json::Value::as_str)
        .map(str::to_string);
    Some(ToolOutput {
        name: String::new(),
        output,
        modified_file,
        modified_files,
        outcome,
        full_output_path,
    })
}

/// Extract the raw tool text from the router's normalizer envelope, when there
/// is one. Used only for classifying legacy string results; callers that need
/// to preserve the envelope still receive it unchanged.
fn raw_result_text(result: &serde_json::Value) -> Option<&str> {
    result.get("output").and_then(serde_json::Value::as_str)
}

/// Hits returned to the model before it is asked to narrow the query. The hard
/// ceiling is `MAX_TOOL_OUTPUT_BYTES`; this keeps the common answer readable
/// instead of relying on the byte chop, and stays inside what a turn can carry.
const RG_SEARCH_DEFAULT_MAX: usize = 200;
const RG_SEARCH_MAX_MAX: usize = 2_000;

/// `rg_search`, on the real ripgrep engine (`crate::ws_search::rg`).
///
/// It has its own arm rather than sharing `grep_search`'s on purpose. That arm
/// is a plain literal, case-insensitive line scan: no regex, no globs, no
/// ignore-file handling, no binary detection — so routing `rg_search` to it
/// meant a tool named after ripgrep doing something ripgrep does not do, and
/// calling it "faster and .gitignore-aware" in its schema. This arm runs the
/// same engine the editor's search panel runs (ripgrep when it is on `PATH`,
/// the built-in walker otherwise) and says in the answer which one ran, so a
/// degraded search cannot read as a ripgrep one.
///
/// The arguments are `crate::ws_search::WsSearchParams` one-for-one; the
/// documented set lives in the `rg_search` schema in
/// `crate::swarm::llm::default_tool_schemas`.
async fn rg_search(sandbox_root: &str, args: &serde_json::Value) -> Result<String, String> {
    use crate::ws_search::{WsSearchParams, WsSearchScope};

    let query = get_str(args, "query")?;
    let include_globs = get_str_list(args, "include_globs");
    let exclude_globs = get_str_list(args, "exclude_globs");
    let max_results = get_u64(args, "max_results")
        .map(|v| (v as usize).clamp(1, RG_SEARCH_MAX_MAX))
        .unwrap_or(RG_SEARCH_DEFAULT_MAX);

    // `path` is the one argument the search params do not carry. A file becomes
    // the file scope, a directory a directory scope, and an absent path the
    // whole project. `WsSearchParams::resolve` contain-checks whatever is named
    // here, so this cannot widen the search past the sandbox.
    let scope = match args.get("path").and_then(|p| p.as_str()).map(str::trim) {
        None | Some("") | Some(".") | Some("./") => WsSearchScope::Workspace,
        Some(path) => {
            let full = join_paths(sandbox_root, path);
            if std::path::Path::new(&full).is_dir() {
                WsSearchScope::Directory {
                    path: path.to_string(),
                }
            } else {
                WsSearchScope::Files {
                    paths: vec![path.to_string()],
                }
            }
        }
    };

    let params = WsSearchParams {
        root: sandbox_root.to_string(),
        query: query.to_string(),
        regex: get_bool(args, "regex"),
        case_sensitive: get_bool(args, "case_sensitive"),
        whole_word: get_bool(args, "whole_word"),
        include_globs,
        exclude_globs,
        max_results,
        scope,
    };

    let out = tauri::async_runtime::spawn_blocking(move || crate::ws_search::search_once(&params))
        .await
        .map_err(|e| format!("rg_search join failed: {}", e))??;
    Ok(render_rg_hits(&out))
}

/// One `path:line:column: text` line per hit, under a header that names the
/// engine and whether the result set was cut short.
fn render_rg_hits(out: &crate::ws_search::SearchOutcome) -> String {
    let mut files: Vec<&str> = out.hits.iter().map(|h| h.file_path.as_str()).collect();
    files.sort_unstable();
    files.dedup();
    let mut s = format!(
        "{} hit(s) in {} file(s) — engine: {}\n",
        out.hits.len(),
        files.len(),
        out.engine.as_str()
    );
    if out.report.truncated {
        s.push_str("(results truncated — narrow the query, path or globs, or raise max_results)\n");
    }
    for hit in &out.hits {
        s.push_str(&format!(
            "{}:{}:{}: {}\n",
            hit.file_path, hit.line, hit.column, hit.line_text
        ));
    }
    // A file ripgrep could not read is not a match, and omitting the warning
    // would let "no hits here" stand in for "this file was never searched".
    for w in out.report.warnings.iter().take(5) {
        s.push_str(&format!("warning[{}]: {}\n", w.kind, w.message));
    }
    if out.report.warnings.len() > 5 {
        s.push_str(&format!(
            "… and {} more warning(s)\n",
            out.report.warnings.len() - 5
        ));
    }
    s
}

/// Host-facing command execution. `TauriHost::run_command` calls this so the
/// tool arm and the host boundary use the same implementation (secrets env,
/// background handling, captured output).
pub(crate) async fn run_host_command(
    app_handle: &AppHandle,
    sandbox_root: &str,
    command: &str,
    timeout_secs: u64,
    background: bool,
) -> Result<String, String> {
    let envs = crate::secrets_store::resolve_env(app_handle, sandbox_root).unwrap_or_default();
    if background {
        spawn_background_command(sandbox_root, command, timeout_secs, envs).await
    } else {
        run_captured_command(sandbox_root, command, timeout_secs, envs).await
    }
}

/// Typed metadata a Code Mode run produces for the outer tool call. It cannot
/// be recovered from the rendered string: the renderer is for the model, while
/// this drives the checkpoint, history, telemetry and the UI.
#[derive(Debug, Clone)]
struct CodeModeToolMeta {
    outcome: ToolOutcome,
    modified_files: Vec<String>,
}

/// Inner tools that can change the working tree. `run_command` is deliberately
/// not included: it is classified as a command, not an edit, exactly as the
/// ordinary run loop treats it. A shell command that writes files therefore has
/// the same checkpoint boundary it has outside Code Mode.
///
/// The list lives in `agent_tools::code_mode` so the result accounting there
/// and this checkpoint decision cannot disagree.
fn code_mode_tool_mutates(tool: &str) -> bool {
    crate::agent_tools::code_mode::mutates_workspace(tool)
}

/// The session context a Code Mode call belongs to.
///
/// One read of the active session serves both the pre-edit checkpoint (which
/// checkout it belongs to) and inner authorization (which access mode and
/// approval session the host gate must use), so the two cannot disagree.
struct CodeModeSessionScope {
    project_dir: std::path::PathBuf,
    worktree: Option<String>,
    thread_id: Option<String>,
    session_id: Option<String>,
    access: haru_host::Access,
}

/// Access a Code Mode call inherits from its session.
///
/// Plan mode is a read-only host, not just a tool-list filter, and the run loop
/// applies the same rule to the outer call. With no session to scope against,
/// this matches the ordinary tool host.
fn code_mode_session_access(mode: Option<&str>) -> haru_host::Access {
    match mode {
        Some("plan") => haru_host::Access::ReadOnly,
        _ => haru_host::Access::ReadWrite,
    }
}

fn code_mode_session_scope(sandbox_root: &str) -> CodeModeSessionScope {
    let session = active_tool_session().and_then(|session_id| {
        crate::agent::harness::SESSIONS
            .lock()
            .get(&session_id)
            .cloned()
    });
    match session {
        Some(state) => {
            let project_dir = if state.dir.trim().is_empty() {
                std::path::PathBuf::from(sandbox_root)
            } else {
                std::path::PathBuf::from(&state.dir)
            };
            CodeModeSessionScope {
                project_dir,
                worktree: state.worktree.clone(),
                thread_id: state
                    .thread_id
                    .clone()
                    .or_else(|| Some(state.session_id.clone())),
                access: code_mode_session_access(Some(state.mode.as_str())),
                session_id: Some(state.session_id),
            }
        }
        None => CodeModeSessionScope {
            project_dir: std::path::PathBuf::from(sandbox_root),
            worktree: None,
            thread_id: None,
            session_id: None,
            access: haru_host::Access::ReadWrite,
        },
    }
}

/// Create the ordinary pre-edit checkpoint through the host abstraction. This
/// is the same `HaruHost::checkpoint` the run loop uses, so the desktop records
/// the same rich checkpoint events and a future headless host can differ.
async fn ensure_code_mode_checkpoint(app: &AppHandle, sandbox_root: &str) -> Result<(), String> {
    let scope = code_mode_session_scope(sandbox_root);
    let app = app.clone();
    tokio::task::spawn_blocking(move || {
        let host = crate::host::TauriHost::new(
            app,
            scope.project_dir,
            scope.worktree,
            scope.access,
            scope.thread_id,
            scope.session_id,
        );
        host.checkpoint("Before: Code Mode edit").map(|_| ())
    })
    .await
    .map_err(|error| format!("checkpoint worker failed: {error}"))?
}

/// Authorize one tool call made inside a Code Mode script.
///
/// Inner calls go through the same host gate as direct calls: saved rules,
/// sandbox scope, blocked-command classification, the session's read-only
/// policy and, for a `Confirm` action, its own approval when review is on.
/// The outer script approval is deliberately not inherited - approving one
/// script must not pre-approve every action it can invent later - so each
/// operation is decided independently, without an escalation shortcut.
async fn authorize_code_mode_inner(
    app_handle: &AppHandle,
    sandbox_root: &str,
    tool: &str,
    args: &serde_json::Value,
) -> Result<(), String> {
    let scope = code_mode_session_scope(sandbox_root);
    // Pin the host workspace to the sandbox root the outer call was scoped to,
    // so an inner path cannot be checked against a wider directory than the
    // one the script was allowed to touch.
    let host = crate::host::TauriHost::new(
        app_handle.clone(),
        std::path::PathBuf::from(sandbox_root),
        None,
        scope.access,
        scope.thread_id,
        scope.session_id,
    );
    host.authorize_tool(tool, args).await
}

async fn run_tool_with_meta(
    app_handle: &AppHandle,
    sandbox_root: &str,
    name: &str,
    args: &serde_json::Value,
    code_mode_meta: &mut Option<CodeModeToolMeta>,
) -> Result<String, String> {
    if crate::swarm::recall::handles(name) {
        return crate::swarm::recall::execute(app_handle, sandbox_root, name, args).await;
    }
    // Route checkout operations together: inspecting the base while editing
    // the goal branch would give a worker stale input for every subsequent edit.
    // Keep project-scoped history, credentials and management on the base.
    let checkout = if matches!(
        name,
        "view_file"
            | "view_file_range"
            | "read_lines"
            | "batch_read"
            | "list_dir"
            | "find_files"
            | "grep_search"
            | "rg_search"
            | "git_status"
            | "git_diff"
            | "write_to_file"
            | "edit_file"
            | "apply_patch"
            | "edit_lines"
            | "apply_multi_patch"
            | "code_mode"
            | "run_command"
            | "check_diagnostics"
    ) {
        active_tool_session()
            .map(|session| crate::world::crews::bound_checkout(app_handle, &session, sandbox_root))
            .transpose()?
            .flatten()
    } else {
        None
    };
    let sandbox_root = checkout.as_deref().unwrap_or(sandbox_root);
    // Aleph crew goal isolation: a session bound to a goal may only write
    // files its goal owns (and never files leased to another goal), and a
    // blocked/completed goal may not write at all. Sessions without a goal
    // binding pass straight through.
    if matches!(
        name,
        "write_to_file" | "edit_file" | "apply_patch" | "edit_lines" | "apply_multi_patch"
    ) {
        let paths = modified_files_of(name, args);
        crate::world::crews::check_write_isolation(
            app_handle,
            sandbox_root,
            active_tool_session().as_deref(),
            &paths,
        )?;
    }
    // Aleph crew goal / lease / revision-aware test / filtered world / handoff
    // tools live in `world::crews` and are dispatched here.
    if crate::world::crews::is_aleph_crew_tool(name) {
        return crate::world::crews::execute_tool(
            app_handle,
            name,
            args,
            active_tool_session().as_deref(),
            active_agent_id().as_deref(),
        )
        .await;
    }
    match name {
        "view_file" => {
            let path = get_str(args, "path")?;
            let offset = get_u64(args, "offset");
            let limit = get_u64(args, "limit");
            let host = crate::host::TauriHost::tool_host(app_handle, sandbox_root);
            if offset.is_some() || limit.is_some() {
                let start = offset.unwrap_or(1).max(1) as usize;
                let take = limit.unwrap_or(2000).clamp(1, 2000) as usize;
                let end = start.saturating_add(take - 1);
                host.read_lines(path, start, end).await
            } else {
                host.read_file(path, None).await
            }
        }
        "view_file_range" | "read_lines" => {
            let path = get_str(args, "path")?;
            let start = get_u64(args, "start_line").unwrap_or(1) as usize;
            let end = get_u64(args, "end_line").unwrap_or(200) as usize;
            let host = crate::host::TauriHost::tool_host(app_handle, sandbox_root);
            host.read_lines(path, start, end).await
        }
        "batch_read" => {
            let files = args
                .get("files")
                .and_then(|f| f.as_array())
                .ok_or("batch_read requires a 'files' array")?;
            let host = crate::host::TauriHost::tool_host(app_handle, sandbox_root);
            let mut out = Vec::new();
            for f in files.iter().take(6) {
                let path = f
                    .get("path")
                    .and_then(|p| p.as_str())
                    .ok_or("batch_read entry missing 'path'")?;
                let offset = f.get("offset").and_then(|v| v.as_u64());
                let limit = f.get("limit").and_then(|v| v.as_u64());
                let start = f
                    .get("start_line")
                    .and_then(|v| v.as_u64())
                    .or(offset)
                    .unwrap_or(1) as usize;
                let end = f
                    .get("end_line")
                    .and_then(|v| v.as_u64())
                    .map(|v| v as usize)
                    .unwrap_or_else(|| {
                        start.saturating_add(limit.unwrap_or(120).clamp(1, 2000) as usize - 1)
                    });
                match host.read_lines(path, start, end).await {
                    Ok(content) => {
                        out.push(format!("### {} (L{}-{})\n{}", path, start, end, content))
                    }
                    Err(e) => out.push(format!("### {}\nError: {}", path, e)),
                }
            }
            Ok(out.join("\n\n"))
        }
        "code_mode" => {
            let language = args
                .get("language")
                .and_then(|v| v.as_str())
                .unwrap_or("js")
                .to_string();
            let script = args
                .get("code")
                .or_else(|| args.get("script"))
                .and_then(|v| v.as_str())
                .ok_or("code_mode requires 'code'")?
                .to_string();
            let timeout_secs = args
                .get("timeout_secs")
                .and_then(|v| v.as_u64())
                .unwrap_or(60)
                .clamp(1, 300);
            let req = crate::agent_tools::code_mode::CodeModeRequest {
                language,
                script,
                cwd: sandbox_root.to_string(),
                timeout_secs,
            };
            let checkpointed = Arc::new(AtomicBool::new(false));
            let checkpointed_for_callback = Arc::clone(&checkpointed);
            let res = crate::agent_tools::code_mode::run(req, |tool_name, tool_args| {
                let app = app_handle.clone();
                let root = sandbox_root.to_string();
                let checkpointed = Arc::clone(&checkpointed_for_callback);
                Box::pin(async move {
                    // Every inner call is authorized on its own by the same
                    // host gate a direct call uses. The outer script approval
                    // is not inherited, so a script cannot pre-approve actions
                    // it invents later; with review on, a Confirm action gets
                    // its own decision.
                    authorize_code_mode_inner(&app, &root, &tool_name, &tool_args).await?;
                    // A Code Mode edit is an edit. Arm the same pre-edit
                    // checkpoint the ordinary edit tools use before the first
                    // inner mutation, so a script that writes and then throws
                    // is still undoable.
                    if code_mode_tool_mutates(&tool_name)
                        && !checkpointed.swap(true, Ordering::SeqCst)
                    {
                        if let Err(error) = ensure_code_mode_checkpoint(&app, &root).await {
                            tracing::warn!(
                                target: "haru_lib::swarm::tools",
                                error = %error,
                                "code_mode pre-edit checkpoint failed; the edit will still run"
                            );
                        }
                    }
                    let out = execute_code_mode_tool_routed(
                        app,
                        root,
                        tool_name.clone(),
                        tool_args.clone(),
                    )
                    .await?;
                    // Do not slice JSON results as text. `list_dir` is
                    // truncated at entry boundaries into valid JSON; every
                    // other tool keeps the existing bounded text shape.
                    Ok(crate::agent_tools::code_mode::tool_result_value(
                        &tool_name, &tool_args, out,
                    ))
                })
            })
            .await
            .map_err(|e| format!("code_mode error [{}]: {}", e.code(), e))?;

            let outcome = match res.outcome() {
                crate::agent_tools::code_mode::CodeModeOutcome::Completed => ToolOutcome::Succeeded,
                crate::agent_tools::code_mode::CodeModeOutcome::CompletedWithFailures
                | crate::agent_tools::code_mode::CodeModeOutcome::Partial => ToolOutcome::Partial,
                crate::agent_tools::code_mode::CodeModeOutcome::Failed => ToolOutcome::Failed,
            };
            // Record this before returning: a failed script that changed files
            // must still feed checkpoint/verification/history accounting.
            *code_mode_meta = Some(CodeModeToolMeta {
                outcome,
                modified_files: res.mutated_paths(),
            });

            let rendered = res.render_for_model(10_000);
            if let Some(error) = &res.error {
                return Err(if rendered.trim().is_empty() {
                    format!("Code Mode failed: {error}")
                } else {
                    rendered
                });
            }
            Ok(rendered)
        }
        "list_dir" => {
            let path = get_str(args, "path").unwrap_or(".");
            let res =
                crate::agent_tools::agent_list_dir(sandbox_root.to_string(), path.to_string())
                    .await?;
            let json = serde_json::to_string_pretty(&res).map_err(|e| e.to_string())?;
            Ok(json)
        }
        "grep_search" => {
            let pattern = get_str(args, "pattern")?;
            let path = args.get("path").and_then(|p| p.as_str()).unwrap_or(".");
            let case_sensitive = args.get("case_sensitive").and_then(|v| v.as_bool());
            let max_matches = args
                .get("max_matches")
                .and_then(|v| v.as_u64())
                .map(|v| v as usize);
            let res = crate::agent_tools::agent_grep(
                sandbox_root.to_string(),
                pattern.to_string(),
                path.to_string(),
                case_sensitive,
                max_matches,
            )
            .await?;
            Ok(serde_json::to_string_pretty(&res.matches).unwrap_or_else(|_| "[]".to_string()))
        }
        "rg_search" => rg_search(sandbox_root, args).await,
        "find_files" => {
            let pattern = get_str(args, "pattern").unwrap_or("");
            let res = crate::agent_tools::agent_find_files(
                sandbox_root.to_string(),
                pattern.to_string(),
                None,
            )
            .await?;
            Ok(res.files.join("\n"))
        }
        "write_to_file" => {
            let path = get_str(args, "path")?;
            let content = get_str(args, "content")?;
            let host = crate::host::TauriHost::tool_host(app_handle, sandbox_root);
            host.write_file(path, content).await?;
            Ok(format!("File written successfully: {}", path))
        }
        "edit_file" => {
            let path = get_str(args, "path")?;
            let old_text = get_str(args, "old_text").or_else(|_| get_str(args, "target"))?;
            let new_text = get_str(args, "new_text").or_else(|_| get_str(args, "replacement"))?;
            let replace_all = args
                .get("replace_all")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let full = join_paths(sandbox_root, path);
            crate::agent_tools::check_scope_access(
                &std::path::PathBuf::from(&full),
                sandbox_root,
                haru_host::RootAccess::Write,
            )?;
            let updated = apply_exact_text_edit(&full, old_text, new_text, replace_all)?;
            let host = crate::host::TauriHost::tool_host(app_handle, sandbox_root);
            host.write_file(path, &updated.new_content).await?;
            Ok(updated.summary)
        }
        "apply_patch" => {
            let path = get_str(args, "path")?;
            let patch = get_str(args, "patch")?;
            let full = join_paths(sandbox_root, path);
            crate::agent_tools::check_scope_access(
                &std::path::PathBuf::from(&full),
                sandbox_root,
                haru_host::RootAccess::Write,
            )?;
            let result = crate::patch::apply_patch(&full, patch)?;
            if result.applied {
                Ok(format!(
                    "Patch applied (confidence: {}). {}",
                    result.confidence, result.message
                ))
            } else {
                let preview = std::fs::read_to_string(&full)
                    .map(|c| failed_patch_preview(&c))
                    .unwrap_or_default();
                Ok(format!(
                    "Patch failed: {}\n\nCurrent file:\n```\n{}\n```",
                    result.message, preview
                ))
            }
        }
        "edit_lines" => {
            let path = get_str(args, "path")?;
            let start = get_u64(args, "start_line").unwrap_or(1) as usize;
            let end = get_u64(args, "end_line").unwrap_or(start as u64) as usize;
            let new_content = get_str(args, "new_content")?;
            let full = join_paths(sandbox_root, path);
            crate::agent_tools::check_scope_access(
                &std::path::PathBuf::from(&full),
                sandbox_root,
                haru_host::RootAccess::Write,
            )?;
            let file_res = crate::agent_tools::agent_read_lines(
                sandbox_root.to_string(),
                path.to_string(),
                start,
                end,
            )
            .await?;
            let patch = format!(
                "<<<<<<< SEARCH\n{}\n=======\n{}\n>>>>>>> REPLACE",
                file_res.content, new_content
            );
            let result = crate::patch::apply_patch(&full, &patch)?;
            if result.applied {
                Ok(format!(
                    "Lines {}-{} edited (confidence: {}).",
                    start, end, result.confidence
                ))
            } else {
                Ok(format!("Edit failed: {}", result.message))
            }
        }
        "apply_multi_patch" => {
            let patches = args
                .get("patches")
                .and_then(|p| p.as_array())
                .ok_or("apply_multi_patch requires a 'patches' array")?;
            if patches.len() > 8 {
                return Err("apply_multi_patch supports at most 8 patches per call".to_string());
            }
            let mut lines = Vec::new();
            let mut ok_count = 0usize;
            for entry in patches {
                let path = entry
                    .get("path")
                    .and_then(|p| p.as_str())
                    .ok_or("apply_multi_patch entry missing 'path'")?;
                let full = join_paths(sandbox_root, path);
                let scope_ok = crate::agent_tools::check_scope_access(
                    &std::path::PathBuf::from(&full),
                    sandbox_root,
                    haru_host::RootAccess::Write,
                );
                if let Err(e) = scope_ok {
                    lines.push(format!("FAIL {}: {}", path, e));
                    continue;
                }
                if let (Some(old_t), Some(new_t)) = (
                    entry
                        .get("old_text")
                        .or_else(|| entry.get("target"))
                        .and_then(|v| v.as_str()),
                    entry
                        .get("new_text")
                        .or_else(|| entry.get("replacement"))
                        .and_then(|v| v.as_str()),
                ) {
                    let replace_all = entry
                        .get("replace_all")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    match apply_exact_text_edit(&full, old_t, new_t, replace_all) {
                        Ok(updated) => {
                            let host = crate::host::TauriHost::tool_host(app_handle, sandbox_root);
                            if let Err(e) = host.write_file(path, &updated.new_content).await {
                                lines.push(format!("FAIL {}: {}", path, e));
                            } else {
                                ok_count += 1;
                                lines.push(format!("OK {} (exact)", path));
                            }
                        }
                        Err(e) => lines.push(format!("FAIL {}: {}", path, e)),
                    }
                    continue;
                }
                let patch_text = entry
                    .get("patch")
                    .and_then(|p| p.as_str())
                    .ok_or("apply_multi_patch entry needs 'patch' or ('old_text' + 'new_text')")?;
                let outcome = (|| {
                    let original = std::fs::read_to_string(&full)
                        .map_err(|e| format!("Cannot read '{}': {}", path, e))?;
                    match crate::patch::apply_patch(&full, patch_text) {
                        Ok(r) if r.applied => Ok(r.confidence),
                        Ok(r) => {
                            let _ = std::fs::write(&full, original);
                            Err(r.message)
                        }
                        Err(e) => {
                            let _ = std::fs::write(&full, original);
                            Err(e)
                        }
                    }
                })();
                match outcome {
                    Ok(confidence) => {
                        ok_count += 1;
                        lines.push(format!(
                            "OK {} (confidence: {:.1})",
                            path,
                            confidence_score(&confidence)
                        ));
                    }
                    Err(e) => lines.push(format!("FAIL {}: {}", path, e)),
                }
            }
            if ok_count == patches.len() {
                Ok(format!(
                    "Applied {} patch(es).\n{}",
                    ok_count,
                    lines.join("\n")
                ))
            } else {
                Ok(lines.join("\n"))
            }
        }
        "delegate" => {
            let task = get_str(args, "task")?;
            let context = args.get("context").and_then(|c| c.as_str()).unwrap_or("");
            let max_turns = args
                .get("max_turns")
                .and_then(|v| v.as_u64())
                .unwrap_or(12)
                .clamp(1, 25) as u32;
            let provider = args.get("provider").and_then(|v| v.as_str());
            let model = args.get("model").and_then(|v| v.as_str());
            execute_delegate(
                app_handle,
                sandbox_root,
                task,
                context,
                max_turns,
                provider,
                model,
            )
            .await
        }
        "delegate_task" => {
            let task = get_str(args, "task")?;
            let title = args.get("title").and_then(|v| v.as_str()).unwrap_or("");
            let context = args.get("context").and_then(|v| v.as_str()).unwrap_or("");
            let kind = args.get("kind").and_then(|v| v.as_str()).unwrap_or("edit");
            let provider = args.get("provider").and_then(|v| v.as_str());
            let model = args.get("model").and_then(|v| v.as_str());
            crate::supervision::delegate_from_tool(
                app_handle,
                sandbox_root,
                title,
                task,
                context,
                kind,
                provider,
                model,
            )
            .await
        }
        "bot_run" => {
            let bot = get_str(args, "bot")?;
            let task = get_str(args, "task")?;
            let name = crate::agent::bots::find_bot(app_handle, bot)?.name;
            let result = crate::agent::bots::run_bot_by_name_or_id(app_handle, bot, task).await?;
            Ok(format!(
                "Bot '{}' is running in thread {} (session {}). Its reply will appear in that thread in the ADE rail.",
                name, result.thread_id, result.session_id
            ))
        }
        "swarm_dag_execute" => {
            let (dag_id, tasks) = if let Some(definition) = args.get("definition") {
                let dag_id = definition
                    .get("dag_id")
                    .and_then(|v| v.as_str())
                    .ok_or("swarm_dag_execute definition missing 'dag_id'")?
                    .to_string();
                let tasks = definition
                    .get("tasks")
                    .ok_or("swarm_dag_execute definition missing 'tasks'")?;
                let tasks: Vec<crate::swarm::commands::DagTaskSpec> =
                    serde_json::from_value(tasks.clone())
                        .map_err(|e| format!("swarm_dag_execute invalid tasks: {}", e))?;
                (dag_id, Some(tasks))
            } else {
                let dag_id = get_str(args, "dag_id")?.to_string();
                let registered = crate::swarm::commands::DAG_RUNS
                    .lock()
                    .contains_key(&dag_id);
                if !registered {
                    return Err(format!(
                        "DAG {} is not registered — pass a full 'definition' instead",
                        dag_id
                    ));
                }
                (dag_id, None)
            };
            if let Some(tasks) = tasks {
                crate::swarm::commands::swarm_dag_define(dag_id.clone(), tasks).await?;
            }
            // Run across a blocking boundary: `swarm_dag_execute` is async and
            // its DAG runner spawns sub-agents back through `run_tool`, so
            // awaiting it inline would form an opaque-type cycle.
            let app2 = app_handle.clone();
            let dir2 = sandbox_root.to_string();
            let dag2 = dag_id.clone();
            let started = tokio::task::spawn_blocking(move || {
                tokio::runtime::Handle::current().block_on(
                    crate::swarm::commands::swarm_dag_execute(
                        app2,
                        dir2,
                        dag2,
                        String::new(),
                        None,
                        None,
                        None,
                        None,
                    ),
                )
            })
            .await
            .map_err(|e| format!("swarm_dag_execute worker panicked: {}", e))??;
            Ok(format!("DAG {} started ({}).", dag_id, started))
        }
        "todo_write" => {
            let session = active_tool_session().ok_or("todo_write requires an active session")?;
            let project = active_project_root().unwrap_or_else(|| sandbox_root.to_string());
            crate::agent::todos::update_from_args(app_handle, &project, &session, args)
        }
        "save_memory_item" => {
            let key = get_str(args, "key")?;
            let value = get_str(args, "value")?;
            crate::db::chat::save_memory_item(
                app_handle.clone(),
                sandbox_root.to_string(),
                key.to_string(),
                value.to_string(),
            )?;
            Ok(format!("âœ“ Persisted: {}", key))
        }
        "memory_search" => {
            let query = get_str(args, "query").unwrap_or("");
            let limit = get_u64(args, "limit").unwrap_or(10) as usize;
            let results = crate::memory::retrieval::search_all_memory(
                app_handle.clone(),
                sandbox_root.to_string(),
                query.to_string(),
                Some(limit),
            )
            .await?;
            if results.is_empty() {
                Ok("No results.".to_string())
            } else {
                Ok(results
                    .iter()
                    .map(|r| {
                        format!(
                            "[{}] {} — {} (score: {:.2})",
                            r.result_type, r.title, r.subtitle, r.score
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n"))
            }
        }
        "memory_graph" => {
            // `focus` is what the sub-agent prompt advertises for this tool,
            // `query` is what the harness schema advertises for the same
            // argument. Read both rather than dropping one on the floor.
            let focus = args
                .get("focus")
                .or_else(|| args.get("query"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|f| !f.is_empty())
                .map(str::to_string);
            let depth = get_u64(args, "depth")
                .unwrap_or(1)
                .clamp(1, GRAPH_MAX_DEPTH) as usize;
            let graph = match focus {
                Some(node) => graph_neighbourhood(app_handle, sandbox_root, &node, depth).await?,
                None => {
                    crate::vanta::commands::graph_overview(sandbox_root.to_string(), None).await?
                }
            };
            render_graph(&graph, "Graph empty — run the indexer first.")
        }
        "graph_search" => {
            // `memory_graph` resolves a node the caller already knows. This is
            // the free-text path: "where is X handled?" is a question about the
            // graph, not an id, and without this the agent can only ever ask
            // about a symbol it has already read.
            let query = args
                .get("query")
                .or_else(|| args.get("focus"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|q| !q.is_empty())
                .ok_or_else(|| "graph_search needs a non-empty 'query'".to_string())?;
            let limit = get_u64(args, "limit").map(|l| l.clamp(1, 300) as usize);
            let graph = crate::vanta::commands::graph_search(
                sandbox_root.to_string(),
                query.to_string(),
                limit,
            )
            .await?;
            render_graph(
                &graph,
                "no node matched — try a shorter or more literal query",
            )
        }
        "vanta" => execute_vanta_tool(app_handle, sandbox_root, args).await,
        "vanta_memory" => execute_vanta_memory_tool(app_handle, sandbox_root, args).await,
        "vanta_note" => execute_vanta_note_tool(app_handle, sandbox_root, args).await,
        "memory_overview" => {
            let overview = crate::memory::retrieval::get_memory_overview(
                app_handle.clone(),
                sandbox_root.to_string(),
            )
            .await?;
            Ok(format!(
                "Files: {}, Symbols: {}, Knowledge: {}, Plans: {}, Decisions: {}",
                overview.file_count,
                overview.symbol_count,
                overview.knowledge_count,
                overview.plan_count,
                overview.decision_count
            ))
        }
        "dependencies" => execute_dependency_tool(app_handle, sandbox_root, args).await,
        "browser_open" => {
            let url = get_str(args, "url")?;
            let tab_id = args
                .get("tab_id")
                .and_then(|value| value.as_str())
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string);
            let goal = args
                .get("goal")
                .and_then(|g| g.as_str())
                .map(str::trim)
                .filter(|g| !g.is_empty())
                .map(|g| g.to_string());
            let status = crate::agent::browser_agent::open(
                app_handle.clone(),
                url.to_string(),
                goal,
                tab_id,
            )
            .await?;
            Ok(serde_json::json!({
                "open": status.open,
                "tab_id": status.active,
                "url": status.url,
                "title": status.title,
                "tabs": status.tabs,
                "hint": "Call browser_wait, then browser_snapshot.",
            })
            .to_string())
        }
        "browser_tabs" => {
            let op = args
                .get("op")
                .and_then(|value| value.as_str())
                .map(str::to_string);
            let tab_id = args
                .get("tab_id")
                .and_then(|value| value.as_str())
                .map(str::to_string);
            let url = args
                .get("url")
                .and_then(|value| value.as_str())
                .map(str::to_string);
            let goal = args
                .get("goal")
                .and_then(|value| value.as_str())
                .map(str::to_string);
            let status =
                crate::agent::browser_agent::tabs_tool(app_handle.clone(), op, tab_id, url, goal)
                    .await?;
            Ok(serde_json::to_string(&status)
                .map_err(|e| format!("Could not encode the browser tabs: {e}"))?)
        }
        "browser_screenshot" => {
            let tab_id = args
                .get("tab_id")
                .and_then(|value| value.as_str())
                .map(str::to_string);
            let result =
                crate::agent::browser_agent::screenshot(app_handle.clone(), tab_id).await?;
            Ok(result.to_string())
        }
        "browser_snapshot" => {
            let max_chars = get_u64(args, "max_chars").map(|v| v as usize);
            let snapshot =
                crate::agent::browser_agent::snapshot(app_handle.clone(), max_chars).await?;
            serde_json::to_string(&snapshot)
                .map_err(|e| format!("Could not encode the browser snapshot: {e}"))
        }
        "browser_click" => {
            let target = browser_target(args)?;
            let result = crate::agent::browser_agent::click(app_handle.clone(), target).await?;
            Ok(result.to_string())
        }
        "browser_type" => {
            let target = browser_target(args)?;
            let text = get_str(args, "text")?;
            let submit = args
                .get("submit")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let result = crate::agent::browser_agent::type_text(
                app_handle.clone(),
                target,
                text.to_string(),
                submit,
            )
            .await?;
            Ok(result.to_string())
        }
        "browser_press" => {
            let target = browser_optional_target(args)?;
            let key = get_str(args, "key")?;
            let submit = args
                .get("submit")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let result = crate::agent::browser_agent::press(
                app_handle.clone(),
                target,
                key.to_string(),
                submit,
            )
            .await?;
            Ok(result.to_string())
        }
        "browser_hover" => {
            let target = browser_target(args)?;
            let result = crate::agent::browser_agent::hover(app_handle.clone(), target).await?;
            Ok(result.to_string())
        }
        "browser_select" => {
            let target = browser_target(args)?;
            let value = get_str(args, "value")?;
            let result =
                crate::agent::browser_agent::select(app_handle.clone(), target, value.to_string())
                    .await?;
            Ok(result.to_string())
        }
        "browser_check" => {
            let target = browser_target(args)?;
            let checked = args
                .get("checked")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            let result =
                crate::agent::browser_agent::check(app_handle.clone(), target, checked).await?;
            Ok(result.to_string())
        }
        "browser_scroll" => {
            let target = browser_optional_target(args)?;
            let x = args.get("x").and_then(|v| v.as_i64());
            let y = args.get("y").and_then(|v| v.as_i64());
            let result =
                crate::agent::browser_agent::scroll(app_handle.clone(), target, x, y).await?;
            Ok(result.to_string())
        }
        "browser_evaluate" => {
            let script = get_str(args, "script")?;
            let result =
                crate::agent::browser_agent::evaluate(app_handle.clone(), script.to_string())
                    .await?;
            Ok(result.to_string())
        }
        "browser_find" => {
            let query = get_str(args, "query")?;
            let limit = get_u64(args, "limit").map(|v| v as usize);
            let result =
                crate::agent::browser_agent::find(app_handle.clone(), query.to_string(), limit)
                    .await?;
            Ok(result.to_string())
        }
        "browser_console" => {
            let level = args
                .get("level")
                .and_then(|v| v.as_str())
                .map(str::to_string);
            let limit = get_u64(args, "limit").map(|v| v as usize);
            let result =
                crate::agent::browser_agent::console(app_handle.clone(), level, limit).await?;
            Ok(result.to_string())
        }
        "browser_network" => {
            let limit = get_u64(args, "limit").map(|v| v as usize);
            let include_body = args
                .get("include_body")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let result =
                crate::agent::browser_agent::network(app_handle.clone(), limit, Some(include_body))
                    .await?;
            Ok(result.to_string())
        }
        "browser_wait" => {
            let selector = args
                .get("selector")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string());
            let text = args
                .get("text")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string());
            let url_contains = args
                .get("url_contains")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string());
            let timeout_ms = get_u64(args, "timeout_ms");
            let result = crate::agent::browser_agent::wait_for(
                app_handle.clone(),
                selector,
                text,
                url_contains,
                timeout_ms,
            )
            .await?;
            Ok(result.to_string())
        }
        "browser_close" => {
            crate::agent::browser_agent::close(app_handle).await?;
            Ok("Agent browser closed.".to_string())
        }
        "browser_dialog" => {
            let action = args
                .get("action")
                .and_then(|value| value.as_str())
                .unwrap_or("auto")
                .to_string();
            let prompt_text = args
                .get("prompt_text")
                .and_then(|value| value.as_str())
                .map(str::to_string);
            let result =
                crate::agent::browser_agent::dialog(app_handle.clone(), action, prompt_text)
                    .await?;
            Ok(result.to_string())
        }
        "browser_upload" => {
            let paths = args
                .get("paths")
                .and_then(|value| value.as_array())
                .ok_or_else(|| "browser_upload needs a 'paths' array of project files".to_string())?
                .iter()
                .filter_map(|value| value.as_str().map(str::to_string))
                .collect::<Vec<_>>();
            if paths.is_empty() {
                return Err("browser_upload needs at least one file path.".to_string());
            }
            let selector = args
                .get("selector")
                .and_then(|value| value.as_str())
                .map(str::to_string);
            let ref_id = args
                .get("ref")
                .and_then(|value| value.as_str())
                .map(str::to_string);
            let result = crate::agent::browser_agent::upload(
                app_handle.clone(),
                sandbox_root,
                paths,
                selector,
                ref_id,
            )
            .await?;
            Ok(result.to_string())
        }
        "browser_frames" => {
            let result = crate::agent::browser_agent::frames(app_handle.clone()).await?;
            Ok(result.to_string())
        }
        "browser_drag" => {
            let from = crate::agent::browser_agent::BrowserTarget::new(
                args.get("from_selector")
                    .and_then(|value| value.as_str())
                    .map(str::to_string),
                args.get("from_ref")
                    .and_then(|value| value.as_str())
                    .map(str::to_string),
            )?;
            let to = crate::agent::browser_agent::BrowserTarget::new(
                args.get("to_selector")
                    .and_then(|value| value.as_str())
                    .map(str::to_string),
                args.get("to_ref")
                    .and_then(|value| value.as_str())
                    .map(str::to_string),
            )?;
            let mode = args
                .get("mode")
                .and_then(|value| value.as_str())
                .map(str::to_string);
            let result =
                crate::agent::browser_agent::drag(app_handle.clone(), from, to, mode).await?;
            Ok(result.to_string())
        }
        "browser_perf" => {
            let op = args
                .get("op")
                .and_then(|value| value.as_str())
                .ok_or_else(|| "browser_perf needs an op".to_string())?;
            let duration_ms = args.get("duration_ms").and_then(|value| value.as_u64());
            let result =
                crate::agent::browser_agent::performance(app_handle.clone(), op, duration_ms)
                    .await?;
            Ok(result.to_string())
        }
        "search_web" => {
            let query = get_str(args, "query").unwrap_or("");
            let mode = get_str(args, "mode").ok().map(str::to_string);
            let max_results = args
                .get("max_results")
                .and_then(|v| v.as_u64())
                .map(|n| n as usize)
                .unwrap_or(6);
            let enrich_pages = args.get("enrich").and_then(|v| v.as_bool()).unwrap_or(true);
            let opts = crate::agent_tools::registry::web_search::SearchOptions {
                mode,
                max_results,
                enrich_pages,
            };
            let report = crate::agent_tools::registry::web_search::execute_web_search_with_options(
                query, opts,
            )
            .await?;
            Ok(
                crate::agent_tools::registry::web_search::format_search_report_for_agent(
                    query, &report,
                ),
            )
        }
        "git_status" => {
            let status = crate::git::get_file_statuses(sandbox_root);
            let mut out = String::new();
            let mut count = 0;
            for (path, state) in status {
                let label = match state {
                    crate::git::FileState::Clean => "clean",
                    crate::git::FileState::Staged => "staged",
                    crate::git::FileState::Modified => "modified",
                    crate::git::FileState::Untracked => "untracked",
                    crate::git::FileState::Conflicted => "conflicted",
                };
                out.push_str(&format!("{}: {}\n", label, path));
                count += 1;
                if count >= 40 {
                    out.push_str("...");
                    break;
                }
            }
            if out.is_empty() {
                Ok("Working tree clean.".to_string())
            } else {
                Ok(out)
            }
        }
        "git_diff" => {
            let path = args.get("path").and_then(|p| p.as_str()).unwrap_or("");
            let mut cmd = crate::git::git_command(sandbox_root);
            cmd.args(["diff", "--stat"]);
            if !path.is_empty() {
                cmd.arg("--").arg(path);
            }
            let output = cmd
                .output()
                .map_err(|e| format!("git diff failed: {}", e))?;
            let text = String::from_utf8_lossy(&output.stdout).to_string();
            let stderr = String::from_utf8_lossy(&output.stderr).to_string();
            if text.trim().is_empty() && !stderr.trim().is_empty() {
                Ok(stderr)
            } else {
                Ok(text)
            }
        }
        "run_command" => {
            let command = get_str(args, "command")?;
            let background = args
                .get("background")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let timeout =
                get_u64(args, "timeout_secs").unwrap_or(if background { 900 } else { 60 });
            let host = crate::host::TauriHost::tool_host(app_handle, sandbox_root);
            host.run_command(command, timeout, background).await
        }
        "remote" => {
            let project = active_project_root();
            crate::remote_servers::agent_tool(app_handle, sandbox_root, project.as_deref(), args)
                .await
        }
        "env" => {
            let project = active_project_root().unwrap_or_else(|| sandbox_root.to_string());
            crate::secrets_store::agent_env(app_handle, Some(&project), args).await
        }
        "cancel_background" => {
            let job_id = get_str(args, "job_id")?;
            let job = crate::background::shell::cancel(job_id)?;
            serde_json::to_string(&job).map_err(|e| e.to_string())
        }
        "component_save" => {
            let name = get_str(args, "name")?;
            let path = get_str(args, "path")?;
            let content = get_str(args, "content")?;
            let description = args.get("description").and_then(|v| v.as_str());
            let saved =
                crate::components::save_file(sandbox_root, name, path, content, description)?;
            Ok(serde_json::json!({
                "saved": true,
                "id": saved.id,
                "name": saved.name,
                "path": saved.path,
                "files": saved.file_count,
                "visible": saved.visible,
                "next": if saved.visible {
                    "Open the Components/Canvas tab in the agent window; .haru/components refreshes automatically."
                } else {
                    "Write an entry file (index.html or a .tsx/.jsx component) plus styles in .haru/components/<id>/ to preview it."
                },
            })
            .to_string())
        }
        "prototype.context"
        | "prototype.search"
        | "prototype.patch.plan"
        | "prototype.validate" => crate::prototype::execute_tool(name, sandbox_root, args).await,
        "quality.check" => {
            let scope = quality_scope_from_args(args);
            let root = sandbox_root.to_string();
            // The checkout is scanned, but the debt record belongs to the
            // project: a fresh worktree would otherwise call all existing
            // violations new. Same rule as the Review panel's baseline_dir.
            let baseline = active_project_root().filter(|project| project != &root);
            // The gate runs language validators as child processes; keep that
            // off the async worker. Code Mode already sits on a blocking
            // worker, and Tokio grows the blocking pool for the nested task.
            let report = tokio::task::spawn_blocking(move || {
                crate::quality::run_with(
                    std::path::Path::new(&root),
                    &scope,
                    crate::quality::QualityOptions {
                        update_baseline: false,
                        baseline_dir: baseline.map(std::path::PathBuf::from),
                    },
                )
            })
            .await
            .map_err(|error| format!("quality check task failed: {error}"))??;
            serde_json::to_string_pretty(&report).map_err(|error| error.to_string())
        }
        "prototype.patch.apply" => {
            let plan_id = get_str(args, "planId")?;
            let result = crate::prototype::apply_patch(sandbox_root, plan_id)?;
            // The run loop turns `modified_files` into the timeline's component
            // metadata (and the pre-edit checkpoint target). The plan id alone
            // does not name a file, so the apply result supplies it.
            *code_mode_meta = Some(CodeModeToolMeta {
                outcome: ToolOutcome::Succeeded,
                modified_files: vec![result.project_path.clone()],
            });
            serde_json::to_string_pretty(&result).map_err(|error| error.to_string())
        }
        "schedule_task" => {
            let op = args
                .get("op")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| {
                    if args.get("prompt").and_then(|v| v.as_str()).is_some() {
                        "create"
                    } else {
                        "list"
                    }
                });
            match op {
                "list" => {
                    let tasks = crate::scheduled_tasks::list_tasks(app_handle, Some(sandbox_root))?;
                    serde_json::to_string_pretty(&tasks).map_err(|e| e.to_string())
                }
                "create" => {
                    let prompt = get_str(args, "prompt")?.to_string();
                    let name = args
                        .get("name")
                        .and_then(|v| v.as_str())
                        .map(str::to_string);
                    let trigger = args
                        .get("trigger")
                        .and_then(|v| v.as_str())
                        .map(str::to_string);
                    let trigger_kind = args
                        .get("trigger_kind")
                        .and_then(|v| v.as_str())
                        .map(str::to_string);
                    let interval_minutes = get_u64(args, "interval_minutes").map(|n| n as u32);
                    let daily_time = args
                        .get("daily_time")
                        .and_then(|v| v.as_str())
                        .map(str::to_string);
                    let chat_pattern = args
                        .get("chat_pattern")
                        .and_then(|v| v.as_str())
                        .map(str::to_string);
                    let enabled = args.get("enabled").and_then(|v| v.as_bool());
                    let worktree = args.get("worktree").and_then(|v| v.as_bool());
                    let id = args.get("id").and_then(|v| v.as_str()).map(str::to_string);
                    let workflow_json = args.get("workflow").and_then(|v| {
                        if let Some(s) = v.as_str() {
                            Some(s.to_string())
                        } else if v.is_object() || v.is_array() {
                            serde_json::to_string(v).ok()
                        } else {
                            None
                        }
                    });
                    let agent = args
                        .get("agent")
                        .and_then(|v| v.as_str())
                        .map(str::to_string);
                    let bot_id = args
                        .get("bot_id")
                        .and_then(|v| v.as_str())
                        .map(str::to_string);
                    let room_id = args
                        .get("room_id")
                        .and_then(|v| v.as_str())
                        .map(str::to_string);
                    let provider = args
                        .get("provider")
                        .and_then(|v| v.as_str())
                        .map(str::to_string);
                    let model = args
                        .get("model")
                        .and_then(|v| v.as_str())
                        .map(str::to_string);
                    let created = crate::scheduled_tasks::create_automation_task(
                        app_handle,
                        crate::scheduled_tasks::UpsertScheduledTaskInput {
                            id,
                            dir: sandbox_root.to_string(),
                            name,
                            prompt,
                            trigger,
                            trigger_kind,
                            trigger_at_ms: args.get("trigger_at_ms").and_then(|v| v.as_i64()),
                            interval_minutes,
                            daily_time,
                            chat_pattern,
                            expires_at_ms: args.get("expires_at_ms").and_then(|v| v.as_i64()),
                            timeout_ms: args.get("timeout_ms").and_then(|v| v.as_i64()),
                            enabled,
                            worktree,
                            provider,
                            model,
                            workflow_json,
                            agent,
                            bot_id,
                            room_id,
                            cron_expr: args
                                .get("cron_expr")
                                .and_then(|v| v.as_str())
                                .map(str::to_string),
                            timezone: args
                                .get("timezone")
                                .and_then(|v| v.as_str())
                                .map(str::to_string),
                            missed_run_policy: args
                                .get("missed_run_policy")
                                .and_then(|v| v.as_str())
                                .map(str::to_string),
                            dry_run: args.get("dry_run").and_then(|v| v.as_bool()),
                            event_pattern: args
                                .get("event_pattern")
                                .and_then(|v| v.as_str())
                                .map(str::to_string),
                            webhook_token: args
                                .get("webhook_token")
                                .and_then(|v| v.as_str())
                                .map(str::to_string),
                        },
                    )?;
                    serde_json::to_string_pretty(&created).map_err(|e| e.to_string())
                }
                "toggle" => {
                    let id = get_str(args, "id")?;
                    let enabled = args
                        .get("enabled")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(true);
                    let updated = crate::scheduled_tasks::toggle_task(app_handle, id, enabled)?;
                    serde_json::to_string_pretty(&updated).map_err(|e| e.to_string())
                }
                "delete" => {
                    let id = get_str(args, "id")?;
                    let deleted = crate::scheduled_tasks::delete_task(app_handle, id)?;
                    Ok(serde_json::json!({ "deleted": deleted, "id": id }).to_string())
                }
                "run" => {
                    let id = get_str(args, "id")?;
                    let updated = crate::scheduled_tasks::trigger_task(app_handle, id).await?;
                    serde_json::to_string_pretty(&updated).map_err(|e| e.to_string())
                }
                "queue_planflow" => {
                    let title = args
                        .get("name")
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.trim().is_empty())
                        .or_else(|| args.get("prompt").and_then(|v| v.as_str()))
                        .ok_or("schedule_task queue_planflow needs name or prompt")?
                        .to_string();
                    let detail = args
                        .get("prompt")
                        .and_then(|v| v.as_str())
                        .unwrap_or(&title)
                        .to_string();
                    let dir = crate::scheduled_tasks::resolve_project_dir(app_handle, sandbox_root);
                    let entries = crate::planflow::planflow_queue_task(
                        app_handle.clone(),
                        dir,
                        title,
                        detail,
                        None,
                    )
                    .await?;
                    serde_json::to_string_pretty(&entries).map_err(|e| e.to_string())
                }
                other => Err(format!("Unknown schedule_task op '{}'", other)),
            }
        }
        "diagram" => {
            crate::artifacts::diagram::execute_diagram_tool(app_handle, args, sandbox_root)
        }
        "tool_search" => {
            let query = get_str(args, "query")?;
            let limit = get_u64(args, "limit")
                .map(|value| value as usize)
                .unwrap_or(8);
            let schemas = crate::swarm::llm::search_dynamic_tool_schemas(app_handle, query, limit);
            let names: Vec<String> = schemas
                .iter()
                .filter_map(|schema| {
                    schema
                        .get("name")
                        .and_then(|name| name.as_str())
                        .map(str::to_string)
                })
                .collect();
            if let Some(session) = active_tool_session() {
                crate::swarm::llm::load_deferred_tools(&session, &names);
            }
            Ok(serde_json::json!({
                "loaded": names,
                "tools": schemas,
                "note": "Loaded schemas are available from the next turn onward. Try a broader keyword (browser, web, graph, dependency, dag) if nothing matched."
            })
            .to_string())
        }
        "world_status" => {
            let viewer = active_agent_id();
            let awareness =
                crate::world::world_awareness_for_agent(sandbox_root, viewer.as_deref());
            if awareness.trim().is_empty() {
                Ok("No other sessions or pipelines are running in this project.".to_string())
            } else {
                Ok(awareness)
            }
        }
        "world_board" => {
            // `viewer` is the calling agent, and `run_tool` has no argument for
            // it: the router's executor calls this with only the tool name. It
            // is recovered from the task scope `execute_sub_agent_tool_as` sets,
            // which is why the marker can be missing — and why a missing marker
            // must not be guessed at. An agent must never be told a contested
            // file is its own.
            let viewer = active_agent_id();
            Ok(crate::world::world_board_with_router(
                &app_handle,
                sandbox_root,
                viewer.as_deref(),
            ))
        }
        "skill" => {
            // Discovery fallback: a bounded index does not advertise every
            // skill, so a query returns metadata matches from the full catalog.
            // A name still wins when both are supplied.
            let has_name = args
                .get("name")
                .and_then(|value| value.as_str())
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .is_some();
            if !has_name {
                if let Some(query) = args
                    .get("query")
                    .and_then(|value| value.as_str())
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                {
                    let matches = crate::agent::skills::loader::search_skills(sandbox_root, query);
                    return Ok(crate::agent::skills::inject::render_skill_search(
                        query, &matches,
                    ));
                }
            }
            let name = get_str(args, "name")?;
            let skill = crate::agent::skills::loader::load_skill_by_name(sandbox_root, name)
                .ok_or_else(|| {
                    format!(
                        "Skill '{}' not found. Available skills are listed in <available_skills>; pass `query` to skill to search the full catalog.",
                        name
                    )
                })?;
            let siblings = crate::agent::skills::commands::sibling_files(&skill);
            Ok(crate::agent::skills::inject::render_skill_content(
                &skill, &siblings,
            ))
        }
        "check_diagnostics" => {
            let requested_file = args
                .get("path")
                .and_then(|path| path.as_str())
                .filter(|path| !path.trim().is_empty())
                .map(|path| join_paths(sandbox_root, path));
            if let Some(path) = &requested_file {
                crate::agent_tools::check_scope(std::path::Path::new(path), sandbox_root)?;
                // The checkout can be a worktree; the install policy belongs to
                // the project the worktree came from, so it does not inherit
                // whichever project another window pushed last.
                let policy_root = active_project_root().unwrap_or_else(|| sandbox_root.to_string());
                let allow_install = crate::lsp::auto_install_allowed_for(Some(&policy_root));
                let result = crate::lsp::agent_diagnostics_blocking_with_policy(
                    app_handle,
                    sandbox_root,
                    path,
                    std::time::Duration::from_secs(10),
                    Some(allow_install),
                )?;
                let summary =
                    crate::zed_diagnostics::types::DiagnosticSummary::compute(&result.diagnostics);
                let mut lines = vec![if result.confirmed {
                    format!(
                        "Confirmed diagnostics (LSP version {}): {} errors, {} warnings, {} infos, {} hints",
                        result
                            .version
                            .map(|version| version.to_string())
                            .unwrap_or_else(|| "unknown".to_string()),
                        summary.error_count,
                        summary.warning_count,
                        summary.info_count,
                        summary.hint_count
                    )
                } else {
                    format!(
                        "Unconfirmed diagnostics ({}): {} errors, {} warnings, {} infos, {} hints. Do not treat this as a clean file.",
                        result.server_state,
                        summary.error_count,
                        summary.warning_count,
                        summary.info_count,
                        summary.hint_count
                    )
                }];
                for diagnostic in result.diagnostics.iter().take(40) {
                    let severity = match diagnostic.severity {
                        crate::zed_diagnostics::types::DiagnosticSeverity::Error => "error",
                        crate::zed_diagnostics::types::DiagnosticSeverity::Warning => "warning",
                        crate::zed_diagnostics::types::DiagnosticSeverity::Info => "info",
                        crate::zed_diagnostics::types::DiagnosticSeverity::Hint => "hint",
                    };
                    lines.push(format!(
                        "{}:{}:{} {}{}: {}",
                        diagnostic.file_path,
                        diagnostic.line + 1,
                        diagnostic.character + 1,
                        severity,
                        diagnostic
                            .code
                            .as_ref()
                            .map(|code| format!(" ({code})"))
                            .unwrap_or_default(),
                        diagnostic.message
                    ));
                }
                return Ok(lines.join("\n"));
            }

            let store = app_handle
                .try_state::<crate::zed_diagnostics::tauri_adapter::DiagnosticStore>()
                .ok_or("Diagnostics store unavailable")?;
            let all: Vec<crate::zed_diagnostics::types::Diagnostic> = store
                .get_all()
                .into_iter()
                .filter(|d| crate::lsp::path_in_checkout(sandbox_root, &d.file_path))
                .collect();
            if all.is_empty() {
                Ok("No cached diagnostics for this checkout. Pass a file path to confirm one with its language server.".to_string())
            } else {
                let summary = crate::zed_diagnostics::types::DiagnosticSummary::compute(&all);
                let mut lines = vec![format!(
                    "Cached diagnostics (freshness unconfirmed): {} errors, {} warnings, {} infos, {} hints",
                    summary.error_count,
                    summary.warning_count,
                    summary.info_count,
                    summary.hint_count
                )];
                for d in all.iter().take(40) {
                    let sev = match d.severity {
                        crate::zed_diagnostics::types::DiagnosticSeverity::Error => "error",
                        crate::zed_diagnostics::types::DiagnosticSeverity::Warning => "warning",
                        crate::zed_diagnostics::types::DiagnosticSeverity::Info => "info",
                        crate::zed_diagnostics::types::DiagnosticSeverity::Hint => "hint",
                    };
                    lines.push(format!(
                        "{}:{}:{} {}{}: {}",
                        d.file_path,
                        d.line + 1,
                        d.character + 1,
                        sev,
                        d.code
                            .as_ref()
                            .map(|c| format!(" ({c})"))
                            .unwrap_or_default(),
                        d.message
                    ));
                }
                if all.len() > 40 {
                    lines.push(format!("... and {} more", all.len() - 40));
                }
                Ok(lines.join("\n"))
            }
        }
        "lsp_definition" | "lsp_references" | "lsp_hover" | "lsp_document_symbols" => {
            let raw_path = get_str(args, "path")?;
            let path = join_paths(sandbox_root, raw_path);
            crate::agent_tools::check_scope(std::path::Path::new(&path), sandbox_root)?;
            let method = match name {
                "lsp_definition" => "textDocument/definition",
                "lsp_references" => "textDocument/references",
                "lsp_hover" => "textDocument/hover",
                _ => "textDocument/documentSymbol",
            };
            let line = args
                .get("line")
                .and_then(|value| value.as_u64())
                .map(|v| v as u32);
            let character = args
                .get("character")
                .and_then(|value| value.as_u64())
                .map(|v| v as u32);
            if method != "textDocument/documentSymbol" && line.is_none() {
                return Err(format!("{name} needs a 1-based line"));
            }
            // Resolve the policy from the project, not the checkout, so a
            // worktree inherits its parent project's setting.
            let policy_root = active_project_root().unwrap_or_else(|| sandbox_root.to_string());
            let allow_install = crate::lsp::auto_install_allowed_for(Some(&policy_root));
            crate::lsp::agent_navigation_blocking_with_policy(
                app_handle,
                sandbox_root,
                &path,
                method,
                line,
                character,
                std::time::Duration::from_secs(20),
                Some(allow_install),
            )
        }
        "mcp_configure" => {
            let server = get_str(args, "name")?.to_owned();
            let url = get_str(args, "url")?.to_owned();
            let auth_env = args
                .get("auth_env")
                .and_then(|value| value.as_str())
                .map(str::to_owned);
            let app = app_handle.clone();
            tokio::task::spawn_blocking(move || {
                let manager = app
                    .try_state::<parking_lot::Mutex<crate::mcp::McpManager>>()
                    .ok_or("MCP manager unavailable")?;
                let count = manager
                    .lock()
                    .add_agent_http(&server, &url, auth_env.as_deref())
                    .map_err(|e| e.to_string())?;
                Ok(
                    serde_json::json!({ "server": server, "connected": true, "tool_count": count })
                        .to_string(),
                )
            })
            .await
            .map_err(|error| error.to_string())?
        }
        _ if name.starts_with("mcp__") => {
            let rest = name.trim_start_matches("mcp__");
            let Some((server, tool)) = rest.split_once("__") else {
                return Err(format!("Malformed MCP tool name: {}", name));
            };
            let mgr = app_handle
                .try_state::<parking_lot::Mutex<crate::mcp::McpManager>>()
                .ok_or("MCP manager unavailable")?;
            let client = {
                let guard = mgr.lock();
                let clients = guard.clients.lock();
                clients.get(server).cloned()
            };
            let client =
                client.ok_or_else(|| format!("MCP server '{server}' is not connected."))?;
            let tool = tool.to_owned();
            let arguments = args.clone();
            let result = tokio::task::spawn_blocking(move || client.call_tool(&tool, arguments))
                .await
                .map_err(|error| error.to_string())?
                .map_err(|e| e.to_string())?;
            let text = serde_json::to_string_pretty(&result).unwrap_or_else(|_| result.to_string());
            Ok(text)
        }
        // An unrecognised tool name is a model error — a typo, or a hallucinated
        // tool. Reporting success here taught the agent that the call happened
        // when nothing did, which is worse than an explicit failure: it would
        // then reason about a result that never existed.
        _ => Err(format!(
            "Unknown tool '{}'. Check the tool name against the available tools.",
            name
        )),
    }
}

async fn run_captured_command(
    sandbox_root: &str,
    command: &str,
    timeout_secs: u64,
    envs: Vec<(String, String)>,
) -> Result<String, String> {
    let (risk, reason) = crate::db::chat::classify_agent_command_in_sandbox(command, sandbox_root);
    if matches!(risk, crate::db::chat::CommandRisk::Blocked) {
        return Err(format!("Pilot blocked this command: {}", reason));
    }

    let dir = sandbox_root.to_string();
    let cmd = command.to_string();
    let session = active_tool_session();
    tokio::task::spawn_blocking(move || -> Result<String, String> {
        // Track every foreground command through the same shell-job transport
        // as background commands. That gives it a log file, a reaper and one
        // kill path; the caller still waits for the inline result, so the job
        // starts "quiet" and only notifies the owner if it is promoted.
        let job = crate::background::shell::start_quiet(
            &dir,
            &cmd,
            Some(timeout_secs),
            // The router's permission gate already ran before this tool call.
            true,
            envs,
            session.clone(),
        )?;
        let job_id = job.job_id.clone();
        let started = std::time::Instant::now();

        loop {
            // Abort propagation: when the owning harness session is aborted,
            // kill the whole process tree (Windows: taskkill /T /F) instead of
            // letting the command run to completion untracked. Checked before
            // steer so an explicit stop wins over a racing follow-up message.
            if tool_session_aborted(session.as_deref()) {
                let _ = crate::background::shell::cancel(&job_id);
                return Err(format!("Command aborted by user: {}", cmd));
            }

            // A steer means the user has a new instruction. Stop waiting for
            // the shell instead of holding the turn hostage: leave it running
            // as a real background job and let the run loop drain the steer.
            if tool_session_has_steer(session.as_deref()) {
                let _ = crate::background::shell::promote(&job_id);
                return Ok(format!(
                    "Command moved to the background because a new user instruction arrived.\n\
                     Job: {job_id}\nPID: {pid}\nLog: {log}\n\
                     The shell is still running. Its completion will be delivered as a system notice. \
                     Read the log with view_file if you need output before then. \
                     Handle the new instruction now; do not wait for this command.",
                    job_id = job_id,
                    pid = job.pid,
                    log = job.log_path,
                ));
            }

            let Some(current) = crate::background::shell::status(&job_id) else {
                return Err(format!("Command job disappeared before it finished: {}", job_id));
            };
            if !current.status.is_running() {
                let output = command_log_body(&current.log_path);
                return match current.status {
                    crate::background::shell::ShellJobStatus::Completed
                    | crate::background::shell::ShellJobStatus::Failed => {
                        let code = current.exit_code.map(|code| code.to_string()).unwrap_or_else(|| "unknown".into());
                        Ok(format!("{output}\nCommand exited with code {code}."))
                    }
                    crate::background::shell::ShellJobStatus::TimedOut => Err(format!(
                        "Command timed out after {}s: {}",
                        timeout_secs, cmd
                    )),
                    crate::background::shell::ShellJobStatus::Cancelled => {
                        Err(format!("Command aborted by user: {}", cmd))
                    }
                    crate::background::shell::ShellJobStatus::Running => unreachable!(),
                };
            }
            if started.elapsed().as_secs() > timeout_secs {
                let _ = crate::background::shell::cancel(&job_id);
                return Err(format!(
                    "Command timed out after {}s: {}",
                    timeout_secs, cmd
                ));
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    })
    .await
    .map_err(|e| format!("Command worker panicked: {}", e))?
}

/// The stdout/stderr body of a tracked command's log, without the header the
/// shell transport writes for humans. Completion wording is added by the
/// caller, so the tool result stays the same shape it had before commands were
/// tracked.
fn command_log_body(log_path: &str) -> String {
    let text = read_log_tail(std::path::Path::new(log_path), 60_000);
    let mut body = String::new();
    for line in text.lines() {
        if line.starts_with("# HARU background job")
            || line.starts_with("# command:")
            || line.starts_with("# timeout:")
        {
            continue;
        }
        body.push_str(line);
        body.push('\n');
    }
    body.trim_end().to_string()
}

/// Start a command, return immediately with its PID and log path, and leave it
/// running. The agent can tail the log with `read_file` and stop the tree with
/// `taskkill /PID <pid> /T /F` (Windows) or `kill <pid>` (POSIX).
async fn spawn_background_command(
    sandbox_root: &str,
    command: &str,
    timeout_secs: u64,
    envs: Vec<(String, String)>,
) -> Result<String, String> {
    // The router's permission gate runs before this function, so a Confirm
    // command that reaches here was approved by the user. The shell transport
    // records that label and still refuses Blocked commands.
    let session_id = active_tool_session();
    let job = crate::background::shell::start(
        sandbox_root,
        command,
        Some(timeout_secs),
        true,
        envs,
        session_id,
    )?;
    Ok(serde_json::json!({
        "background": true,
        "job_id": job.job_id,
        "pid": job.pid,
        "log": job.log_path,
        "timeout_secs": job.timeout_secs,
        "approval": job.approval,
        "status": "running",
        "note": "Background job started. Continue independent work. HARU delivers a system notice on completion. Read the log only when you need its contents. Cancel with cancel_background and the job_id."
    })
    .to_string())
}
/// The last `max_chars` characters of a log, without reading an unbounded file
/// into a prompt.
pub(crate) fn read_log_tail(path: &std::path::Path, max_chars: usize) -> String {
    use std::io::{Read, Seek, SeekFrom};

    let mut file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(_) => return String::new(),
    };
    let limit = max_chars.saturating_mul(4) as u64;
    let length = match file.metadata() {
        Ok(metadata) => metadata.len(),
        Err(_) => return String::new(),
    };
    if file
        .seek(SeekFrom::Start(length.saturating_sub(limit)))
        .is_err()
    {
        return String::new();
    }
    let mut bytes = Vec::new();
    if file.take(limit).read_to_end(&mut bytes).is_err() {
        return String::new();
    }
    let text = String::from_utf8_lossy(&bytes);
    let chars: Vec<char> = text.chars().collect();
    let start = chars.len().saturating_sub(max_chars);
    chars[start..].iter().collect()
}

/// The result data for a finished background command. Pure so the wording
/// (which is the whole contract: outcome, command, log tail, what to do next)
/// is testable without spawning a process.
pub(crate) fn background_done_message(
    command: &str,
    pid: u32,
    exit_code: Option<i32>,
    log_tail: &str,
    outcome: &str,
) -> String {
    let result = match exit_code {
        Some(0) => "succeeded (exit 0)".to_string(),
        Some(code) => format!("failed (exit {code})"),
        None => format!("finished ({outcome})"),
    };
    let tail = if log_tail.trim().is_empty() {
        "(the log is empty)"
    } else {
        log_tail.trim()
    };
    format!(
        "Background command {result}: `{command}` (pid {pid}).\n\
         Log tail:\n{tail}\n\n\
         Continue the task if this changes it; otherwise acknowledge briefly. \
         Read the full log with view_file if you need more than the tail."
    )
}

tokio::task_local! {
    static ACTIVE_TOOL_SESSION: String;
}

pub(crate) async fn with_active_tool_session<T>(
    id: &str,
    future: impl std::future::Future<Output = T>,
) -> T {
    ACTIVE_TOOL_SESSION.scope(id.to_string(), future).await
}

pub(crate) fn active_tool_session() -> Option<String> {
    ACTIVE_TOOL_SESSION.try_with(Clone::clone).ok()
}

tokio::task_local! {
    /// Which agent is running the tool call being executed.
    ///
    /// A task local rather than a global because two sub-agents run
    /// concurrently in one process: a global would let agent B's `world_board`
    /// answer as agent A, and the one thing the board must never do is tell an
    /// agent that a contested file is its own. A task local is per-task by
    /// construction, which is exactly the scope that has to be right.
    ///
    /// `try_with`, not `with`: a tool executed outside any scope — a background
    /// job, a task spawned across a blocking bridge — must degrade to "no viewer"
    /// rather than panic.
    static ACTIVE_AGENT_ID: String;
}

// The project root for the tool call being executed.
//
// A worktree run's `sandbox_root` is the checkout, but memory, notes and the
// Vanta world belong to the project. A task local carries the distinction so a
// concurrent run in another checkout cannot read or write the wrong project's
// store.
tokio::task_local! {
    static ACTIVE_PROJECT_ROOT: String;
}

/// Run `future` with `root` recorded as the project root for tools that need it.
pub async fn with_active_project_root<T>(
    root: &str,
    future: impl std::future::Future<Output = T>,
) -> T {
    ACTIVE_PROJECT_ROOT.scope(root.to_string(), future).await
}

/// The project root for the current tool call, when one was recorded.
pub(crate) fn active_project_root() -> Option<String> {
    ACTIVE_PROJECT_ROOT.try_with(|root| root.clone()).ok()
}

/// Run `future` with `agent_id` recorded as the caller, for tools that need it.
pub async fn with_active_agent<T>(
    agent_id: &str,
    future: impl std::future::Future<Output = T>,
) -> T {
    ACTIVE_AGENT_ID.scope(agent_id.to_string(), future).await
}

/// The calling agent's world id, when the call happened inside a scope.
pub fn active_agent_id() -> Option<String> {
    ACTIVE_AGENT_ID.try_with(|id| id.clone()).ok()
}

/// True when the owning harness session has been aborted mid-command.
fn tool_session_aborted(session: Option<&str>) -> bool {
    if let Some(sid) = session {
        crate::agent::harness::SESSIONS
            .lock()
            .get(sid)
            .map(|s| s.abort)
            .unwrap_or(false)
    } else {
        false
    }
}

/// True while the owning harness session has a steer message waiting. A
/// foreground command polls this so a new instruction can interrupt the wait
/// (the command is promoted to a background job) instead of being stuck behind
/// it until the command's own timeout.
fn tool_session_has_steer(session: Option<&str>) -> bool {
    if let Some(sid) = session {
        crate::agent::harness::SESSIONS
            .lock()
            .get(sid)
            .map(|s| !s.steer_queue.is_empty())
            .unwrap_or(false)
    } else {
        false
    }
}

/// Public wrapper around `run_captured_command` for external callers
/// (background jobs, daemon API). The private fn stays intact.
///
/// These callers are user-initiated (a job the user queued, a plan step the
/// user approved) and some of them run on a blocking bridge, where awaiting a
/// UI approval would deadlock. They therefore get the hardened classifier —
/// `Blocked` (including the new deny-by-default set) still refuses to run —
/// but no interactive prompt; model-driven commands go through
/// `execute_sub_agent_tool_as`, which routes via the router and does prompt.
pub async fn run_command_captured(
    sandbox_root: &str,
    command: &str,
    timeout_secs: u64,
) -> Result<String, String> {
    run_captured_command(sandbox_root, command, timeout_secs, Vec::new()).await
}

const DELEGATE_SYSTEM_PROMPT: &str =
    "You are Aleph sub-agent working in a codebase sandbox. Complete the delegated task autonomously.\n\
     ## Rules\n\
     - Use the available tools to inspect files and make changes. Call at most 2 tools per turn.\n\
     - Call world_board before you edit a file you did not create. If a sibling agent holds it, that write will be REFUSED: do the unblocked work and report the conflict instead.\n\
     - Never repeat a tool call with the same arguments. Make progress every turn: gather NEW information, modify a file, or finish.\n\
     - If the task asks for something that does not exist or cannot be done, stop and explain why.\n\
     - When the task is complete, finish with a concise summary of what you changed and why.\n\
     ## Anti-loop\n\
     - Re-reading the same file or re-running the same command is a loop. Stop and think instead.\n\
     - If you have enough information, finish - do not keep calling tools.";

/// Run a sub-agent tool across a blocking boundary so the tool executor's
/// future type never embeds the tool loop's future type (async recursion
/// between `run_tool` ? `execute_delegate` ? `execute_sub_agent_tool_as` would
/// otherwise form an opaque-type cycle).
///
/// `agent_id` is the delegate's own world id and crosses the blocking boundary
/// explicitly: a task local would not survive into the worker, and the delegate
/// would then claim files as nobody.
async fn execute_tool_erased(
    app_handle: AppHandle,
    sandbox_root: String,
    agent_id: String,
    name: String,
    args: serde_json::Value,
) -> ToolOutput {
    let fallback_name = name.clone();
    tokio::task::spawn_blocking(move || {
        tokio::runtime::Handle::current().block_on(execute_sub_agent_tool_as(
            &app_handle,
            &sandbox_root,
            &agent_id,
            &name,
            &args,
        ))
    })
    .await
    .unwrap_or_else(|_| ToolOutput {
        name: fallback_name,
        output: "Tool error: tool worker panicked.".to_string(),
        modified_file: None,
        modified_files: Vec::new(),
        outcome: ToolOutcome::Failed,
        full_output_path: None,
    })
}

/// Execute one inner Code Mode call through the tool router.
///
/// The outer `code_mode` call was already authorized by the host gate, so this
/// uses [`crate::router::bridge::dispatch_tool_preauthorized`] - the same entry
/// the run loop uses after its gate. The router enforces schema, capabilities,
/// sandbox scope, hard blocks and, the reason this exists, the same write
/// claims a direct call takes. It does not decide authorization again, so no
/// second approval prompt is possible.
///
/// It crosses the same blocking boundary for the same reason as
/// [`execute_tool_erased`]: `run_tool` -> Code Mode -> callback -> dispatch ->
/// `run_tool` is an async recursion, and the erased worker keeps the outer
/// future `Send`. `spawn_blocking` does not inherit task locals, so the
/// caller's agent/session/project context is re-established on the worker.
///
/// It deliberately returns the raw tool string instead of the router's
/// `ToolOutput`. `bound()` slices arbitrary text at a byte offset - correct for
/// logs, destructive for JSON. The Code Mode caller applies
/// [`crate::agent_tools::code_mode::tool_result_value`] instead, which bounds
/// listings by entry and plain text by bytes.
async fn execute_code_mode_tool_routed(
    app_handle: AppHandle,
    sandbox_root: String,
    name: String,
    args: serde_json::Value,
) -> Result<String, String> {
    // The outer code_mode dispatch runs inside these scopes; spawn_blocking
    // does not carry them, so capture them before crossing the boundary.
    let agent_id = active_agent_id()
        .or_else(active_tool_session)
        .unwrap_or_else(|| "code_mode".to_string());
    let session_id = active_tool_session();
    let dispatch_session = session_id.clone();
    let project_root = active_project_root().unwrap_or_else(|| sandbox_root.clone());
    let fallback_name = name.clone();

    tokio::task::spawn_blocking(move || {
        tokio::runtime::Handle::current().block_on(async move {
            let routed = with_code_mode_context(
                &agent_id,
                session_id.as_deref(),
                &project_root,
                crate::router::bridge::dispatch_tool_preauthorized(
                    &app_handle,
                    &agent_id,
                    dispatch_session,
                    &name,
                    args,
                    &sandbox_root,
                ),
            )
            .await;
            dispatch_result_text(routed)
        })
    })
    .await
    .map_err(|_| format!("code mode tool worker panicked for '{fallback_name}'"))?
}

/// Re-establish the caller's task-local context on a blocking worker.
async fn with_code_mode_context<T>(
    agent_id: &str,
    session_id: Option<&str>,
    project_root: &str,
    future: impl std::future::Future<Output = T>,
) -> T {
    match session_id {
        Some(session_id) => {
            with_active_tool_session(
                session_id,
                with_active_project_root(project_root, with_active_agent(agent_id, future)),
            )
            .await
        }
        None => with_active_project_root(project_root, with_active_agent(agent_id, future)).await,
    }
}

/// The text half of a routed outcome, in the shape the Code Mode caller bounds.
fn dispatch_result_text(outcome: crate::router::DispatchOutcome) -> Result<String, String> {
    match outcome {
        crate::router::DispatchOutcome::Completed { result, .. } => {
            // The router's normalizer wraps the executor's value once as
            // `{ok, output, truncated, original_chars}`. Inner tools return
            // text, so unwrap the envelope instead of handing the script JSON
            // it did not ask for.
            let payload = result.get("output").cloned();
            let payload = match payload {
                Some(value) => value,
                None => result,
            };
            match payload {
                serde_json::Value::String(text) => Ok(text),
                other => Ok(other.to_string()),
            }
        }
        crate::router::DispatchOutcome::Denied { reason } => Err(format!("Tool error: {reason}")),
        crate::router::DispatchOutcome::NeedsApproval { reason, .. } => Err(format!(
            "Tool error: the router requires an approval the host gate did not raise: {reason}"
        )),
        crate::router::DispatchOutcome::Failed { error } => Err(format!("Tool error: {error}")),
    }
}

struct ExactEditResult {
    new_content: String,
    summary: String,
}

/// Replace `old_text` with `new_text` safely using CRLF/LF transparent matching,
/// preserving the file's line ending style and guarding against 0 or ambiguous hits.
fn apply_exact_text_edit(
    full_path: &str,
    old_text: &str,
    new_text: &str,
    replace_all: bool,
) -> Result<ExactEditResult, String> {
    if old_text.is_empty() {
        return Err("edit_file requires non-empty old_text.".to_string());
    }
    let raw = std::fs::read_to_string(full_path)
        .map_err(|e| format!("Cannot read '{}': {}", full_path, e))?;
    let uses_crlf = raw.contains("\r\n");
    let norm = raw.replace("\r\n", "\n");
    let old_norm = old_text.replace("\r\n", "\n");
    let new_norm = new_text.replace("\r\n", "\n");

    let count = norm.matches(&old_norm).count();
    if count == 0 {
        let total_lines = norm.lines().count();
        return Err(format!(
            "edit_file: old_text not found in '{}' ({} lines). Read the current region first and verify exact indentation.",
            full_path, total_lines
        ));
    }
    if count > 1 && !replace_all {
        return Err(format!(
            "edit_file matched {} locations in '{}'. Include more surrounding context in old_text or set replace_all:true.",
            count, full_path
        ));
    }
    let replaced = if replace_all {
        norm.replace(&old_norm, &new_norm)
    } else {
        norm.replacen(&old_norm, &new_norm, 1)
    };
    let final_text = if uses_crlf {
        replaced.replace('\n', "\r\n")
    } else {
        replaced
    };
    Ok(ExactEditResult {
        new_content: final_text,
        summary: format!(
            "Edited '{}' ({} occurrence{} replaced).",
            full_path,
            count,
            if count == 1 { "" } else { "s" }
        ),
    })
}

fn confidence_score(c: &crate::patch::PatchConfidence) -> f64 {
    match c {
        crate::patch::PatchConfidence::ExactMatch => 1.0,
        crate::patch::PatchConfidence::StrongMatch => 0.8,
        crate::patch::PatchConfidence::FuzzyMatch => 0.6,
        crate::patch::PatchConfidence::Unsafe => 0.0,
    }
}

fn resolve_llm_endpoint() -> (String, Option<String>, String) {
    resolve_llm_endpoint_for(None, None)
}

/// Resolve an endpoint with an explicit provider/model. Delegated workers call
/// this with their parent session's pair so they use the same credential the
/// parent is actually running on, rather than the app's legacy default provider
/// (which produced HTTP 401s when the two differed).
fn resolve_llm_endpoint_for(
    provider: Option<&str>,
    model: Option<&str>,
) -> (String, Option<String>, String) {
    let resolved = crate::provider_store::resolve_turn(provider, None, None, model);
    (resolved.url, resolved.api_key, resolved.model)
}

/// The tool result string for one delegate outcome.
fn format_delegate_result(summary: &str, turns: u32, files: &[String]) -> String {
    let mut result = format!(
        "Sub-agent result: {} ({} turns, files: {})",
        if summary.trim().is_empty() {
            "completed"
        } else {
            summary.trim()
        },
        turns,
        if files.is_empty() {
            "none".to_string()
        } else {
            files.join(", ")
        }
    );
    if result.chars().count() > 4000 {
        result = result.chars().take(4000).collect();
    }
    result
}

/// One provider request the delegate kernel loop issues.
struct DelegateRequest {
    prompt: String,
    history: Vec<serde_json::Value>,
    tools: Option<Vec<serde_json::Value>>,
}

type DelegateFuture<'a, T> = std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send + 'a>>;

/// The effects the delegate kernel loop drives.
///
/// The kernel owns state, ordering, budget and permission decisions; this
/// boundary only performs the work it authorizes: one provider call, one tool
/// call through the shared executor, and the progress/claim side effects.
/// Tests script it, which is how the loop's abort, budget and permission
/// behaviour is verified without a provider or an app handle.
trait DelegateDriver {
    fn call_model(
        &mut self,
        request: DelegateRequest,
    ) -> DelegateFuture<'_, Result<crate::swarm::llm::TurnResult, String>>;

    fn run_tool<'a>(
        &'a mut self,
        name: &'a str,
        arguments: &'a serde_json::Value,
    ) -> DelegateFuture<'a, ToolOutput>;

    fn progress(&mut self, _event: serde_json::Value) {}

    fn claim_files(&mut self, _files: &[String]) {}
}

/// What one delegate run ended with. `summary`, `turns` and `files` shape the
/// tool result; the flags settle the world lifecycle and the error path.
#[derive(Debug, Default)]
struct DelegateOutcome {
    summary: String,
    turns: u32,
    files: Vec<String>,
    stopped: bool,
    error: Option<String>,
}

/// Record a kernel terminal outcome in the delegate result.
fn settle_outcome(outcome: &mut DelegateOutcome, terminal: TerminalOutcome, fallback: &str) {
    match terminal {
        TerminalOutcome::Stopped { .. } => outcome.stopped = true,
        TerminalOutcome::Completed => {}
        TerminalOutcome::Failed(message) | TerminalOutcome::Exhausted(message) => {
            outcome.error = Some(if message.trim().is_empty() {
                fallback.to_string()
            } else {
                message
            });
        }
    }
}

/// Pair one call the kernel refused or cancelled with its not-run result.
fn push_not_run(
    history: &mut Vec<serde_json::Value>,
    call: &crate::swarm::llm::ToolCallPayload,
    reason: SettleReason,
) {
    let message = match reason {
        SettleReason::Denied => format!(
            "Tool {} result: {} is not available inside a delegated sub-agent.",
            call.name, call.name
        ),
        SettleReason::Cancelled => {
            format!("Tool {} result: cancelled before execution.", call.name)
        }
    };
    history.push(serde_json::json!({ "role": "user", "content": message }));
}

/// The kernel-driven delegate loop.
///
/// Every control decision (abort precedence, turn budget, provider retry,
/// permission narrowing, tool ordering) comes from the child kernel; this
/// function only performs the actions it returns and feeds the results back.
/// Tool execution stays in the shared executor behind
/// [`DelegateDriver::run_tool`].
async fn run_delegate_loop<D: DelegateDriver>(
    mut kernel: KernelEngine,
    driver: &mut D,
    initial_prompt: String,
    schemas: &[serde_json::Value],
    parent_session: &str,
    task: &str,
    mut aborted: impl FnMut() -> bool,
) -> DelegateOutcome {
    let mut history: Vec<serde_json::Value> = Vec::new();
    let mut outcome = DelegateOutcome::default();

    loop {
        let turn_start = TurnStart::observe(aborted(), false, 0, u64::MAX, false, outcome.turns, 0);
        match kernel.begin_turn(turn_start).action {
            TurnAction::Stop { .. } => {
                outcome.stopped = true;
                break;
            }
            // The delegate keeps its historical hard cap: the kernel's grace
            // classification is the "at the cap" edge, and this loop has no
            // tools-disabled report turn to spend. The result keeps the same
            // shape the old `turns >= max_turns` break produced.
            TurnAction::BudgetGrace { .. } | TurnAction::BudgetExhausted { .. } => {
                outcome.summary =
                    format!("Exceeded max turns ({})", kernel.max_turns().unwrap_or(0));
                break;
            }
            _ => {}
        }
        kernel.begin_provider_turn();
        driver.progress(serde_json::json!({
            "type": "subagent_progress",
            "step": "thinking",
            "turn": outcome.turns + 1,
            "task": task.chars().take(180).collect::<String>(),
        }));

        let prompt = history
            .iter()
            .rev()
            .find_map(|message| {
                let is_user = message.get("role").and_then(|role| role.as_str()) == Some("user");
                let content = message
                    .get("content")
                    .and_then(|content| content.as_str())
                    .unwrap_or("");
                (is_user && !content.starts_with("Tool ")).then(|| content.to_string())
            })
            .unwrap_or_else(|| initial_prompt.clone());

        kernel.begin_provider_request(RetryPolicy::from_schedule(RetrySchedule::default()));
        let turn = loop {
            let request = DelegateRequest {
                prompt: prompt.clone(),
                history: history.clone(),
                tools: if kernel.tools_disabled() {
                    None
                } else {
                    Some(schemas.to_vec())
                },
            };
            match driver.call_model(request).await {
                Ok(turn) => break Some(turn),
                Err(error) => {
                    let aborted_now = aborted();
                    let decision =
                        kernel.observe(Observation::ProviderError(ProviderErrorObservation {
                            aborted: aborted_now,
                            retryable: crate::swarm::llm::is_retryable_error(&error)
                                && !aborted_now,
                            context_overflow: false,
                            message: error.clone(),
                            retry_after: None,
                        }));
                    match decision.action {
                        TurnAction::Stop { .. } => {
                            outcome.stopped = true;
                            break None;
                        }
                        TurnAction::BackoffProvider { wait_secs, .. } => {
                            tokio::time::sleep(std::time::Duration::from_secs(wait_secs)).await;
                        }
                        TurnAction::RetryProvider | TurnAction::RecoverOverflow => {}
                        TurnAction::Settle(terminal) => {
                            settle_outcome(&mut outcome, terminal, &error);
                            break None;
                        }
                        _ => {
                            outcome.error = Some(error);
                            break None;
                        }
                    }
                }
            }
        };
        let Some(turn) = turn else { break };
        outcome.turns = outcome.turns.saturating_add(1);

        let blank = turn.tool_calls.is_empty()
            && turn.explanation.trim().is_empty()
            && turn.summary.as_deref().unwrap_or("").trim().is_empty();
        let decision = kernel.observe(Observation::ProviderTurn(ProviderTurnObservation {
            aborted: aborted(),
            done: turn.done,
            tool_calls: turn.tool_calls.len(),
            empty: blank,
            truncated: turn.truncated,
            blocked: false,
        }));
        match decision.action {
            TurnAction::Stop { .. } => {
                outcome.stopped = true;
                break;
            }
            TurnAction::Settle(terminal) => {
                settle_outcome(&mut outcome, terminal, "");
                break;
            }
            // A blank turn is retried by the kernel's bounded counter.
            TurnAction::RetryProvider => continue,
            _ => {}
        }
        if turn.done || turn.tool_calls.is_empty() {
            outcome.summary = turn.explanation;
            break;
        }

        history.push(serde_json::json!({
            "role": "assistant",
            "content": serde_json::to_string(&turn.tool_calls).unwrap_or_default(),
        }));
        let specs: Vec<ToolCallSpec> = turn
            .tool_calls
            .iter()
            .enumerate()
            .map(|(index, call)| ToolCallSpec::classify(index, &call.name, &call.arguments))
            .collect();
        let mut ran = 0usize;
        let mut action = kernel.begin_tool_batch(specs);
        loop {
            match action {
                ToolBatchAction::Run(step) => {
                    let call = &turn.tool_calls[step.index];
                    if aborted() {
                        // Cancellation settles every remaining call exactly
                        // once; this one has not run yet.
                        for index in kernel.cancel_tool_batch() {
                            push_not_run(
                                &mut history,
                                &turn.tool_calls[index],
                                SettleReason::Cancelled,
                            );
                        }
                        outcome.stopped = true;
                        break;
                    }
                    driver.progress(serde_json::json!({
                        "type": "subagent_progress",
                        "step": "tool",
                        "parent_session_id": parent_session,
                        "tool": call.name,
                        "turn": outcome.turns,
                        "task": task.chars().take(180).collect::<String>(),
                    }));
                    let output = driver.run_tool(&call.name, &call.arguments).await;
                    ran += 1;
                    let mut changed_paths = output.modified_files.clone();
                    if let Some(path) = &output.modified_file {
                        if !changed_paths.contains(path) {
                            changed_paths.push(path.clone());
                        }
                    }
                    let mut fresh: Vec<String> = Vec::new();
                    for path in changed_paths {
                        if !outcome.files.contains(&path) {
                            outcome.files.push(path.clone());
                            fresh.push(path);
                        }
                    }
                    if !fresh.is_empty() {
                        // Claim the files this delegate just wrote. The
                        // router's per-write claim is gone the moment the call
                        // returned, so without this the world would show the
                        // delegate as writing a file nobody holds.
                        driver.claim_files(&fresh);
                    }
                    history.push(serde_json::json!({
                        "role": "user",
                        "content": format!("Tool {} result:\n{}", call.name, output.output),
                    }));
                    kernel.settle_tool(step.index);
                    action = kernel.next_tool_action();
                }
                ToolBatchAction::SettleNotRun { indices, reason } => {
                    for index in indices {
                        push_not_run(&mut history, &turn.tool_calls[index], reason);
                    }
                    action = kernel.next_tool_action();
                }
                ToolBatchAction::AwaitApproval { index } => {
                    // The delegate has no interactive approval of its own; the
                    // shared executor still gates the real call.
                    kernel.tool_approval_resolved(index, true);
                    action = kernel.next_tool_action();
                }
                ToolBatchAction::Done => break,
            }
        }
        if outcome.stopped {
            break;
        }
        kernel.finish_tool_batch(ran);
    }

    if outcome.stopped && outcome.summary.trim().is_empty() {
        outcome.summary = "cancelled".to_string();
    }
    outcome
}

/// The production driver: the provider turn, the shared tool executor, and
/// the delegate's progress/claim events.
struct HaruDelegateDriver {
    app_handle: AppHandle,
    sandbox_root: String,
    agent_id: String,
    parent_session: String,
    endpoint_url: String,
    api_key: Option<String>,
    model: String,
    provider: Option<String>,
    system_prompt: String,
}

impl DelegateDriver for HaruDelegateDriver {
    fn call_model(
        &mut self,
        request: DelegateRequest,
    ) -> DelegateFuture<'_, Result<crate::swarm::llm::TurnResult, String>> {
        Box::pin(async move {
            crate::swarm::llm::haru_turn_call(crate::swarm::llm::TurnCallArgs {
                endpoint_url: self.endpoint_url.clone(),
                api_key: self.api_key.clone(),
                model: self.model.clone(),
                prompt: request.prompt,
                system_prompt: self.system_prompt.clone(),
                history: request.history,
                max_tokens: None,
                temperature: None,
                thinking: None,
                provider: self.provider.clone(),
                tools: request.tools,
                stream_hooks: None,
                session_id: Some(self.parent_session.clone()),
                images: Vec::new(),
            })
            .await
        })
    }

    fn run_tool<'a>(
        &'a mut self,
        name: &'a str,
        arguments: &'a serde_json::Value,
    ) -> DelegateFuture<'a, ToolOutput> {
        let app_handle = self.app_handle.clone();
        let sandbox_root = self.sandbox_root.clone();
        let agent_id = self.agent_id.clone();
        let name = name.to_string();
        let arguments = arguments.clone();
        Box::pin(async move {
            execute_tool_erased(app_handle, sandbox_root, agent_id, name, arguments).await
        })
    }

    fn progress(&mut self, mut event: serde_json::Value) {
        if let Some(object) = event.as_object_mut() {
            object.insert("name".into(), serde_json::json!("delegate"));
            object.insert("agent_id".into(), serde_json::json!(self.agent_id));
        }
        crate::event_bus::publish("agent-stream:subagent_progress", event);
    }

    fn claim_files(&mut self, files: &[String]) {
        for path in files {
            if let Some(note) =
                crate::vanta::claim(&self.app_handle, &self.sandbox_root, &self.agent_id, path)
            {
                if note.contested {
                    tracing::warn!(
                        agent = %self.agent_id,
                        path = %note.path,
                        holders = %note.holders.join(","),
                        "delegate wrote a file another agent holds"
                    );
                }
            }
        }
    }
}

/// Inline delegated sub-agent loop: bounded LLM turns executing tools through
/// the normal tool runner. Self-contained — no swarm commands, no streaming.
async fn execute_delegate(
    app_handle: &AppHandle,
    sandbox_root: &str,
    task: &str,
    context: &str,
    max_turns: u32,
    requested_provider: Option<&str>,
    requested_model: Option<&str>,
) -> Result<String, String> {
    // An explicit per-worker selection is a constraint: an unknown or blocked
    // provider/model fails here instead of silently falling back. No selection
    // keeps the parent session's pair (the original routing).
    let explicit = crate::swarm::persona_route::resolve_selection_for_tool(
        requested_provider,
        requested_model,
    )?;
    let parent_state = active_tool_session().and_then(|session_id| {
        crate::agent::harness::SESSIONS
            .lock()
            .get(&session_id)
            .cloned()
    });
    let (endpoint_url, api_key, model, provider_id) = match explicit {
        Some(route) => {
            let (url, key, model) =
                resolve_llm_endpoint_for(Some(route.provider.as_str()), Some(route.model.as_str()));
            (url, key, model, Some(route.provider))
        }
        None => match parent_state.as_ref() {
            Some(state) => {
                let (url, key, model) =
                    resolve_llm_endpoint_for(state.provider.as_deref(), state.model.as_deref());
                (url, key, model, state.provider.clone())
            }
            None => {
                let (url, key, model) = resolve_llm_endpoint();
                (url, key, model, None)
            }
        },
    };
    let initial = if context.trim().is_empty() {
        task.to_string()
    } else {
        format!("Task: {}\n\nContext:\n{}", task, context)
    };
    let custom_subagent = crate::agent::instructions::load_subagent_instructions(
        Some(app_handle),
        sandbox_root,
        "delegate",
    );
    let delegate_system_prompt = if custom_subagent.is_empty() {
        DELEGATE_SYSTEM_PROMPT.to_string()
    } else {
        format!(
            "{DELEGATE_SYSTEM_PROMPT}\n\n## Custom Sub-Agent Instructions (User)\n{custom_subagent}"
        )
    };

    // A distinct world id per delegate. Two `delegate` calls in one turn share
    // the same parent session, so without the sequence suffix they would be one
    // registration with one claim set and two writers — the exact collision the
    // board exists to make visible.
    let parent = active_tool_session().unwrap_or_else(|| "harness".to_string());
    let agent_id = crate::vanta::sub_agent_id(&parent, "delegate");
    // Registered before the first turn so a sibling that starts mid-delegate can
    // see it; the guard settles the lifecycle on every exit below, including
    // the `?` path and a panic in the tool worker.
    let profile = crate::vanta::sub_agent_profile(&agent_id, "delegate");
    let mut world = crate::vanta::RunGuard::begin(
        app_handle,
        sandbox_root,
        &profile,
        crate::vanta::HarnessLifecycle::Planning,
    );

    crate::event_bus::publish(
        "agent-stream:subagent_progress",
        serde_json::json!({
            "type": "subagent_progress",
            "name": "delegate",
            "step": "started",
            "agent_id": agent_id,
            "model": model,
            "task": task.chars().take(180).collect::<String>(),
        }),
    );

    let schemas = crate::swarm::llm::sub_agent_tool_schemas("edit");
    // The child profile is the narrowing: only the schemas this delegate is
    // offered, and never the two calls it must not make even though the editing
    // set advertises one of them. The kernel refuses anything else before the
    // shared executor is reached.
    let allowed = schemas
        .iter()
        .filter_map(|schema| {
            schema
                .get("name")
                .and_then(|name| name.as_str())
                .map(str::to_string)
        })
        .filter(|name| !matches!(name.as_str(), "delegate" | "apply_multi_patch"));
    let kernel = KernelEngine::child(
        KernelProfile::child(
            task,
            agent_id.clone(),
            KernelBudget::turns(u64::from(max_turns)),
        )
        .with_parent(parent.clone())
        .with_permissions(PermissionSubset::only(allowed))
        // A delegate may only write inside the sandbox it was handed; the
        // host still performs its own scope check.
        .with_write_scope(WriteScope::under(sandbox_root)),
    );
    let mut driver = HaruDelegateDriver {
        app_handle: app_handle.clone(),
        sandbox_root: sandbox_root.to_string(),
        agent_id,
        parent_session: parent.clone(),
        endpoint_url,
        api_key,
        model: model.clone(),
        provider: provider_id,
        system_prompt: delegate_system_prompt,
    };

    if let Some(world) = world.as_mut() {
        world.set(crate::vanta::HarnessLifecycle::Executing);
    }
    let abort_parent = parent.clone();
    let outcome = run_delegate_loop(
        kernel,
        &mut driver,
        initial,
        &schemas,
        &parent,
        task,
        || tool_session_aborted(Some(&abort_parent)),
    )
    .await;

    if let Some(error) = outcome.error {
        return Err(error);
    }
    if let Some(world) = world.as_mut() {
        world.finish(
            if outcome.stopped || (outcome.summary.trim().is_empty() && outcome.turns == 0) {
                crate::vanta::HarnessLifecycle::Cancelled
            } else {
                crate::vanta::HarnessLifecycle::Done
            },
        );
    }
    let result = format_delegate_result(&outcome.summary, outcome.turns, &outcome.files);
    crate::event_bus::publish(
        "agent-stream:subagent_progress",
        serde_json::json!({
            "type": "subagent_progress",
            "name": "delegate",
            "step": "done",
            "turns": outcome.turns,
            "files": outcome.files,
            "task": task.chars().take(120).collect::<String>(),
        }),
    );
    Ok(result)
}

fn get_str<'a>(args: &'a serde_json::Value, key: &str) -> Result<&'a str, String> {
    args.get(key)
        .and_then(|v| v.as_str())
        .ok_or_else(|| format!("Missing string argument '{}'", key))
}

/// Resolve `selector` / `ref` into the browser module's target type. The two are
/// aliases for the same element and passing both is an error, because a model
/// that does so usually changed one and forgot the other.
fn browser_target(
    args: &serde_json::Value,
) -> Result<crate::agent::browser_agent::BrowserTarget, String> {
    crate::agent::browser_agent::BrowserTarget::new(
        args.get("selector")
            .and_then(|v| v.as_str())
            .map(str::to_string),
        args.get("ref").and_then(|v| v.as_str()).map(str::to_string),
    )
}

/// The same, for actions (press, scroll) that also work on the page itself.
fn browser_optional_target(
    args: &serde_json::Value,
) -> Result<Option<crate::agent::browser_agent::BrowserTarget>, String> {
    let selector = args.get("selector").and_then(|v| v.as_str());
    let ref_id = args.get("ref").and_then(|v| v.as_str());
    if selector.is_none() && ref_id.is_none() {
        return Ok(None);
    }
    Ok(Some(crate::agent::browser_agent::BrowserTarget::new(
        selector.map(str::to_string),
        ref_id.map(str::to_string),
    )?))
}

fn get_u64(args: &serde_json::Value, key: &str) -> Option<u64> {
    args.get(key).and_then(|v| v.as_u64())
}

/// A boolean flag, absent-or-anything-not-a-bool meaning `false`. Schemas
/// declare these as optional booleans, and a model that sends `"true"` as a
/// string gets the default rather than a failed call.
fn get_bool(args: &serde_json::Value, key: &str) -> bool {
    args.get(key).and_then(|v| v.as_bool()).unwrap_or(false)
}

/// A list-of-strings argument, skipping non-string members. Empty becomes
/// `None`, which is what `WsSearchParams` treats as "no glob filter".
fn get_str_list(args: &serde_json::Value, key: &str) -> Option<Vec<String>> {
    let items = args.get(key)?.as_array()?;
    let out: Vec<String> = items
        .iter()
        .filter_map(|v| v.as_str().map(str::to_string))
        .filter(|s| !s.trim().is_empty())
        .collect();
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

/// Ceilings for the `memory_graph` walk. `graph_expand` is one hop by design,
/// so a deeper `depth` is a loop of bounded reads here — without these a depth
/// of 3 on a dense hub would walk straight back into the full-graph read the
/// bounded API exists to prevent. The bounded API is
/// [`crate::vanta::commands::graph_expand`]; the caps it enforces are in
/// [`crate::vanta::graph`].
const GRAPH_MAX_DEPTH: u64 = 3;
const GRAPH_FRONTIER_PER_HOP: usize = 8;
const GRAPH_MAX_NODES: usize = 60;
const GRAPH_MAX_EDGES: usize = 200;
/// What actually reaches the model. The walk above can merge up to
/// `GRAPH_MAX_NODES`, but a turn only has room for a fraction of that, and the
/// rest is spent reading text the model cannot use.
const GRAPH_RENDER_NODES: usize = 30;
const GRAPH_RENDER_EDGES: usize = 30;

/// `depth` hops of `graph_expand` around `focus`, merged into one graph.
/// The focus itself must resolve, otherwise the caller is told why rather than
/// handed an empty graph; every later hop that cannot be resolved is just a
/// dead end in the walk and is skipped.
async fn graph_neighbourhood(
    app_handle: &AppHandle,
    dir: &str,
    focus: &str,
    depth: usize,
) -> Result<crate::vanta::graph::GraphJson, String> {
    use crate::vanta::graph::GraphJson;

    let _ = app_handle;
    let mut merged = GraphJson::empty();
    let mut seen_nodes: HashSet<String> = HashSet::new();
    let mut seen_edges: HashSet<(String, String, String)> = HashSet::new();
    let mut frontier = vec![focus.to_string()];

    'hops: for _ in 0..depth {
        if frontier.is_empty() {
            break;
        }
        let mut next_frontier: Vec<String> = Vec::new();
        for node_id in frontier.drain(..).take(GRAPH_FRONTIER_PER_HOP) {
            let hop =
                match crate::vanta::commands::graph_expand(dir.to_string(), node_id.clone(), None)
                    .await
                {
                    Ok(hop) => hop,
                    Err(e) if node_id == focus => return Err(e),
                    Err(e) => {
                        tracing::debug!(node = %node_id, error = %e, "memory_graph hop skipped");
                        continue;
                    }
                };
            merged.truncated = merged.truncated || hop.truncated;
            for node in hop.nodes {
                if merged.nodes.len() >= GRAPH_MAX_NODES {
                    merged.truncated = true;
                    break 'hops;
                }
                if seen_nodes.insert(node.id.clone()) {
                    next_frontier.push(node.id.clone());
                    merged.nodes.push(node);
                }
            }
            for edge in hop.edges {
                if merged.edges.len() >= GRAPH_MAX_EDGES {
                    merged.truncated = true;
                    break 'hops;
                }
                if seen_edges.insert((edge.source.clone(), edge.target.clone(), edge.kind.clone()))
                {
                    merged.edges.push(edge);
                }
            }
        }
        frontier = next_frontier;
    }

    Ok(merged)
}

/// Render a `GraphJson` as bounded prompt text. Shared by `memory_graph` and
/// `graph_search` so the two never drift on caps or on the empty-graph wording;
/// `empty_hint` is the one thing that legitimately differs between them.
fn render_graph(
    graph: &crate::vanta::graph::GraphJson,
    empty_hint: &str,
) -> Result<String, String> {
    let mut lines = Vec::new();
    for n in graph.nodes.iter().take(GRAPH_RENDER_NODES) {
        match &n.file {
            Some(f) => lines.push(format!("{} ({}, {})", n.label, n.node_type, f)),
            None => lines.push(format!("{} ({})", n.label, n.node_type)),
        }
    }
    for e in graph.edges.iter().take(GRAPH_RENDER_EDGES) {
        lines.push(format!("{} -> {} [{}]", e.source, e.target, e.kind));
    }
    if graph.truncated {
        lines.push(format!(
            "(truncated at {} nodes; pass a narrower focus for detail)",
            graph.nodes.len()
        ));
    }
    if lines.is_empty() {
        Ok(empty_hint.to_string())
    } else {
        Ok(lines.join("\n"))
    }
}

/// One read-only entry point for the Vanta repo-intelligence surface.
///
/// `graph_search`/`memory_graph` answer "what is here"; this answers the
/// structural questions an agent needs before editing: what breaks, how two
/// symbols connect, and what the token-budgeted context bundle contains.
async fn execute_vanta_tool(
    app_handle: &tauri::AppHandle,
    sandbox_root: &str,
    args: &serde_json::Value,
) -> Result<String, String> {
    let op = args
        .get("op")
        .and_then(|v| v.as_str())
        .unwrap_or("status")
        .to_ascii_lowercase();
    let dir = sandbox_root.to_string();
    if matches!(
        op.as_str(),
        "status" | "map" | "search" | "context" | "blast" | "path"
    ) {
        let app_clone = app_handle.clone();
        let dir_clone = dir.clone();
        let _ = tokio::task::spawn_blocking(move || {
            crate::vanta::commands::ensure_indexed(&app_clone, &dir_clone);
        })
        .await;
    }
    // Structural reads need symbols. Saying "still indexing" is honest; the
    // graph search would otherwise answer "no node matched" for a cold project,
    // which reads as "this symbol does not exist".
    let index_ready = crate::vanta::commands::index_stats(&dir)
        .map(|stats| stats.files > 0)
        .unwrap_or(false);
    if !index_ready && matches!(op.as_str(), "search" | "context" | "blast" | "path") {
        return Ok(
            "Vanta is still building its first index for this project, so structural queries have nothing to match yet. \
             Use `rg_search`/`batch_read` for now and retry `vanta` on a later turn."
                .to_string(),
        );
    }
    match op.as_str() {
        "status" => {
            match crate::vanta::commands::index_stats(&dir) {
                Some(stats) if stats.files > 0 => serde_json::to_string_pretty(&stats)
                    .map_err(|e| format!("vanta status: {e}")),
                Some(stats) => Ok(format!(
                    "Vanta is open and the first index pass is still running (revision {}, {} files so far). \
                     `search`/`context`/`blast` will be empty until it finishes; use `rg_search` for now and retry `vanta` on a later turn.",
                    stats.revision, stats.files
                )),
                None => Ok("Vanta is not open for this project yet. Run an index (or open the project) first.".to_string()),
            }
        }
        "map" => {
            let digest = crate::vanta::commands::digest_text_for_context(app_handle, &dir);
            if digest.trim().is_empty() {
                Ok("Vanta has no digest for this project yet. Index the project, then retry.".to_string())
            } else {
                Ok(digest)
            }
        }
        "world" => match crate::vanta::commands::world_state(&dir) {
            Some(view) => serde_json::to_string_pretty(&view)
                .map_err(|e| format!("vanta world: {e}")),
            None => Ok("Vanta is not open for this project yet. Run an index (or open the project) first. Harness sessions and pipelines are still available through world_status.".to_string()),
        },
        "search" => {
            let query = args
                .get("query")
                .or_else(|| args.get("symbol"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|q| !q.is_empty())
                .ok_or_else(|| "vanta search needs 'query'".to_string())?;
            let limit = get_u64(args, "limit").map(|l| l.clamp(1, 300) as usize);
            let graph =
                crate::vanta::commands::graph_search(dir, query.to_string(), limit).await?;
            render_graph(
                &graph,
                "no node matched — try a shorter or more literal query",
            )
        }
        "context" => {
            let symbol = args
                .get("symbol")
                .or_else(|| args.get("query"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "vanta context needs 'symbol'".to_string())?
                .to_string();
            let include = args
                .get("include_content")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            // The graph lookup goes through the host boundary. The desktop
            // implementation uses Vanta; a headless host can answer with a
            // different implementation or the default "unavailable" error.
            let host = crate::host::TauriHost::tool_host(app_handle, sandbox_root);
            let symbol_for_call = symbol.clone();
            let ctx = tokio::task::spawn_blocking(move || {
                host.vanta_context(&symbol_for_call, include)
            })
            .await
            .map_err(|e| format!("vanta context join failed: {e}"))?;
            match ctx {
                Ok(text) => Ok(text),
                Err(error) if error.starts_with("Vanta resolved") => Ok(error),
                Err(error) => Ok(format!("Vanta could not resolve '{symbol}': {error}")),
            }
        }
        "blast" => {
            let symbol = args
                .get("symbol")
                .or_else(|| args.get("query"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "vanta blast needs 'symbol'".to_string())?
                .to_string();
            let depth = get_u64(args, "depth")
                .map(|d| d.clamp(1, 6) as u32)
                .unwrap_or(2);
            let blast = crate::vanta::commands::graph_blast(
                dir,
                symbol,
                args.get("class").and_then(|v| v.as_str()).map(str::to_string),
                Some(depth),
                get_u64(args, "limit").map(|l| l as usize),
            )
            .await?;
            render_blast(&blast)
        }
        "path" => {
            let from = get_str(args, "from").or_else(|_| get_str(args, "source"))?;
            let to = get_str(args, "to").or_else(|_| get_str(args, "target"))?;
            let graph = crate::vanta::commands::graph_path(
                dir,
                from.to_string(),
                to.to_string(),
            )
            .await?;
            render_graph(
                &graph,
                "no path found between those symbols — try qualified names or a different pair",
            )
        }
        // -- Shared graph notes ------------------------------------------------
        // The same rows the person pins in the Graph panel. `graph_notes` reads
        // them before touching a symbol; `graph_note` leaves a finding the
        // person will see next to that node.
        "graph_notes" => {
            let node = args
                .get("node")
                .or_else(|| args.get("symbol"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|v| !v.is_empty());
            let project = active_project_root().unwrap_or_else(|| dir.clone());
            let conn = crate::db::get_db_connection(app_handle, &project)?;
            let notes = crate::vanta::graph_notes::list_notes(
                &conn,
                node,
                args.get("status").and_then(|v| v.as_str()),
                args.get("file").and_then(|v| v.as_str()),
                get_u64(args, "limit")
                    .map(|v| v.clamp(1, 200) as usize)
                    .unwrap_or(50),
            )?;
            Ok(render_graph_notes(&notes))
        }
        "graph_note" => {
            let node_id = args
                .get("node")
                .or_else(|| args.get("symbol"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .ok_or_else(|| "vanta graph_note needs 'node'".to_string())?;
            let label = args
                .get("label")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .unwrap_or(node_id);
            let project = active_project_root().unwrap_or_else(|| dir.clone());
            let conn = crate::db::get_db_connection(app_handle, &project)?;
            let note = crate::vanta::graph_notes::add_note(
                &conn,
                crate::vanta::graph_notes::NewGraphNote {
                    node_id: node_id.to_string(),
                    label: label.to_string(),
                    file: args
                        .get("file")
                        .and_then(|v| v.as_str())
                        .map(str::to_string),
                    line: get_u64(args, "line"),
                    kind: args
                        .get("kind")
                        .and_then(|v| v.as_str())
                        .unwrap_or("note")
                        .to_string(),
                    body: get_str(args, "body")?.to_string(),
                    author: args
                        .get("author")
                        .and_then(|v| v.as_str())
                        .unwrap_or("agent")
                        .to_string(),
                },
            )?;
            let _ = tauri::Emitter::emit(
                app_handle,
                "haru:graph-notes-changed",
                serde_json::json!({ "id": note.id, "node_id": note.node_id, "status": note.status }),
            );
            Ok(format!(
                "Pinned graph note #{} [{}] on {} (node={}). The user sees it in the Graph panel.",
                note.id, note.kind, note.label, note.node_id
            ))
        }
        "graph_note_status" => {
            let id = get_u64(args, "id")
                .ok_or_else(|| "vanta graph_note_status needs an integer 'id'".to_string())?;
            let status = args
                .get("status")
                .and_then(|v| v.as_str())
                .unwrap_or("resolved");
            let project = active_project_root().unwrap_or_else(|| dir.clone());
            let conn = crate::db::get_db_connection(app_handle, &project)?;
            match crate::vanta::graph_notes::set_status(&conn, id, status)? {
                Some(note) => {
                    let _ = tauri::Emitter::emit(
                        app_handle,
                        "haru:graph-notes-changed",
                        serde_json::json!({ "id": note.id, "node_id": note.node_id, "status": note.status }),
                    );
                    Ok(format!(
                        "Graph note #{} is now {} ({} on {}).",
                        note.id, note.status, note.kind, note.label
                    ))
                }
                None => Ok(format!("No graph note with id {id}.")),
            }
        }
        other => Err(format!(
            "vanta: unknown op '{other}'. Use status, map, world, search, context, blast, path, graph_notes, graph_note or graph_note_status."
        )),
    }
}

fn render_graph_notes(notes: &[crate::vanta::graph_notes::GraphNote]) -> String {
    if notes.is_empty() {
        return "No graph notes match. Use vanta op=graph_note node=<id> body=<text> to pin one."
            .to_string();
    }
    let open = notes.iter().filter(|note| note.status == "open").count();
    let mut out = format!(
        "{} graph note{} ({} open). These are shared with the user's Graph panel.\n",
        notes.len(),
        if notes.len() == 1 { "" } else { "s" },
        open
    );
    for note in notes {
        let location = match (&note.file, note.line) {
            (Some(file), Some(line)) => format!(" ({}:{line})", file),
            (Some(file), None) => format!(" ({file})"),
            _ => String::new(),
        };
        out.push_str(&format!(
            "#{} [{}] {} · {}{} node={}\n    {}\n",
            note.id,
            note.kind,
            note.author,
            note.label,
            location,
            note.node_id,
            note.body.replace('\n', "\n    ")
        ));
    }
    out
}

async fn execute_vanta_memory_tool(
    app_handle: &tauri::AppHandle,
    sandbox_root: &str,
    args: &serde_json::Value,
) -> Result<String, String> {
    use crate::vanta::memory::{self, MemoryLink, NewMemory, SCOPES};

    let op = args
        .get("op")
        .and_then(|v| v.as_str())
        .unwrap_or("recall")
        .to_ascii_lowercase();
    let project = active_project_root().unwrap_or_else(|| sandbox_root.to_string());
    let conn = crate::db::get_db_connection(app_handle, &project)?;
    let revision = crate::vanta::commands::index_stats(&project)
        .map(|stats| stats.revision)
        .unwrap_or(0);

    match op.as_str() {
        "remember" => {
            let text = get_str(args, "text")?.to_string();
            let kind = args
                .get("kind")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .unwrap_or("fact")
                .to_string();
            let scope = args
                .get("scope")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .unwrap_or("repo")
                .to_string();
            if !SCOPES.contains(&scope.as_str()) {
                return Err(format!(
                    "vanta_memory scope must be one of {}",
                    SCOPES.join(", ")
                ));
            }
            let confidence = args
                .get("confidence")
                .and_then(|v| v.as_f64())
                .unwrap_or(0.8);
            let mut links = Vec::new();
            if let Some(items) = args.get("links").and_then(|v| v.as_array()) {
                for item in items {
                    let target_kind = item
                        .get("target_kind")
                        .and_then(|v| v.as_str())
                        .ok_or_else(|| "memory link needs target_kind".to_string())?;
                    let target_id = item
                        .get("target_id")
                        .and_then(|v| v.as_str())
                        .ok_or_else(|| "memory link needs target_id".to_string())?;
                    links.push(MemoryLink {
                        target_kind: target_kind.to_string(),
                        target_id: target_id.to_string(),
                        relation: item
                            .get("relation")
                            .and_then(|v| v.as_str())
                            .unwrap_or("about")
                            .to_string(),
                    });
                }
            }
            let scope_id = if scope == "user" {
                "user".to_string()
            } else if scope == "session" {
                active_tool_session().unwrap_or_else(|| project.clone())
            } else {
                project.clone()
            };
            let memory = memory::remember(
                &conn,
                NewMemory {
                    text,
                    kind,
                    scope,
                    source: args
                        .get("source")
                        .and_then(|v| v.as_str())
                        .unwrap_or("agent")
                        .to_string(),
                    source_ref: args
                        .get("source_ref")
                        .and_then(|v| v.as_str())
                        .map(str::to_string),
                    confidence,
                    links,
                },
                &scope_id,
                revision,
            )?;
            serde_json::to_string_pretty(&memory).map_err(|e| e.to_string())
        }
        "recall" => {
            let query = args.get("query").and_then(|v| v.as_str()).unwrap_or("");
            let kind = args
                .get("kind")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|v| !v.is_empty());
            let scope = args
                .get("scope")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .unwrap_or("repo");
            let scope_id = match scope {
                "user" => None,
                "session" => active_tool_session().map(|id| id.to_string()),
                _ => Some(project.clone()),
            };
            let limit = get_u64(args, "limit").map(|v| v as usize).unwrap_or(8);
            let include_retracted = args
                .get("include_retracted")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let memories = memory::recall(
                &conn,
                query,
                kind,
                Some(scope),
                scope_id.as_deref(),
                limit,
                include_retracted,
                revision,
            )?;
            if memories.is_empty() {
                return Ok(
                    "No matching Vanta memories. Try a broader query or remember the fact first."
                        .to_string(),
                );
            }
            serde_json::to_string_pretty(&memories).map_err(|e| e.to_string())
        }
        "feedback" => {
            let session = active_tool_session().ok_or("Feedback requires an active session")?;
            let id = get_str(args, "id")?;
            let useful = args
                .get("useful")
                .and_then(|v| v.as_bool())
                .ok_or("Feedback requires a boolean useful field")?;
            let scope = args.get("scope").and_then(|v| v.as_str()).unwrap_or("repo");
            let scope_id = match scope {
                "user" => "user",
                "session" => session.as_str(),
                "repo" | "workspace" => project.as_str(),
                _ => return Err("Unknown memory scope".into()),
            };
            if !memory::record_retrieval_feedback(&conn, id, scope, scope_id, &session, useful)? {
                return Err("No active memory in the requested scope".into());
            }
            Ok("Memory feedback recorded.".into())
        }
        "forget" => {
            let id = get_str(args, "id")?;
            let forgotten = memory::forget(&conn, id)?;
            Ok(if forgotten {
                format!("Memory {id} retracted. It stays in the store as history.")
            } else {
                format!("No memory with id {id}.")
            })
        }
        "tree" => {
            let rows = memory::tree(&conn)?;
            serde_json::to_string_pretty(&rows).map_err(|e| e.to_string())
        }
        other => Err(format!(
            "vanta_memory: unknown op '{other}'. Use remember, recall, feedback, forget or tree."
        )),
    }
}

async fn execute_vanta_note_tool(
    app_handle: &tauri::AppHandle,
    sandbox_root: &str,
    args: &serde_json::Value,
) -> Result<String, String> {
    use crate::vanta::notes::{self, NewNote};

    let op = args
        .get("op")
        .and_then(|v| v.as_str())
        .unwrap_or("list")
        .to_ascii_lowercase();
    let project = active_project_root().unwrap_or_else(|| sandbox_root.to_string());
    let root = std::path::Path::new(&project);
    let conn = crate::db::get_db_connection(app_handle, &project)?;
    let revision = crate::vanta::commands::index_stats(&project)
        .map(|stats| stats.revision)
        .unwrap_or(0);

    match op.as_str() {
        "write" => {
            let note = notes::write_note(
                &conn,
                root,
                NewNote {
                    kind: args
                        .get("kind")
                        .and_then(|v| v.as_str())
                        .unwrap_or("note")
                        .to_string(),
                    file: get_str(args, "file")?.to_string(),
                    symbol: args
                        .get("symbol")
                        .and_then(|v| v.as_str())
                        .map(str::to_string),
                    evidence: args
                        .get("evidence")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string(),
                    author: args
                        .get("author")
                        .and_then(|v| v.as_str())
                        .unwrap_or("agent")
                        .to_string(),
                    confidence: args
                        .get("confidence")
                        .and_then(|v| v.as_f64())
                        .unwrap_or(0.8),
                    body: get_str(args, "body")?.to_string(),
                },
                revision,
            )?;
            serde_json::to_string_pretty(&note).map_err(|e| e.to_string())
        }
        "list" => {
            let file = args
                .get("file")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(notes::validate_relative_file)
                .transpose()?;
            let query = args
                .get("query")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|v| !v.is_empty());
            let limit = get_u64(args, "limit").map(|v| v as usize).unwrap_or(20);
            let notes = notes::list_notes(&conn, root, file.as_deref(), query, limit)?;
            if notes.is_empty() {
                return Ok("No active notes match. Use vanta_note op=write to add one.".to_string());
            }
            serde_json::to_string_pretty(&notes).map_err(|e| e.to_string())
        }
        "read" => {
            let id = get_u64(args, "id")
                .ok_or_else(|| "vanta_note read needs an integer 'id'".to_string())?;
            match notes::load_note(&conn, root, id)? {
                Some(note) => serde_json::to_string_pretty(&note).map_err(|e| e.to_string()),
                None => Err(format!("No note with id {id}.")),
            }
        }
        "retract" => {
            let id = get_u64(args, "id")
                .ok_or_else(|| "vanta_note retract needs an integer 'id'".to_string())?;
            let retracted = notes::retract_note(&conn, id)?;
            Ok(if retracted {
                format!("Note {id} retracted. Its markdown export is left for review.")
            } else {
                format!("No note with id {id}.")
            })
        }
        other => Err(format!(
            "vanta_note: unknown op '{other}'. Use write, list, read or retract."
        )),
    }
}

/// Render a blast radius under a hard, readable cap. The full graph payload is
/// still available to the UI; the model gets the decision-relevant first page.
fn render_blast(blast: &crate::vanta::blast::BlastRadius) -> Result<String, String> {
    let seeds = blast
        .seeds
        .iter()
        .map(|s| {
            let file = s.file.as_deref().unwrap_or("?");
            format!(
                "{} ({} @ {}:{})",
                s.qualified_name, s.kind, file, s.start_line
            )
        })
        .collect::<Vec<_>>()
        .join(", ");
    let mut out = format!(
        "Blast radius · {}\nclass: {} · depth reached: {} · {} files · {} symbols{}\n",
        if seeds.is_empty() {
            "(no seed)"
        } else {
            &seeds
        },
        blast.class,
        blast.depth_reached,
        blast.file_total,
        blast.symbol_total,
        if blast.truncated { " · truncated" } else { "" }
    );
    for file in blast.files.iter().take(24) {
        out.push_str(&format!(
            "\n{} [{} · hop {} · weight {:.2}]\n",
            file.path,
            match file.reach {
                crate::vanta::blast::Reach::Direct => "direct",
                crate::vanta::blast::Reach::Transitive => "transitive",
            },
            file.hops,
            file.weight
        ));
        for sym in file.symbols.iter().take(8) {
            out.push_str(&format!(
                "  - {} ({}) L{} · {} · {:.2}\n",
                sym.name, sym.kind, sym.start_line, sym.channel, sym.confidence
            ));
        }
        if file.symbols.len() > 8 {
            out.push_str(&format!("  … {} more symbols\n", file.symbols.len() - 8));
        }
    }
    if blast.files.len() > 24 {
        out.push_str(&format!(
            "\n… {} more affected files (narrow the symbol or raise limit)\n",
            blast.files.len() - 24
        ));
    }
    if !blast.caveats.is_empty() {
        out.push_str("\nlow-confidence caveats:\n");
        for caveat in blast.caveats.iter().take(8) {
            out.push_str(&format!(
                "  - {} [{} · {:.2}]\n",
                caveat.other, caveat.channel, caveat.confidence
            ));
        }
    }
    Ok(out.trim_end().to_string())
}

/// File/symbol dependency analysis for the agent (indexer-driven).
///
/// Args: { "path"?, "symbol"?, "direction"?: "imports" | "dependents" |
/// "callers" | "callees" | "impact" }
///   - path + imports    â†’ what this file imports
///   - path + dependents â†’ files that (transitively) import this file
///   - symbol + callers  â†’ symbols that reference this symbol
///   - symbol + callees  â†’ symbols this symbol references
///   - symbol + impact   â†’ full impact analysis (deps, dependents,
///     transitive files, risk score)
async fn execute_dependency_tool(
    app_handle: &tauri::AppHandle,
    sandbox_root: &str,
    args: &serde_json::Value,
) -> Result<String, String> {
    let conn = crate::indexer::db::get_db_connection(app_handle, sandbox_root)?;
    let path = args
        .get("path")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let symbol = args
        .get("symbol")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let direction = args
        .get("direction")
        .and_then(|v| v.as_str())
        .unwrap_or(if symbol.is_some() {
            "impact"
        } else {
            "dependents"
        });

    let full_path = |p: &str| -> String {
        if std::path::Path::new(p).is_absolute() {
            p.to_string()
        } else {
            format!("{}/{}", sandbox_root.trim_end_matches(['/', '\\']), p)
        }
    };

    match direction {
        "imports" => {
            let p = path.ok_or("dependencies: 'path' required for imports")?;
            let graph = crate::retrieval::graphs::DependencyGraph::build(&conn)?;
            let imports = graph
                .imports
                .get(&full_path(&p))
                .cloned()
                .unwrap_or_default();
            if imports.is_empty() {
                Ok(format!("'{}' imports nothing (or file is not indexed).", p))
            } else {
                let mut list: Vec<String> = imports.into_iter().collect();
                list.sort();
                Ok(format!("'{}' imports:\n{}", p, list.join("\n")))
            }
        }
        "callers" => {
            let s = symbol.ok_or("dependencies: 'symbol' required for callers")?;
            let graph = crate::retrieval::graphs::ReferenceGraph::build(&conn)?;
            let callers = graph.find_callers(&s);
            if callers.is_empty() {
                Ok(format!("No symbols reference '{}'.", s))
            } else {
                let mut list = callers;
                list.sort();
                Ok(format!("Symbols referencing '{}':\n{}", s, list.join("\n")))
            }
        }
        "callees" => {
            let s = symbol.ok_or("dependencies: 'symbol' required for callees")?;
            let graph = crate::retrieval::graphs::ReferenceGraph::build(&conn)?;
            let callees = graph.find_callees(&s);
            if callees.is_empty() {
                Ok(format!("Symbol '{}' references nothing.", s))
            } else {
                let mut list = callees;
                list.sort();
                Ok(format!(
                    "Symbols referenced by '{}':\n{}",
                    s,
                    list.join("\n")
                ))
            }
        }
        "impact" => {
            let s = symbol.ok_or("dependencies: 'symbol' required for impact")?;
            let analyzer = crate::indexer::impact_analyzer::ImpactAnalyzer::new(&conn);
            let impact = analyzer.get_impact(&s, None)?;
            let mut out = String::new();
            out.push_str(&format!(
                "Impact of '{}' — risk score {:.2}\n",
                s, impact.risk_score
            ));
            if !impact.direct_deps.is_empty() {
                out.push_str(&format!(
                    "Direct deps ({}): {}\n",
                    impact.direct_deps.len(),
                    impact
                        .direct_deps
                        .iter()
                        .map(|d| format!("{} [{}]", d.name, d.file_path))
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            }
            if !impact.dependents.is_empty() {
                out.push_str(&format!(
                    "Dependents ({}): {}\n",
                    impact.dependents.len(),
                    impact
                        .dependents
                        .iter()
                        .map(|d| format!("{} [{}]", d.name, d.file_path))
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            }
            if !impact.transitive_impact.is_empty() {
                out.push_str(&format!(
                    "Transitive impact ({} files): {}\n",
                    impact.transitive_impact.len(),
                    impact
                        .transitive_impact
                        .iter()
                        .map(|f| format!("{} (depth {})", f.path, f.depth))
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            }
            if out.trim().is_empty() {
                Ok(format!("No impact data for '{}' — is it indexed?", s))
            } else {
                Ok(out.trim_end().to_string())
            }
        }
        "dependents" => {
            let p = path.ok_or("dependencies: 'path' required for dependents")?;
            let graph = crate::retrieval::graphs::DependencyGraph::build(&conn)?;
            let dependents = graph.find_all_dependents(&full_path(&p));
            if dependents.is_empty() {
                Ok(format!("Nothing depends on '{}'.", p))
            } else {
                let mut list = dependents;
                list.sort();
                Ok(format!(
                    "Files that (transitively) depend on '{}' ({}):\n{}",
                    p,
                    list.len(),
                    list.join("\n")
                ))
            }
        }
        other => Err(format!("dependencies: unknown direction '{}'", other)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fixture tree with the same literal in two directories, so a whole-project
    /// search and a path-scoped one must disagree. `haru_rg_probe` appears on a
    /// known line of a known file, and nowhere else in the fixture.
    ///
    /// A fresh directory per call: the tests below run concurrently in one
    /// process, and a shared name would let one of them delete the tree another
    /// is searching.
    fn rg_fixture() -> std::path::PathBuf {
        let root =
            std::env::temp_dir().join(format!("haru-rg-search-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::create_dir_all(root.join("other")).unwrap();
        std::fs::write(
            root.join("src").join("probe.rs"),
            "fn main() {}\n    let haru_rg_probe = 42;\n",
        )
        .unwrap();
        std::fs::write(
            root.join("other").join("decoy.rs"),
            "// haru_rg_probe also appears here\n",
        )
        .unwrap();
        // Canonical, so `check_scope` compares like with like: a temp dir that is
        // itself reached through a symlink (/var → /private/var on macOS) would
        // otherwise look like a traversal out of the project.
        root.canonicalize().unwrap_or(root)
    }

    /// The point of the whole arm: `rg_search` performs a real ripgrep-backed
    /// search. Before it was wired to `ws_search::rg` it ran the same literal
    /// line scan as `grep_search`, so a hit was still a hit — the difference is
    /// only visible in the arguments below.
    /// The background runner used to produce an empty log because every
    /// Windows command was forced through PowerShell 5.1 (`cd /d`, `&&` and
    /// `%VAR%` are not valid there). This is the end-to-end proof: a started
    /// command's real stdout lands in the log the model is told to read.
    #[tokio::test]
    async fn background_command_writes_output_to_its_log() {
        let root =
            std::env::temp_dir().join(format!("haru-bg-command-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let value =
            spawn_background_command(&root.to_string_lossy(), "echo HARU_BG_OK", 5, Vec::new())
                .await
                .expect("background command should start");
        let parsed: serde_json::Value = serde_json::from_str(&value).unwrap();
        let log = parsed["log"].as_str().expect("log path").to_string();
        tokio::time::sleep(std::time::Duration::from_millis(350)).await;
        let text = std::fs::read_to_string(&log).unwrap_or_default();
        assert!(
            text.contains("HARU_BG_OK"),
            "background log was empty or missing stdout: {text:?}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn rg_search_finds_a_literal_and_reports_nothing_for_an_absent_one() {
        let root = rg_fixture();
        let sandbox = root.to_string_lossy().to_string();

        let found = rg_search(&sandbox, &serde_json::json!({ "query": "haru_rg_probe" }))
            .await
            .expect("rg_search runs");
        assert!(
            found.contains("src/probe.rs:2:"),
            "the literal was not reported at its file and line: {}",
            found
        );
        assert!(
            found.contains("haru_rg_probe = 42"),
            "the hit carries no line text: {}",
            found
        );
        assert!(
            found.contains("other/decoy.rs:1:"),
            "the default search is not the whole project: {}",
            found
        );

        let absent = rg_search(
            &sandbox,
            &serde_json::json!({ "query": "haru_absent_symbol_9f3a" }),
        )
        .await
        .expect("rg_search runs");
        assert!(
            absent.starts_with("0 hit(s)"),
            "a pattern that is not there must report no hits: {}",
            absent
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    /// The arguments the schema now documents, each of which the old
    /// `grep_search` route ignored or did not have.
    #[tokio::test]
    async fn rg_search_honours_regex_case_whole_word_globs_and_path() {
        let root = rg_fixture();
        let sandbox = root.to_string_lossy().to_string();

        // regex: matches as a pattern, and cannot match as a literal.
        let as_regex = rg_search(
            &sandbox,
            &serde_json::json!({ "query": "haru_[a-z]+_probe", "regex": true }),
        )
        .await
        .expect("rg_search runs");
        assert!(
            as_regex.contains("src/probe.rs:2:"),
            "regex did not match: {}",
            as_regex
        );
        let as_literal = rg_search(
            &sandbox,
            &serde_json::json!({ "query": "haru_[a-z]+_probe" }),
        )
        .await
        .expect("rg_search runs");
        assert!(
            as_literal.starts_with("0 hit(s)"),
            "a regex matched without 'regex': true: {}",
            as_literal
        );

        // case: insensitive by default, exact on request.
        let insensitive = rg_search(&sandbox, &serde_json::json!({ "query": "HARU_RG_PROBE" }))
            .await
            .expect("rg_search runs");
        assert!(
            insensitive.contains("src/probe.rs:2:"),
            "default is case-sensitive: {}",
            insensitive
        );
        let sensitive = rg_search(
            &sandbox,
            &serde_json::json!({ "query": "HARU_RG_PROBE", "case_sensitive": true }),
        )
        .await
        .expect("rg_search runs");
        assert!(
            sensitive.starts_with("0 hit(s)"),
            "case_sensitive ignored: {}",
            sensitive
        );

        // whole_word: a prefix of the literal is not a whole-word match.
        let whole = rg_search(
            &sandbox,
            &serde_json::json!({ "query": "haru_rg_pro", "whole_word": true }),
        )
        .await
        .expect("rg_search runs");
        assert!(
            whole.starts_with("0 hit(s)"),
            "whole_word ignored: {}",
            whole
        );

        // path: a directory scope keeps its own file and drops the other.
        let scoped = rg_search(
            &sandbox,
            &serde_json::json!({ "query": "haru_rg_probe", "path": "src" }),
        )
        .await
        .expect("rg_search runs");
        assert!(
            scoped.contains("src/probe.rs:2:"),
            "scoped search lost its hit: {}",
            scoped
        );
        assert!(
            !scoped.contains("other/decoy.rs"),
            "path did not scope the search: {}",
            scoped
        );

        // include_globs narrows the file set without losing the file it names.
        let globs = rg_search(
            &sandbox,
            &serde_json::json!({
                "query": "haru_rg_probe",
                "path": "other",
                "include_globs": ["*.rs"],
            }),
        )
        .await
        .expect("rg_search runs");
        assert!(
            globs.contains("other/decoy.rs:1:"),
            "include_globs dropped the only match: {}",
            globs
        );

        // exclude_globs can empty the result set.
        let excluded = rg_search(
            &sandbox,
            &serde_json::json!({ "query": "haru_rg_probe", "exclude_globs": ["*.rs"] }),
        )
        .await
        .expect("rg_search runs");
        assert!(
            excluded.starts_with("0 hit(s)"),
            "exclude_globs ignored: {}",
            excluded
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    /// A sandbox-scoped argument cannot reach outside the project, and a path
    /// that does not exist is an error rather than a silently-empty result.
    #[tokio::test]
    async fn rg_search_refuses_paths_outside_the_sandbox() {
        let root = rg_fixture();
        let sandbox = root.to_string_lossy().to_string();

        let escaped = rg_search(
            &sandbox,
            &serde_json::json!({ "query": "haru_rg_probe", "path": "../" }),
        )
        .await;
        assert!(
            escaped.is_err(),
            "a traversal out of the project must be refused: {escaped:?}"
        );

        let missing = rg_search(
            &sandbox,
            &serde_json::json!({ "query": "haru_rg_probe", "path": "nope/does-not-exist" }),
        )
        .await;
        assert!(
            missing.is_err(),
            "a missing path must be an error, not zero hits: {missing:?}"
        );

        let no_query = rg_search(&sandbox, &serde_json::json!({})).await;
        assert!(no_query.is_err(), "query is required: {no_query:?}");

        let _ = std::fs::remove_dir_all(&root);
    }

    /// The header names the engine that ran, so a walker fallback cannot read as
    /// a ripgrep search. Which engine *should* run is decided by the probe, so
    /// the expectation follows it rather than assuming ripgrep is installed.
    #[tokio::test]
    async fn rg_search_names_the_engine_that_ran() {
        let root = rg_fixture();
        let sandbox = root.to_string_lossy().to_string();
        let out = rg_search(&sandbox, &serde_json::json!({ "query": "haru_rg_probe" }))
            .await
            .expect("rg_search runs");
        let expected = if crate::ws_search::rg::probe().available {
            "ripgrep"
        } else {
            "walker"
        };
        assert!(
            out.contains(&format!("engine: {}", expected)),
            "the engine that ran is not reported: {}",
            out
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The split that motivated the arm: `rg_search` and `grep_search` are no
    /// longer the same call. `grep_search` takes `pattern`, `rg_search` takes
    /// `query`, and neither silently answers for the other.
    #[tokio::test]
    async fn the_two_search_tools_do_not_share_an_argument_name() {
        let root = rg_fixture();
        let sandbox = root.to_string_lossy().to_string();
        assert!(
            rg_search(&sandbox, &serde_json::json!({ "pattern": "haru_rg_probe" }))
                .await
                .is_err(),
            "rg_search must not accept grep_search's 'pattern' argument"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_finished_background_command_wakes_the_model_with_its_outcome() {
        let ok = background_done_message("npm test", 42, Some(0), "all green", "exit 0");
        assert!(ok.contains("succeeded (exit 0)"));
        assert!(ok.contains("`npm test`"));
        assert!(ok.contains("pid 42"));
        assert!(ok.contains("all green"));
        assert!(ok.contains("Continue the task"));

        let failed = background_done_message("cargo build", 7, Some(101), "", "exit 101");
        assert!(failed.contains("failed (exit 101)"));
        assert!(failed.contains("(the log is empty)"));
        assert!(failed.contains("view_file"));

        let unknown = background_done_message("server", 1, None, "line", "killed");
        assert!(unknown.contains("finished (killed)"));
    }

    #[test]
    fn a_log_tail_is_bounded_to_the_end_of_the_file() {
        let path =
            std::env::temp_dir().join(format!("haru-log-tail-test-{}", uuid::Uuid::new_v4()));
        let body = format!("{}END", "x".repeat(5_000));
        std::fs::write(&path, &body).unwrap();
        let tail = read_log_tail(&path, 100);
        assert_eq!(tail.chars().count(), 100, "the tail is bounded");
        assert!(
            tail.ends_with("END"),
            "the tail keeps the end, not the start"
        );
        assert!(!read_log_tail(&path, 10_000).is_empty());
        let _ = std::fs::remove_file(&path);
        assert_eq!(read_log_tail(&path, 100), "", "a missing log is empty");
    }

    /// A multi-byte character straddling the head cut used to panic: the slice
    /// ended inside `é`. The head+tail shape must survive, on boundaries.
    #[test]
    fn a_bounded_tool_result_stays_on_char_boundaries() {
        let straddles_head = format!("{}é{}", "a".repeat(5_999), "b".repeat(6_000));
        assert!(straddles_head.len() > MAX_TOOL_OUTPUT_BYTES);
        let out = bound(&straddles_head);
        assert!(out.contains("... output truncated ..."));
        assert!(
            out.len() <= MAX_TOOL_OUTPUT_BYTES + "... output truncated ...".len() + 2,
            "the result stayed bounded: {} bytes",
            out.len()
        );
        assert!(out.starts_with("aaa"), "the head is kept");
        assert!(out.ends_with("bbb"), "the tail is kept");

        let straddles_tail = format!("{}é{}", "a".repeat(6_000), "b".repeat(5_999));
        assert!(straddles_tail.len() > MAX_TOOL_OUTPUT_BYTES);
        let out = bound(&straddles_tail);
        assert!(out.contains("... output truncated ..."));
        assert!(out.ends_with("bbb"));
        // The `é` sits on the tail cut, so the cut moves past it; a half-copied
        // character would have panicked before this point.
        assert!(!out.contains('é'));
    }

    fn spill_test_root() -> std::path::PathBuf {
        std::env::temp_dir().join(format!("haru-tool-spill-test-{}", uuid::Uuid::new_v4()))
    }

    #[test]
    fn a_small_output_is_untouched_and_spills_nothing() {
        let root = spill_test_root();
        let root_str = root.to_str().unwrap();
        let (out, path) = finalized_tool_output(root_str, "run_command", "hello");
        assert_eq!(out, "hello");
        assert_eq!(path, None);
        assert!(!tool_output_dir(root_str).exists());
    }

    #[test]
    fn an_oversized_output_spills_the_full_text_and_marks_the_bounded_prefix() {
        let root = spill_test_root();
        let root_str = root.to_str().unwrap();
        let raw = format!("{}MID{}", "a".repeat(7_000), "b".repeat(7_000));
        assert_eq!(raw.chars().count(), 14_003);
        let (out, path) = finalized_tool_output(root_str, "run_command", &raw);
        let path = path.expect("oversized output spills to a file");
        assert!(out.contains("... output truncated ..."));
        assert!(
            out.ends_with(&format!(
                "\n[showing first 12000 of 14003 chars; full output saved to {path}]"
            )),
            "marker carries shown/total counts and the spill path: {out}"
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), raw);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_oversized_error_output_also_spills() {
        let root = spill_test_root();
        let root_str = root.to_str().unwrap();
        let raw_error = format!("Tool error: {}", "x".repeat(20_000));
        let failed = ToolOutput::failed("run_command", root_str, raw_error.clone());
        let path = failed
            .full_output_path
            .clone()
            .expect("error output spills");
        assert!(failed.output.contains("[showing first "));
        assert!(failed
            .output
            .contains(&format!("full output saved to {path}")));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), raw_error);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_spill_failure_keeps_the_plain_truncated_output() {
        // A sandbox root that is a file cannot hold `.haru/tool-output/`, so
        // the spill fails and the caller keeps the pre-spill text, no marker.
        let file_root =
            std::env::temp_dir().join(format!("haru-tool-spill-file-{}", uuid::Uuid::new_v4()));
        std::fs::write(&file_root, "not a directory").unwrap();
        let raw = "a".repeat(20_000);
        let (out, path) = finalized_tool_output(file_root.to_str().unwrap(), "run_command", &raw);
        assert_eq!(path, None);
        assert_eq!(out, bound(&raw));
        assert!(!out.contains("full output saved to"));
        let _ = std::fs::remove_file(&file_root);
    }

    #[test]
    fn spill_eviction_removes_oldest_first_until_within_cap() {
        let epoch = std::time::SystemTime::UNIX_EPOCH;
        let files = vec![
            (
                std::path::PathBuf::from("newest.txt"),
                100,
                epoch + std::time::Duration::from_secs(30),
            ),
            (
                std::path::PathBuf::from("oldest.txt"),
                100,
                epoch + std::time::Duration::from_secs(10),
            ),
            (
                std::path::PathBuf::from("middle.txt"),
                100,
                epoch + std::time::Duration::from_secs(20),
            ),
        ];
        assert!(tool_output_evictions(&files, 300).is_empty());
        assert_eq!(
            tool_output_evictions(&files, 299),
            vec![std::path::PathBuf::from("oldest.txt")]
        );
        assert_eq!(
            tool_output_evictions(&files, 150),
            vec![
                std::path::PathBuf::from("oldest.txt"),
                std::path::PathBuf::from("middle.txt")
            ]
        );
    }

    #[test]
    fn spill_cap_rotation_keeps_the_just_written_file() {
        let root = spill_test_root();
        let dir = tool_output_dir(root.to_str().unwrap());
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["tool_old_a_run_command.txt", "tool_old_b_run_command.txt"] {
            std::fs::write(dir.join(name), "x".repeat(100)).unwrap();
        }
        let keep = dir.join("tool_new_run_command.txt");
        std::fs::write(&keep, "y".repeat(5)).unwrap();
        enforce_tool_output_cap(&dir, 10, Some(&keep));
        assert!(keep.exists(), "the just-written spill survives rotation");
        let remaining: u64 = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|entry| entry.metadata().unwrap().len())
            .sum();
        assert!(
            remaining <= 10,
            "rotation brought the folder within cap: {remaining}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_failed_patch_preview_stays_on_char_boundaries() {
        let head_straddle = format!("{}é{}", "a".repeat(749), "b".repeat(2_000));
        let preview = failed_patch_preview(&head_straddle);
        assert!(preview.contains("...[truncated]..."));
        assert!(preview.starts_with("aaa") && preview.ends_with("bbb"));

        let tail_straddle = format!("{}é{}", "a".repeat(1_250), "b".repeat(748));
        let preview = failed_patch_preview(&tail_straddle);
        assert!(preview.contains("...[truncated]..."));
        assert!(preview.ends_with("bbb"));
        assert!(preview.is_char_boundary(preview.len()));
    }

    #[test]
    fn direct_multi_patch_partial_keeps_only_successful_paths() {
        let args = serde_json::json!({ "patches": [
            { "path": "src/a.rs", "old_text": "a", "new_text": "b" },
            { "path": "src/b.rs", "old_text": "c", "new_text": "d" }
        ] });
        let output = "OK src/a.rs (exact)\nFAIL src/b.rs: old_text not found";
        let paths =
            successful_multi_patch_paths(modified_files_of("apply_multi_patch", &args), output);
        assert_eq!(paths, vec!["src/a.rs".to_string()]);
        assert_eq!(
            classify_tool_outcome("apply_multi_patch", output),
            ToolOutcome::Partial
        );
    }

    #[test]
    fn quality_check_is_classified_read_only_and_scope_is_typed() {
        use crate::quality::QualityScope;

        assert!(!code_mode_tool_mutates("quality.check"));
        assert!(modified_files_of("quality.check", &serde_json::json!({})).is_empty());

        assert_eq!(
            quality_scope_from_args(&serde_json::json!({})),
            QualityScope::ChangedFiles
        );
        assert_eq!(
            quality_scope_from_args(&serde_json::json!({ "scope": "project" })),
            QualityScope::Project
        );
        assert_eq!(
            quality_scope_from_args(&serde_json::json!({ "scope": "nonsense" })),
            QualityScope::ChangedFiles,
            "an unknown scope must not silently check the whole project"
        );
        assert_eq!(
            quality_scope_from_args(&serde_json::json!({
                "scope": "project",
                "paths": ["src/a.rs", 4, "src/b.ts"]
            })),
            QualityScope::Explicit {
                paths: vec!["src/a.rs".to_string(), "src/b.ts".to_string()]
            },
            "paths win over scope and non-strings are dropped"
        );
    }

    #[test]
    fn refused_direct_edits_are_not_optimistic_successes() {
        assert_eq!(
            classify_tool_outcome("apply_patch", "Patch failed: context did not match"),
            ToolOutcome::Failed
        );
        assert_eq!(
            classify_tool_outcome("edit_lines", "Edit failed: line range out of bounds"),
            ToolOutcome::Failed
        );
        assert_eq!(
            classify_tool_outcome("write_to_file", "File written successfully: a.rs"),
            ToolOutcome::Succeeded
        );
        assert_eq!(
            classify_tool_outcome("apply_multi_patch", "OK a.rs\nFAIL b.rs: nope"),
            ToolOutcome::Partial
        );
        assert_eq!(ToolOutcome::Partial.status(), "error");
    }

    #[test]
    fn structured_code_mode_result_survives_the_router_normalizer() {
        let structured = ToolOutput {
            name: "code_mode".to_string(),
            output: "Code Mode failed: boom".to_string(),
            modified_file: Some("hello.txt".to_string()),
            modified_files: vec!["hello.txt".to_string()],
            outcome: ToolOutcome::Partial,
            full_output_path: Some("/proj/.haru/tool-output/tool_x_run_command.txt".to_string()),
        }
        .router_value();
        let normalized = serde_json::json!({
            "ok": true,
            "output": structured,
            "truncated": false,
            "original_chars": 10,
        });

        let decoded = decode_routed_result(&normalized).expect("structured result");
        assert_eq!(
            decoded.full_output_path.as_deref(),
            Some("/proj/.haru/tool-output/tool_x_run_command.txt")
        );
        assert_eq!(decoded.outcome, ToolOutcome::Partial);
        assert_eq!(decoded.modified_files, vec!["hello.txt".to_string()]);
        assert!(decoded.output.contains("Code Mode failed: boom"));
    }

    #[test]
    fn inner_code_mode_uses_the_sessions_scoped_access() {
        use haru_host::Access;
        // Plan mode is read-only for inner calls too; there is no RW shortcut.
        assert_eq!(code_mode_session_access(Some("plan")), Access::ReadOnly);
        assert_eq!(code_mode_session_access(Some("build")), Access::ReadWrite);
        assert_eq!(code_mode_session_access(Some("agent")), Access::ReadWrite);
        // A detached caller has no scope to inherit; match the tool host.
        assert_eq!(code_mode_session_access(None), Access::ReadWrite);
    }

    #[test]
    fn routed_results_are_unwrapped_to_the_tool_text() {
        use crate::router::DispatchOutcome;

        let completed = DispatchOutcome::Completed {
            result: serde_json::json!({
                "ok": true,
                "output": "hello",
                "truncated": false,
                "original_chars": 5,
            }),
            duration_ms: 1,
        };
        assert_eq!(dispatch_result_text(completed).unwrap(), "hello");

        // A denied write carries the claim or scope reason the script can read.
        let denied = DispatchOutcome::Denied {
            reason: "resource conflict: src/a.rs is claimed by agent-2".to_string(),
        };
        let error = dispatch_result_text(denied).unwrap_err();
        assert!(error.starts_with("Tool error:"), "{error}");
        assert!(error.contains("src/a.rs"), "{error}");

        // Approval must never be silently granted on this path: the host gate
        // is the only authority and it already ran.
        let needs = DispatchOutcome::NeedsApproval {
            approval_id: "a1".to_string(),
            reason: "confirm".to_string(),
            preview: None,
        };
        assert!(dispatch_result_text(needs)
            .unwrap_err()
            .contains("approval"));

        let failed = DispatchOutcome::Failed {
            error: "boom".to_string(),
        };
        assert!(dispatch_result_text(failed).unwrap_err().contains("boom"));
    }

    #[test]
    fn code_mode_mutation_classification_has_one_source() {
        for tool in [
            "write_to_file",
            "edit_file",
            "apply_patch",
            "edit_lines",
            "apply_multi_patch",
        ] {
            assert!(code_mode_tool_mutates(tool), "{tool}");
            assert!(
                crate::agent_tools::code_mode::mutates_workspace(tool),
                "{tool}"
            );
        }
        // A command is not an edit, and a read is not a mutation.
        for tool in ["run_command", "view_file", "quality.check"] {
            assert!(!code_mode_tool_mutates(tool), "{tool}");
        }
    }

    // ---- delegate kernel loop ----

    use std::collections::VecDeque;

    fn delegate_schemas() -> Vec<serde_json::Value> {
        vec![
            serde_json::json!({ "name": "view_file" }),
            serde_json::json!({ "name": "grep_search" }),
        ]
    }

    fn delegate_turn(
        explanation: &str,
        done: bool,
        calls: Vec<(&str, serde_json::Value)>,
    ) -> crate::swarm::llm::TurnResult {
        crate::swarm::llm::TurnResult {
            explanation: explanation.to_string(),
            tool_calls: calls
                .into_iter()
                .map(|(name, arguments)| crate::swarm::llm::ToolCallPayload {
                    id: None,
                    name: name.to_string(),
                    arguments,
                })
                .collect(),
            done,
            summary: None,
            findings: Vec::new(),
            usage: None,
            reasoning_content: None,
            sources: Vec::new(),
            truncated: false,
        }
    }

    /// A driver with scripted provider turns and tool outputs, so the loop can
    /// be exercised without a network or an `AppHandle`.
    struct ScriptedDelegate {
        turns: VecDeque<Result<crate::swarm::llm::TurnResult, String>>,
        outputs: VecDeque<ToolOutput>,
        calls: Vec<DelegateRequest>,
        ran: Vec<(String, serde_json::Value)>,
        claimed: Vec<String>,
        progress: Vec<serde_json::Value>,
        abort_after_tool: Option<Arc<AtomicBool>>,
        abort_during_call: Option<Arc<AtomicBool>>,
    }

    impl ScriptedDelegate {
        fn new(turns: Vec<Result<crate::swarm::llm::TurnResult, String>>) -> Self {
            Self {
                turns: turns.into(),
                outputs: VecDeque::new(),
                calls: Vec::new(),
                ran: Vec::new(),
                claimed: Vec::new(),
                progress: Vec::new(),
                abort_after_tool: None,
                abort_during_call: None,
            }
        }

        fn tool_output(files: &[&str]) -> ToolOutput {
            ToolOutput {
                name: "tool".to_string(),
                output: "ok".to_string(),
                modified_file: files.first().map(|file| file.to_string()),
                modified_files: files.iter().map(|file| file.to_string()).collect(),
                outcome: ToolOutcome::Succeeded,
                full_output_path: None,
            }
        }
    }

    impl DelegateDriver for ScriptedDelegate {
        fn call_model(
            &mut self,
            request: DelegateRequest,
        ) -> DelegateFuture<'_, Result<crate::swarm::llm::TurnResult, String>> {
            self.calls.push(request);
            if let Some(flag) = &self.abort_during_call {
                flag.store(true, Ordering::SeqCst);
            }
            let next = self
                .turns
                .pop_front()
                .unwrap_or_else(|| Err("unexpected extra model call".to_string()));
            Box::pin(async move { next })
        }

        fn run_tool<'a>(
            &'a mut self,
            name: &'a str,
            arguments: &'a serde_json::Value,
        ) -> DelegateFuture<'a, ToolOutput> {
            self.ran.push((name.to_string(), arguments.clone()));
            if let Some(flag) = &self.abort_after_tool {
                flag.store(true, Ordering::SeqCst);
            }
            let next = self.outputs.pop_front().unwrap_or_else(|| ToolOutput {
                name: name.to_string(),
                output: "ok".to_string(),
                modified_file: None,
                modified_files: Vec::new(),
                outcome: ToolOutcome::Succeeded,
                full_output_path: None,
            });
            Box::pin(async move { next })
        }

        fn progress(&mut self, event: serde_json::Value) {
            self.progress.push(event);
        }

        fn claim_files(&mut self, files: &[String]) {
            self.claimed.extend(files.iter().cloned());
        }
    }

    fn delegate_test_kernel(max_turns: u64) -> KernelEngine {
        let sandbox = std::env::temp_dir().join("haru-delegate-kernel-test");
        KernelEngine::child(
            KernelProfile::child(
                "delegate test",
                "sub-delegate-test",
                KernelBudget::turns(max_turns),
            )
            .with_parent("parent-session-test")
            .with_permissions(PermissionSubset::only(["view_file", "grep_search"]))
            .with_write_scope(WriteScope::under(sandbox)),
        )
    }

    async fn run_scripted(
        driver: &mut ScriptedDelegate,
        max_turns: u64,
        aborted: impl FnMut() -> bool,
    ) -> DelegateOutcome {
        let schemas = delegate_schemas();
        run_delegate_loop(
            delegate_test_kernel(max_turns),
            driver,
            "delegated task".to_string(),
            &schemas,
            "parent-session-test",
            "delegated task",
            aborted,
        )
        .await
    }

    #[tokio::test]
    async fn delegate_runs_a_tool_once_then_returns_the_final_summary() {
        let mut driver = ScriptedDelegate::new(vec![
            Ok(delegate_turn(
                "reading",
                false,
                vec![("view_file", serde_json::json!({ "path": "src/main.rs" }))],
            )),
            Ok(delegate_turn("finished: fixed it", true, vec![])),
        ]);
        driver
            .outputs
            .push_back(ScriptedDelegate::tool_output(&["src/main.rs"]));

        let outcome = run_scripted(&mut driver, 5, || false).await;

        assert_eq!(outcome.turns, 2);
        assert_eq!(outcome.summary, "finished: fixed it");
        assert_eq!(outcome.files, vec!["src/main.rs".to_string()]);
        assert!(!outcome.stopped && outcome.error.is_none());
        assert_eq!(driver.ran.len(), 1);
        assert_eq!(driver.claimed, vec!["src/main.rs".to_string()]);
        // Thinking and tool progress were both reported to the driver.
        let steps: Vec<&str> = driver
            .progress
            .iter()
            .filter_map(|event| event["step"].as_str())
            .collect();
        assert_eq!(steps, vec!["thinking", "tool", "thinking"]);
        assert_eq!(
            format_delegate_result(&outcome.summary, outcome.turns, &outcome.files),
            "Sub-agent result: finished: fixed it (2 turns, files: src/main.rs)"
        );
        // The second request carries the tool result, so the model sees it.
        assert!(driver.calls[1]
            .history
            .iter()
            .any(|message| message["content"]
                .as_str()
                .unwrap_or("")
                .contains("Tool view_file result:")));
        // A normal turn is offered the delegate's schemas.
        assert!(driver.calls[0].tools.is_some());
    }

    #[tokio::test]
    async fn a_parent_abort_stops_before_the_next_turn_and_tool() {
        let aborted = Arc::new(AtomicBool::new(false));
        let mut driver = ScriptedDelegate::new(vec![
            Ok(delegate_turn(
                "working",
                false,
                vec![("view_file", serde_json::json!({ "path": "a.rs" }))],
            )),
            Ok(delegate_turn(
                "must not run",
                false,
                vec![("view_file", serde_json::json!({ "path": "b.rs" }))],
            )),
        ]);
        driver.abort_after_tool = Some(aborted.clone());

        let outcome = run_scripted(&mut driver, 5, || aborted.load(Ordering::SeqCst)).await;

        assert!(outcome.stopped);
        assert_eq!(outcome.turns, 1);
        assert_eq!(driver.calls.len(), 1, "no provider call after the abort");
        assert_eq!(driver.ran.len(), 1, "no tool after the abort");
    }

    #[tokio::test]
    async fn an_abort_racing_a_provider_turn_never_executes_its_tools() {
        let aborted = Arc::new(AtomicBool::new(false));
        let mut driver = ScriptedDelegate::new(vec![Ok(delegate_turn(
            "working",
            false,
            vec![("view_file", serde_json::json!({ "path": "a.rs" }))],
        ))]);
        driver.abort_during_call = Some(aborted.clone());

        let outcome = run_scripted(&mut driver, 5, || aborted.load(Ordering::SeqCst)).await;

        assert!(outcome.stopped);
        assert!(
            driver.ran.is_empty(),
            "a turn that raced an abort must not run tools"
        );
    }

    #[tokio::test]
    async fn the_turn_budget_stops_at_the_cap_without_an_extra_turn() {
        let mut driver = ScriptedDelegate::new(
            (0..5)
                .map(|index| {
                    Ok(delegate_turn(
                        "working",
                        false,
                        vec![(
                            "view_file",
                            serde_json::json!({ "path": format!("f{index}.rs") }),
                        )],
                    ))
                })
                .collect(),
        );

        let outcome = run_scripted(&mut driver, 2, || false).await;

        assert_eq!(outcome.turns, 2);
        assert_eq!(driver.calls.len(), 2, "exactly max_turns provider calls");
        assert_eq!(driver.ran.len(), 2, "no tool work past the cap");
        assert!(outcome.summary.contains("Exceeded max turns (2)"));
    }

    #[tokio::test]
    async fn the_child_kernel_refuses_tools_outside_its_subset_without_running_them() {
        let mut driver = ScriptedDelegate::new(vec![
            Ok(delegate_turn(
                "editing",
                false,
                vec![
                    ("apply_multi_patch", serde_json::json!({ "patches": [] })),
                    ("view_file", serde_json::json!({ "path": "a.rs" })),
                ],
            )),
            Ok(delegate_turn("done", true, vec![])),
        ]);

        let outcome = run_scripted(&mut driver, 5, || false).await;

        assert_eq!(outcome.turns, 2);
        assert_eq!(
            driver
                .ran
                .iter()
                .map(|(name, _)| name.as_str())
                .collect::<Vec<_>>(),
            vec!["view_file"],
            "the refused call never reaches the executor"
        );
        // The refusal is a model-visible history entry, not a dropped call.
        assert!(driver.calls[1].history.iter().any(|message| {
            let content = message["content"].as_str().unwrap_or("");
            content.contains("apply_multi_patch is not available inside a delegated sub-agent")
        }));
    }

    #[tokio::test]
    async fn every_child_tool_call_is_handed_out_exactly_once() {
        let mut driver = ScriptedDelegate::new(vec![
            Ok(delegate_turn(
                "batching",
                false,
                vec![
                    ("view_file", serde_json::json!({ "path": "a.rs" })),
                    ("grep_search", serde_json::json!({ "pattern": "x" })),
                    ("view_file", serde_json::json!({ "path": "b.rs" })),
                ],
            )),
            Ok(delegate_turn("done", true, vec![])),
        ]);

        run_scripted(&mut driver, 5, || false).await;

        let paths: Vec<&str> = driver
            .ran
            .iter()
            .map(|(_, arguments)| arguments["path"].as_str().unwrap_or(""))
            .collect();
        assert_eq!(paths, vec!["a.rs", "", "b.rs"]);
        assert_eq!(driver.ran.len(), 3);
    }

    #[test]
    fn delegate_result_formatting_is_stable() {
        assert_eq!(
            format_delegate_result("", 0, &[]),
            "Sub-agent result: completed (0 turns, files: none)"
        );
        assert_eq!(
            format_delegate_result("fixed it", 2, &["a.rs".to_string(), "b.rs".to_string()]),
            "Sub-agent result: fixed it (2 turns, files: a.rs, b.rs)"
        );
        let long = "x".repeat(5_000);
        assert_eq!(format_delegate_result(&long, 1, &[]).chars().count(), 4_000);
    }
}

#[cfg(test)]
mod tool_session_scope_tests {
    use super::{active_tool_session, with_active_tool_session};

    #[tokio::test]
    async fn concurrent_tool_calls_keep_their_own_session() {
        let first = with_active_tool_session("first", async {
            tokio::task::yield_now().await;
            active_tool_session()
        });
        let second = with_active_tool_session("second", async {
            tokio::task::yield_now().await;
            active_tool_session()
        });
        let (first, second) = tokio::join!(first, second);
        assert_eq!(first.as_deref(), Some("first"));
        assert_eq!(second.as_deref(), Some("second"));
        assert!(active_tool_session().is_none());
    }
}
