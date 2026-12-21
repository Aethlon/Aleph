//! Permission rules + the single tool-execution gate.
//!
//! `wildcard_match` is the shared last-match-wins matcher used by the saved
//! permission store (`permission_store.rs`) for pre-flight policy checks.
//!
//! `enforce_tool_gate` is the choke point every tool call passes through - the
//! main harness, sub-agents, `delegate` and DAG nodes all land here because they
//! all execute tools through the router, whose policy stage defers to this gate
//! (`GateAuthority::Legacy`). In order:
//!
//!   1. saved allow/deny rules (`permission_store::evaluate_tool_rules`),
//!   2. sandbox scope (`agent_tools::check_scope`) for every path argument,
//!   3. `CommandRisk` classification, where `Blocked` denies and `Confirm`
//!      runs without a prompt unless the person enabled review in Settings.
//!      With review on, the call suspends on a oneshot until they answer.
//!
//! Every failure path denies. A gate that fails open is worse than no gate.

use lazy_static::lazy_static;
use parking_lot::Mutex;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::sync::oneshot;

/// How long a `Confirm`-class call waits for the user before failing closed.
const APPROVAL_TIMEOUT_MS: u64 = 120_000;
/// Knowledge writes are optional by design. A run that cannot record a memory
/// should proceed with the task, so the gate gives a person a short window
/// instead of holding the turn for two minutes; a denial is recoverable (the
/// memory can be written next turn) and costs the run nothing.
const KNOWLEDGE_APPROVAL_TIMEOUT_MS: u64 = 15_000;
/// Cap on simultaneously pending approvals. A runaway fan-out of sub-agents
/// would otherwise stack unbounded modal prompts; past the cap we deny.
const MAX_PENDING_APPROVALS: usize = 32;
/// Cap on the preview text shipped in the approval event.
const APPROVAL_PREVIEW_CHARS: usize = 4_000;

/// Case-insensitive glob match: `*` matches any run of chars, `?` one char.
pub fn wildcard_match(pattern: &str, value: &str) -> bool {
    let p: Vec<char> = pattern.to_lowercase().chars().collect();
    let v: Vec<char> = value.to_lowercase().chars().collect();
    let (mut pi, mut vi) = (0usize, 0usize);
    let mut star: Option<usize> = None;
    let mut mark = 0usize;

    while vi < v.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == v[vi]) {
            pi += 1;
            vi += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = vi;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            vi = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

/// Tools that mutate the working tree inside the project. They are the
/// interesting approval surface (diff previews, "always allow" rules).
const FILE_MUTATION_TOOLS: &[&str] = &[
    "write_to_file",
    "edit_file",
    "apply_patch",
    "edit_lines",
    "apply_multi_patch",
];

/// Tools with no side effects - auto-allowed after the rule + scope checks.
/// Anything that writes, deletes or spawns work belongs in
/// `classify_tool_call` instead: a name listed here must never reach a store
/// or a subprocess.
///
/// The search tools are the one nuance: `rg_search` and `grep_search` do spawn
/// a searcher (`rg`, and nothing at all on the walker fallback), but a search
/// only reads the project, so they stay here.
const READ_ONLY_TOOLS: &[&str] = &[
    "view_file",
    "view_file_range",
    "read_lines",
    "batch_read",
    "list_dir",
    "grep_search",
    "rg_search",
    "find_files",
    "search_web",
    "git_status",
    "git_diff",
    "check_diagnostics",
    "lsp_definition",
    "lsp_references",
    "lsp_hover",
    "lsp_document_symbols",
    "world_status",
    "world_board",
    "thread_history",
    "thread_search",
    "run_inspect",
    "worker_result",
    "tool_search",
    // Session-scoped live checklist: writes only app-data todo state, never
    // the workspace, and stays usable in Plan (read-only) mode.
    "todo_write",
    "crew_list",
    "crew_tasks",
    "crew_goal_list",
    "crew_lease_list",
    "crew_test_status",
    "crew_world",
    "crew_handoff_list",
    "crew_room_list",
    "crew_room_read",
    "crew_artifact_list",
    "crew_group_goal_list",
    // Lists configured external connectors and action metadata; never secrets
    // and never performs egress. Actual connector calls are `connector_call`.
    "connector_list",
    "dependencies",
    "memory_search",
    "memory_graph",
    "graph_search",
    "vanta",
    "memory_overview",
    "skill",
    // Prototype reads. `prototype.patch.plan` is included because it only
    // writes an ignored plan artifact under .haru/prototype/plans; it never
    // touches component source. `prototype.patch.apply` is deliberately absent.
    "prototype.context",
    "prototype.search",
    "prototype.patch.plan",
    "prototype.validate",
    // The quality gate reads the checkout and runs bounded validators; it
    // never writes. Recording a baseline is a separate, confirmed command.
    "quality.check",
    // Artifact registry reads. Mutating artifact tools and artifact_execute
    // are confirmed below.
    "artifact_inspect",
    "artifact_list",
    "artifact_export",
];

/// Whether `tool` is in [`READ_ONLY_TOOLS`].
///
/// A named predicate rather than a `pub const`, because the constant is
/// private and the two places that need to answer the question — the risk
/// classifier below and the prompt/schema drift guard — must not be able to
/// drift from the list itself.
pub fn is_read_only_tool(tool: &str) -> bool {
    READ_ONLY_TOOLS.contains(&tool)
}

/// Whether a call needs write or execute access to the workspace.
///
/// This is the one access classification the host boundary consults when a task
/// is read-only (plan mode, a read-only PR task, a read-only remote grant). It
/// is deliberately stricter than [`is_read_only_tool`]: MCP tools, Code Mode,
/// shell commands, delegation and the writing knowledge ops all need write
/// access even though they are not file mutations in the `FILE_MUTATION_TOOLS`
/// sense, while LSP navigation, the agent browser's page-driving calls and the
/// read operations of `vanta_memory` / `vanta_note` do not.
pub fn requires_write_access(tool: &str, args: &serde_json::Value) -> bool {
    if is_read_only_tool(tool) {
        return false;
    }
    match tool {
        // Reads that share a name with a write.
        "vanta_memory" => matches!(
            args.get("op")
                .and_then(|v| v.as_str())
                .unwrap_or("recall")
                .to_ascii_lowercase()
                .as_str(),
            "remember" | "forget" | "feedback"
        ),
        "vanta_note" => matches!(
            args.get("op").and_then(|v| v.as_str()).unwrap_or("list"),
            "write" | "retract"
        ),
        "schedule_task" => args.get("op").and_then(|v| v.as_str()).unwrap_or("list") != "list",
        // Diagram reads never touch the workspace; create/update/database save an artifact.
        "diagram" => !matches!(
            args.get("op").and_then(|v| v.as_str()).unwrap_or("create"),
            "introspect" | "get" | "list"
        ),
        "remote" => args.get("op").and_then(|v| v.as_str()).unwrap_or("servers") != "servers",
        // Reads metadata only (key names and filled/empty status).
        "env" => false,
        // Page-driving cannot reach the app or the workspace. Uploading files
        // reads the workspace and pushes their bytes into the page, so it can.
        "browser_upload" => true,
        name if name.starts_with("browser_") => false,
        // External connector calls use stored credentials and can mutate remote
        // services, so they need write access even when the action is a read.
        "connector_call" => true,
        // GitHub PR reads are safe; creating/reviewing/commenting/merging is a
        // remote write and needs write access.
        "github" => {
            let op = args
                .get("op")
                .and_then(|value| value.as_str())
                .unwrap_or("list_prs");
            !crate::scm::github_tools::github_op_is_read(op)
        }
        // Unknown side effects: an MCP server, a script, a command, a spawned
        // agent, or a tool nobody classified. Refuse rather than guess.
        _ => true,
    }
}

// -- Approval registry -------------------------------------------------------

struct PendingApproval {
    sender: oneshot::Sender<bool>,
    session_id: Option<String>,
    tool: String,
    resource: String,
    /// The same payload the event carries, kept so a poll can answer "what is
    /// still pending" when an event is missed.
    payload: serde_json::Value,
}

struct PrestartedApproval {
    approval_id: String,
    receiver: oneshot::Receiver<bool>,
}

/// Whether a `Confirm`-class call waits for a person.
///
/// Off by default: HARU is an autonomous coding agent, and a gate that prompts
/// on every edit reads as "the agent cannot run tools" when the prompt is not
/// on screen. The user opts into review from Settings; blocked commands, saved
/// deny rules and the sandbox still apply either way.
static REQUIRE_APPROVAL: AtomicBool = AtomicBool::new(false);

pub fn approval_required() -> bool {
    REQUIRE_APPROVAL.load(Ordering::Relaxed)
}

#[tauri::command]
pub fn permission_set_require_approval(required: bool) {
    REQUIRE_APPROVAL.store(required, Ordering::Relaxed);
}

#[tauri::command]
pub fn permission_get_require_approval() -> bool {
    approval_required()
}

lazy_static! {
    static ref PENDING_APPROVALS: Mutex<HashMap<String, PendingApproval>> =
        Mutex::new(HashMap::new());
    /// Approvals requested from a streamed `ToolCallReady`, before the normal
    /// gate pass. Keyed by session + tool + canonical args so the gate can
    /// consume the exact decision without prompting twice.
    static ref PRESTARTED_APPROVALS: Mutex<HashMap<String, PrestartedApproval>> =
        Mutex::new(HashMap::new());
}

/// Payload published when a tool needs a decision. The UI renders `sentence`
/// and the optional `preview`; `resource` is what an "always allow" answer
/// persists as a rule.
#[allow(clippy::too_many_arguments)]
fn approval_payload(
    approval_id: &str,
    session_id: Option<&str>,
    tool: &str,
    resource: &str,
    risk: crate::db::chat::CommandRisk,
    reason: &str,
    sentence: &str,
    args: &serde_json::Value,
    preview: Option<String>,
) -> serde_json::Value {
    serde_json::json!({
        "type": "tool_approval_pending",
        "approval_id": approval_id,
        "session_id": session_id,
        "tool": tool,
        "resource": resource,
        "risk": risk_label(risk),
        "reason": reason,
        "sentence": sentence,
        "arguments": args,
        "preview": preview,
    })
}

fn risk_label(risk: crate::db::chat::CommandRisk) -> &'static str {
    match risk {
        crate::db::chat::CommandRisk::Safe => "safe",
        crate::db::chat::CommandRisk::Confirm => "confirm",
        crate::db::chat::CommandRisk::Blocked => "blocked",
    }
}

/// One-line human sentence for the approval prompt.
fn approval_sentence(tool: &str, resource: &str, reason: &str) -> String {
    let lead = match tool {
        "code_mode" => "Haru wants to run a multi-step code script".to_string(),
        "run_command" => format!("Haru wants to run a shell command: {}", resource),
        "write_to_file" => format!("Haru wants to write a file: {}", resource),
        "edit_file" => format!("Haru wants to edit a file: {}", resource),
        "apply_patch" => format!("Haru wants to patch a file: {}", resource),
        "edit_lines" => format!("Haru wants to edit lines in: {}", resource),
        "apply_multi_patch" => format!("Haru wants to patch several files (first: {})", resource),
        "mcp_configure" => format!("Haru wants to add a hosted MCP server from {}", resource),
        name if name.starts_with("mcp__") => {
            format!("Haru wants to call the external MCP tool: {}", name)
        }
        name => format!("Haru wants to run the tool {} ({})", name, resource),
    };
    format!("{} — {}", lead, reason)
}

/// File-edit preview (before/after) shown in the approval prompt, when the
/// tool is a single-file mutation and the new content is known.
fn file_preview(sandbox_root: &str, args: &serde_json::Value) -> Option<String> {
    let path = args.get("path").and_then(|p| p.as_str())?;
    let full = resolve_path(sandbox_root, path);
    let before = std::fs::read_to_string(&full)
        .ok()
        .map(|c| bound(&c, APPROVAL_PREVIEW_CHARS));
    let after = match args.get("new_content").and_then(|c| c.as_str()) {
        Some(content) => Some(bound(content, APPROVAL_PREVIEW_CHARS)),
        None => match (args.get("patch").and_then(|p| p.as_str()), &before) {
            (Some(patch), Some(current)) => Some(bound(
                &format!("{}\n\n{}", current, patch),
                APPROVAL_PREVIEW_CHARS,
            )),
            _ => None,
        },
    };
    after.map(|after| {
        format!(
            "--- before ---\n{}\n\n+++ after +++\n{}",
            before.unwrap_or_else(|| "(new file)".to_string()),
            after
        )
    })
}

/// The script itself is the reviewable artifact for a Code Mode approval. The
/// outer call is the only prompt: the script is shown once, then its inner
/// calls are checked against saved rules, scope and the blocked-command
/// classifier without prompting per call.
fn code_mode_preview(args: &serde_json::Value) -> Option<String> {
    let code = args.get("code").and_then(|c| c.as_str())?;
    let language = args
        .get("language")
        .and_then(|l| l.as_str())
        .unwrap_or("js");
    Some(format!(
        "--- {language} script ---\n{}",
        bound(code, APPROVAL_PREVIEW_CHARS)
    ))
}

fn bound(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let head: String = s.chars().take(max / 2).collect();
        let tail: String = {
            let skip = s.chars().count() - max / 2;
            s.chars().skip(skip).collect()
        };
        format!("{}\n... truncated ...\n{}", head, tail)
    }
}

fn resolve_path(root: &str, path: &str) -> String {
    if std::path::Path::new(path).is_absolute() {
        path.to_string()
    } else {
        format!("{}/{}", root.trim_end_matches(['/', '\\']), path)
    }
}

/// Register a pending approval, publish it, and hand back the receiver the
/// tool call blocks on.
fn register_approval(
    session_id: Option<&str>,
    tool: &str,
    resource: &str,
    risk: crate::db::chat::CommandRisk,
    reason: &str,
    args: &serde_json::Value,
    preview: Option<String>,
) -> Result<(String, oneshot::Receiver<bool>), String> {
    let approval_id = uuid::Uuid::new_v4().to_string();
    let (tx, rx) = oneshot::channel();
    let payload = approval_payload(
        &approval_id,
        session_id,
        tool,
        resource,
        risk,
        reason,
        &approval_sentence(tool, resource, reason),
        args,
        preview,
    );
    {
        let mut pending = PENDING_APPROVALS.lock();
        if pending.len() >= MAX_PENDING_APPROVALS {
            return Err(format!(
                "Too many approval requests in flight ({}); denying '{}'",
                MAX_PENDING_APPROVALS, tool
            ));
        }
        pending.insert(
            approval_id.clone(),
            PendingApproval {
                sender: tx,
                session_id: session_id.map(|s| s.to_string()),
                tool: tool.to_string(),
                resource: resource.to_string(),
                payload: payload.clone(),
            },
        );
    }

    crate::event_bus::publish("agent-stream:tool_approval_pending", payload.clone());
    crate::event_bus::publish("session.tool.approval_pending", payload);
    Ok((approval_id, rx))
}

/// Every approval still waiting for a decision, as the payload the UI renders.
///
/// The UI polls this alongside the event. An event can be missed (a reloaded
/// window, a listener registered a beat late); the pending map cannot, and a
/// tool blocked on a prompt nobody can see is indistinguishable from a hang.
#[tauri::command]
pub fn permission_pending_approvals() -> Vec<serde_json::Value> {
    PENDING_APPROVALS
        .lock()
        .values()
        .map(|pending| pending.payload.clone())
        .collect()
}

/// Deliver a user's decision. Unknown / already-decided ids are an error: the
/// waiting tool call is gone and must stay denied.
pub fn respond_approval(session_id: &str, approval_id: &str, approved: bool) -> Result<(), String> {
    let entry = PENDING_APPROVALS
        .lock()
        .remove(approval_id)
        .ok_or_else(|| format!("Unknown or already-decided approval: {}", approval_id))?;
    let wrong_session = entry
        .session_id
        .as_deref()
        .map(|owner| !owner.is_empty() && owner != session_id)
        .unwrap_or(false);
    if wrong_session {
        let owner = entry.session_id.clone().unwrap_or_default();
        PENDING_APPROVALS
            .lock()
            .insert(approval_id.to_string(), entry);
        return Err(format!(
            "Approval {} belongs to session {}, not {}",
            approval_id, owner, session_id
        ));
    }
    let tool = entry.tool.clone();
    let resource = entry.resource.clone();
    let _ = entry.sender.send(approved);
    publish_approval_resolved(approval_id, Some(session_id), &tool, &resource, approved);
    Ok(())
}

/// Tell the UI an approval is no longer answerable, on both event names.
///
/// The store listens to the dotted `session.*` name; publishing only the legacy
/// `agent-stream:*` name left the card on screen after a timeout, inviting a
/// click that could no longer do anything.
fn publish_approval_resolved(
    approval_id: &str,
    session_id: Option<&str>,
    tool: &str,
    resource: &str,
    approved: bool,
) {
    let payload = serde_json::json!({
        "type": "tool_approval_resolved",
        "approval_id": approval_id,
        "session_id": session_id,
        "tool": tool,
        "resource": resource,
        "approved": approved,
    });
    crate::event_bus::publish("agent-stream:tool_approval_resolved", payload.clone());
    crate::event_bus::publish("session.tool.approval_resolved", payload);
}

/// Deny every approval still pending for a session (abort path) so an aborted
/// run does not sit on the timeout.
pub fn cancel_approvals_for_session(session_id: &str) {
    cancel_prestarted_approvals(session_id);
    let removed: Vec<(String, String, String)> = {
        let mut pending = PENDING_APPROVALS.lock();
        let ids: Vec<String> = pending
            .iter()
            .filter(|(_, p)| p.session_id.as_deref() == Some(session_id))
            .map(|(id, _)| id.clone())
            .collect();
        ids.into_iter()
            .filter_map(|id| {
                pending.remove(&id).map(|entry| {
                    let _ = entry.sender.send(false);
                    (id, entry.tool, entry.resource)
                })
            })
            .collect()
    };
    for (id, tool, resource) in removed {
        publish_approval_resolved(&id, Some(session_id), &tool, &resource, false);
    }
}

/// Block until the user answers. Anything other than an explicit `true` —
/// timeout, dropped sender, abort - denies.
async fn await_approval_with(rx: oneshot::Receiver<bool>, timeout_ms: u64) -> bool {
    matches!(
        tokio::time::timeout(std::time::Duration::from_millis(timeout_ms), rx).await,
        Ok(Ok(true))
    )
}

/// The shortened approval window for optional knowledge writes. `None` means
/// the tool keeps [`APPROVAL_TIMEOUT_MS`].
fn knowledge_write_timeout(tool: &str, args: &serde_json::Value) -> Option<u64> {
    match tool {
        "save_memory_item" => Some(KNOWLEDGE_APPROVAL_TIMEOUT_MS),
        "vanta_memory" => matches!(
            args.get("op")
                .and_then(|v| v.as_str())
                .unwrap_or("recall")
                .to_ascii_lowercase()
                .as_str(),
            "remember" | "forget" | "feedback"
        )
        .then_some(KNOWLEDGE_APPROVAL_TIMEOUT_MS),
        _ => None,
    }
}

// -- The gate ----------------------------------------------------------------

/// Paths a tool call can touch (from `path`, `files[].path`, `patches[].path`).
fn tool_paths(args: &serde_json::Value) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(p) = args.get("path").and_then(|p| p.as_str()) {
        out.push(p.to_string());
    }
    for key in ["files", "patches"] {
        if let Some(items) = args.get(key).and_then(|v| v.as_array()) {
            for item in items {
                if let Some(p) = item.get("path").and_then(|p| p.as_str()) {
                    out.push(p.to_string());
                }
            }
        }
    }
    // `browser_upload` names its files in `paths`, a flat string array. They
    // are read (not written) but the same sandbox rule applies, so the gate
    // refuses an escaping path before the tool ever opens it.
    if let Some(items) = args.get("paths").and_then(|v| v.as_array()) {
        for item in items {
            if let Some(p) = item.as_str() {
                out.push(p.to_string());
            }
        }
    }
    out
}

/// Resource strings a saved rule is matched against: the touched path (or the
/// command) plus the bare tool name, so both `apply_patch` + `src/**` and
/// `apply_patch` + `apply_patch` rules keep working.
/// Whether a read may be started before the turn's normal gate pass.
///
/// The gate is async because it can prompt; a streamed ready event is
/// synchronous, so this checks the only non-interactive denial source: saved
/// rules. Read tools are otherwise risk `Safe`, and the host still enforces
/// workspace scope when the tool runs. A deny or an unreadable rule DB fails
/// closed (the call waits for the normal gate instead).
pub(crate) fn prestart_read_allowed(
    tool: &str,
    args: &serde_json::Value,
    sandbox_root: &str,
) -> bool {
    use crate::agent::permission_store::{evaluate_tool_rules, RuleEffect};
    for resource in rule_resources(tool, args, sandbox_root) {
        match evaluate_tool_rules(tool, &resource) {
            Ok(RuleEffect::Deny) | Err(_) => return false,
            Ok(_) => {}
        }
    }
    true
}

/// Tools whose approval can be requested while the provider is still streaming.
/// Execution still waits for the normal ordered gate; only the human prompt is
/// moved earlier.
fn prestart_approval_eligible(tool: &str) -> bool {
    matches!(
        tool,
        "write_to_file"
            | "edit_file"
            | "apply_patch"
            | "edit_lines"
            | "apply_multi_patch"
            | "run_command"
            | "code_mode"
            | "save_memory_item"
            | "vanta_memory"
            | "vanta_note"
            | "remote"
    )
}

fn approval_key(session_id: &str, tool: &str, args: &serde_json::Value) -> String {
    format!(
        "{session_id}\u{0}{tool}\u{0}{}",
        serde_json::to_string(args).unwrap_or_default()
    )
}

/// Ask for approval from a streamed `ToolCallReady`, before the turn's normal
/// gate pass. This is the safe half of "stream-start for mutating tools":
/// the user can read the diff/command while the model is still writing, but
/// the tool is not executed until the gate consumes the answer after the turn.
///
/// Returns true when a prompt was registered. A saved allow rule, a denial, a
/// block, or a non-Confirm tool all return false and take the normal path.
pub(crate) fn prestart_mutation_approval(
    session_id: &str,
    tool: &str,
    args: &serde_json::Value,
    sandbox_root: &str,
) -> bool {
    use crate::agent::permission_store::{evaluate_tool_rules, RuleEffect};

    if !approval_required() || !prestart_approval_eligible(tool) {
        return false;
    }

    // A saved allow means no prompt; a saved deny/corrupt store must fail
    // closed and leave the decision to the normal gate.
    let mut explicit_allow = false;
    for resource in rule_resources(tool, args, sandbox_root) {
        match evaluate_tool_rules(tool, &resource) {
            Ok(RuleEffect::Deny) | Err(_) => return false,
            Ok(RuleEffect::Allow) => explicit_allow = true,
            Ok(RuleEffect::None) => {}
        }
    }
    if explicit_allow {
        return false;
    }

    let (risk, reason) = classify_tool_call(tool, args, sandbox_root);
    if risk != crate::db::chat::CommandRisk::Confirm {
        return false;
    }

    let key = approval_key(session_id, tool, args);
    let mut map = PRESTARTED_APPROVALS.lock();
    if map.contains_key(&key) {
        return false;
    }
    let resource = rule_resources(tool, args, sandbox_root)
        .into_iter()
        .find(|r| r != tool)
        .unwrap_or_else(|| tool.to_string());
    let preview = if tool == "code_mode" {
        code_mode_preview(args)
    } else if FILE_MUTATION_TOOLS.contains(&tool) {
        file_preview(sandbox_root, args)
    } else {
        None
    };
    match register_approval(
        Some(session_id),
        tool,
        &resource,
        risk,
        &reason,
        args,
        preview,
    ) {
        Ok((approval_id, receiver)) => {
            map.insert(
                key,
                PrestartedApproval {
                    approval_id,
                    receiver,
                },
            );
            true
        }
        Err(e) => {
            tracing::warn!(tool = %tool, "early approval registration failed: {e}");
            false
        }
    }
}

/// Consume an early decision for this exact call, if one was registered.
fn take_prestarted_approval(
    session_id: Option<&str>,
    tool: &str,
    args: &serde_json::Value,
) -> Option<(String, oneshot::Receiver<bool>)> {
    let session_id = session_id?;
    PRESTARTED_APPROVALS
        .lock()
        .remove(&approval_key(session_id, tool, args))
        .map(|entry| (entry.approval_id, entry.receiver))
}

/// Drop every early prompt that was not consumed by a gate. Called after a
/// turn and on abort so a prompt whose call never made it into the final turn
/// cannot linger for the full approval timeout.
pub fn cancel_prestarted_approvals(session_id: &str) {
    let prefix = format!("{session_id}\u{0}");
    let entries: Vec<(String, PrestartedApproval)> = {
        let mut map = PRESTARTED_APPROVALS.lock();
        let keys: Vec<String> = map
            .keys()
            .filter(|key| key.starts_with(&prefix))
            .cloned()
            .collect();
        keys.into_iter()
            .filter_map(|key| map.remove(&key).map(|entry| (key, entry)))
            .collect()
    };
    for (_, entry) in entries {
        let cancelled = PENDING_APPROVALS.lock().remove(&entry.approval_id);
        if cancelled.is_some() {
            crate::event_bus::session_event(
                session_id,
                "session.tool.approval_resolved",
                serde_json::json!({ "approval_id": entry.approval_id, "approved": false }),
            );
        }
    }
}

fn rule_resources(tool: &str, args: &serde_json::Value, sandbox_root: &str) -> Vec<String> {
    let mut out = vec![tool.to_string()];
    if let Some(cmd) = args.get("command").and_then(|c| c.as_str()) {
        out.push(cmd.to_string());
    }
    if tool == "remote" {
        if let Some(server) = args.get("server").and_then(|s| s.as_str()) {
            out.push(server.to_string());
        }
    }
    if tool == "env" {
        if let Some(key) = args.get("key").and_then(|k| k.as_str()) {
            out.push(key.to_string());
        }
    }
    // A note names a file in its own field, not in `path`; expose it so a saved
    // rule can target one file's notes.
    if tool == "vanta_note" {
        if let Some(file) = args.get("file").and_then(|f| f.as_str()) {
            out.push(file.to_string());
            out.push(resolve_path(sandbox_root, file));
        }
    }
    // A saved browser rule can name a host or origin, e.g. deny `example.com`.
    // The page URL is not in the arguments for later actions, so this applies to
    // `browser_open`; once a window is open the tool name itself is the rule.
    if matches!(tool, "browser_open" | "mcp_configure") {
        if let Some(raw) = args.get("url").and_then(|u| u.as_str()) {
            if let Ok(parsed) = url::Url::parse(raw) {
                if let Some(host) = parsed.host_str() {
                    out.push(host.to_string());
                }
                out.push(parsed.origin().ascii_serialization());
            }
        }
    }
    for p in tool_paths(args) {
        out.push(p.clone());
        out.push(resolve_path(sandbox_root, &p));
    }
    out.dedup();
    out
}

/// Classify a non-command tool call. `CommandRisk` is reused for tools so the
/// frontend renders one risk vocabulary.
pub fn classify_tool_call(
    tool: &str,
    args: &serde_json::Value,
    sandbox_root: &str,
) -> (crate::db::chat::CommandRisk, String) {
    if tool == "run_command" {
        let command = args.get("command").and_then(|c| c.as_str()).unwrap_or("");
        let (risk, reason) =
            crate::db::chat::classify_agent_command_in_sandbox(command, sandbox_root);
        // The sandbox classifier's reasons are `&'static str`, so they cannot
        // name the offending token. Name it here: the agent only fixes what
        // the error identifies, and the router's copy of this classifier
        // already phrases it this way.
        if risk == crate::db::chat::CommandRisk::Blocked {
            if let Some(token) = crate::router::command_path_tokens(command)
                .into_iter()
                .find(|token| {
                    token.starts_with('~') || crate::router::escapes_root(token, sandbox_root)
                })
            {
                return (
                    risk,
                    format!(
                        "{reason} (token '{token}'); token '{token}' looks like a path \
                         outside the project root — in Pilot mode run one simple \
                         project-scoped command at a time, without chaining or redirection"
                    ),
                );
            }
        }
        return (risk, reason.to_string());
    }
    if tool == "code_mode" {
        return (
            crate::db::chat::CommandRisk::Confirm,
            "runs a multi-step script that can read, write and execute commands".to_string(),
        );
    }
    if tool == "remote" {
        let op = args.get("op").and_then(|v| v.as_str()).unwrap_or("servers");
        return if op == "servers" {
            (
                crate::db::chat::CommandRisk::Safe,
                "lists configured remote servers without connecting".to_string(),
            )
        } else {
            (
                crate::db::chat::CommandRisk::Confirm,
                "connects to a remote server and can run commands there".to_string(),
            )
        };
    }
    if tool == "env" {
        return (
            crate::db::chat::CommandRisk::Safe,
            "lists environment key names and filled/empty status; values stay hidden".to_string(),
        );
    }
    if tool == "schedule_task" {
        let op = args.get("op").and_then(|v| v.as_str()).unwrap_or("list");
        return if op == "list" {
            (
                crate::db::chat::CommandRisk::Safe,
                "lists project scheduled tasks".to_string(),
            )
        } else {
            (
                crate::db::chat::CommandRisk::Confirm,
                "creates, modifies, or triggers scheduled project tasks".to_string(),
            )
        };
    }
    if tool == "diagram" {
        let op = args.get("op").and_then(|v| v.as_str()).unwrap_or("create");
        return if matches!(op, "introspect" | "get" | "list") {
            (
                crate::db::chat::CommandRisk::Safe,
                "reads a database schema or a saved diagram".to_string(),
            )
        } else {
            (
                crate::db::chat::CommandRisk::Confirm,
                "draws a diagram and saves it as an artifact".to_string(),
            )
        };
    }
    if tool == "connector_call" {
        return (
            crate::db::chat::CommandRisk::Confirm,
            "calls an external connector service using stored credentials".to_string(),
        );
    }
    if tool == "github" {
        let op = crate::scm::github_tools::github_op(args);
        return if crate::scm::github_tools::github_op_is_read(&op) {
            (
                crate::db::chat::CommandRisk::Safe,
                "reads GitHub pull requests using the connected account".to_string(),
            )
        } else {
            (
                crate::db::chat::CommandRisk::Confirm,
                "writes to GitHub (open, review, comment or merge a pull request)".to_string(),
            )
        };
    }
    if tool == "component_save" {
        return (
            crate::db::chat::CommandRisk::Safe,
            "writes one file of a UI component under components/ (not wired into the app)"
                .to_string(),
        );
    }
    if tool == "prototype.patch.apply" {
        return (
            crate::db::chat::CommandRisk::Confirm,
            "applies a prototype plan to a component source file (a recoverable backup is kept)"
                .to_string(),
        );
    }
    if tool == "prototype_save" {
        return (
            crate::db::chat::CommandRisk::Safe,
            "writes a self-contained prototype under .haru/prototypes (not production files)"
                .to_string(),
        );
    }
    if FILE_MUTATION_TOOLS.contains(&tool) {
        return (
            crate::db::chat::CommandRisk::Confirm,
            "file modification requires explicit approval".to_string(),
        );
    }
    if tool == "mcp_configure" {
        return (
            crate::db::chat::CommandRisk::Confirm,
            "adds a hosted server to HARU’s global MCP configuration".to_string(),
        );
    }
    if tool.starts_with("mcp__") {
        return (
            crate::db::chat::CommandRisk::Confirm,
            "MCP tool calls can touch anything; explicit approval required".to_string(),
        );
    }
    if READ_ONLY_TOOLS.contains(&tool) {
        return (
            crate::db::chat::CommandRisk::Safe,
            "read-only tool".to_string(),
        );
    }
    // The agent browser is a separate, capability-less webview: its page cannot
    // invoke HARU commands, read the workspace or reach the app database. Driving
    // it is closer to `search_web` than to `run_command`, so it is safe; the URL
    // it loads is still recorded on the approval event for auditability.
    //
    // `browser_upload` is the exception: it reads project files and hands their
    // bytes to a page that may post them anywhere. That is a data-egress step,
    // not page-driving, so it asks before it runs.
    if tool == "browser_upload" {
        return (
            crate::db::chat::CommandRisk::Confirm,
            "reads project files and pushes their bytes into the agent browser page, which may send them onward"
                .to_string(),
        );
    }
    if tool.starts_with("browser_") {
        return (
            crate::db::chat::CommandRisk::Safe,
            "drives HARU's isolated agent browser (no app or workspace access)".to_string(),
        );
    }
    // Knowledge writes are project-database writes, not sandbox writes. They are
    // named here so the read-only ops stay cheap while `remember`/`write` asks.
    if tool == "vanta_memory" {
        let op = args.get("op").and_then(|v| v.as_str()).unwrap_or("recall");
        return if matches!(
            op.to_ascii_lowercase().as_str(),
            "remember" | "forget" | "feedback"
        ) {
            (
                crate::db::chat::CommandRisk::Confirm,
                "writes the project's Vanta memory store".to_string(),
            )
        } else {
            (
                crate::db::chat::CommandRisk::Safe,
                "reads the project's Vanta memory store".to_string(),
            )
        };
    }
    if tool == "vanta_note" {
        let op = args.get("op").and_then(|v| v.as_str()).unwrap_or("list");
        return if matches!(op, "write" | "retract") {
            (
                crate::db::chat::CommandRisk::Confirm,
                "writes a commit-able note under .vanta/notes and the project database".to_string(),
            )
        } else {
            (
                crate::db::chat::CommandRisk::Safe,
                "reads commit-able Vanta notes".to_string(),
            )
        };
    }
    // Tools that are absent from `READ_ONLY_TOOLS` but still act on the world.
    // They have to be named here: without an arm they would drop through to
    // the "no side effects" fallthrough below and be auto-approved.
    let world_writing = match tool {
        // These spawn more agents rather than touching the sandbox, so every
        // tool the spawned agent decides to call is a second-order effect the
        // user never saw in the arguments.
        "delegate" => Some((
            crate::db::chat::CommandRisk::Confirm,
            "spawns a sub-agent, which runs further tool calls of its own",
        )),
        "delegate_task" => Some((
            crate::db::chat::CommandRisk::Confirm,
            "creates a supervised task and spawns a background worker",
        )),
        "bot_run" => Some((
            crate::db::chat::CommandRisk::Confirm,
            "spawns a persistent bot, which runs further tool calls of its own",
        )),
        "crew_create" => Some((
            crate::db::chat::CommandRisk::Confirm,
            "creates a local Crew member profile that can run agent tasks",
        )),
        "crew_room_create" => Some((
            crate::db::chat::CommandRisk::Confirm,
            "creates a shared Crew room and wakes its member agents to collaborate",
        )),
        "crew_room_post" => Some((
            crate::db::chat::CommandRisk::Confirm,
            "posts to a shared Crew room and may wake Crew members mentioned in it",
        )),
        "crew_room_close" => Some((
            crate::db::chat::CommandRisk::Confirm,
            "closes a Crew room and may remove its temporary Crew member profiles",
        )),
        "crew_message_send" => Some((
            crate::db::chat::CommandRisk::Confirm,
            "sends a Crew message and may wake another Crew member's run",
        )),
        "crew_artifact_create" => Some((
            crate::db::chat::CommandRisk::Confirm,
            "creates a durable Crew artifact in the global Crew database",
        )),
        "crew_group_goal_create" => Some((
            crate::db::chat::CommandRisk::Confirm,
            "creates a Crew group goal for a room",
        )),
        "crew_update" => Some((
            crate::db::chat::CommandRisk::Confirm,
            "updates a local Crew member profile, including its permissions and tool rules",
        )),
        "crew_delete" => Some((
            crate::db::chat::CommandRisk::Confirm,
            "deletes a local Crew member profile; room history and artifacts stay stored",
        )),
        "crew_cancel_task" => Some((
            crate::db::chat::CommandRisk::Confirm,
            "cancels a running Crew task and aborts its session",
        )),
        "crew_retry_task" => Some((
            crate::db::chat::CommandRisk::Confirm,
            "spawns a new Crew run to retry a task",
        )),
        "swarm_dag_execute" => Some((
            crate::db::chat::CommandRisk::Confirm,
            "spawns a whole DAG pipeline of sub-agents, each running further tool calls",
        )),
        // A write, classified as one. `router::bridge::effect_of` is the
        // authority on "does this tool change anything" — it drives claims,
        // capabilities and the declared risk — and it calls this
        // `ToolEffect::Write` (as does `vanta::service::classify_tool`). This
        // gate must not contradict it by reporting `Safe`; the two did, and
        // the disagreement was invisible precisely because both answers were
        // permissive. The writes themselves stay inside this project's own
        // database (pilot_memory, memory_embeddings, knowledge_facts) under a
        // key the run already owns, so the reason has to name that — a user
        // told "read-only tool" would be misled about their own memory store.
        "save_memory_item" => Some((
            crate::db::chat::CommandRisk::Confirm,
            "writes project memory (key/value fact and its search index)",
        )),
        "artifact_create" => Some((
            crate::db::chat::CommandRisk::Confirm,
            "creates a durable artifact in the global artifact registry",
        )),
        "artifact_update" => Some((
            crate::db::chat::CommandRisk::Confirm,
            "updates a durable artifact and appends a new version snapshot",
        )),
        "artifact_patch" => Some((
            crate::db::chat::CommandRisk::Confirm,
            "patches a durable artifact state/source and appends a new version snapshot",
        )),
        "artifact_link" => Some((
            crate::db::chat::CommandRisk::Confirm,
            "links two artifacts and updates the source artifact's references",
        )),
        "artifact_restore" => Some((
            crate::db::chat::CommandRisk::Confirm,
            "restores an artifact from a stored version as a new version",
        )),
        "artifact_execute" => Some((
            crate::db::chat::CommandRisk::Confirm,
            "prepares an artifact sandbox descriptor for the frontend sandboxed iframe (never runs code in the host)",
        )),
        _ => None,
    };
    if let Some((risk, reason)) = world_writing {
        return (risk, reason.to_string());
    }
    // Unknown names hit the `run_tool` fallthrough, which performs no I/O —
    // approving them would be noise. MCP, file and spawning tools are matched
    // above; anything added to the tool set without a rule is a deny by review.
    (
        crate::db::chat::CommandRisk::Safe,
        "no side effects for this tool".to_string(),
    )
}

/// Run every tool call through the permission + risk gate. Blocks on a user
/// approval for `Confirm`-class calls; `Err` means the call must not run.
pub async fn enforce_tool_gate(
    tool: &str,
    args: &serde_json::Value,
    sandbox_root: &str,
    session_id: Option<&str>,
) -> Result<(), String> {
    use crate::agent::permission_store::RuleEffect;

    // 0. Crew guard: policy level, safety floor, path scope and egress for
    //    registered Crew sessions. Non-Crew sessions have no policy and pass
    //    through untouched. This is a second choke point for calls that reach
    //    the gate directly instead of the run loop's Crew guard.
    if let Some(session_id) = session_id {
        if let Some(reason) = crate::agent::bots::crew_tool_gate_reason(session_id, tool, args) {
            return Err(reason);
        }
    }

    // 1. Saved rules. A rule read failure denies (fail closed).
    let mut explicit_allow = false;
    for resource in rule_resources(tool, args, sandbox_root) {
        match crate::agent::permission_store::evaluate_tool_rules(tool, &resource) {
            Ok(RuleEffect::Deny) => {
                return Err(format!(
                    "Blocked by saved permission rule: {} on '{}'",
                    tool, resource
                ));
            }
            Ok(RuleEffect::Allow) => explicit_allow = true,
            Ok(RuleEffect::None) => {}
            Err(e) => {
                return Err(format!(
                    "Denied '{}': permission rules could not be read ({}). Failing closed.",
                    tool, e
                ));
            }
        }
    }

    // 2. Sandbox scope for every path the call names, including the ones the
    //    individual tools historically forgot (apply_patch, edit_lines).
    for path in tool_paths(args) {
        let full = resolve_path(sandbox_root, &path);
        if let Err(e) =
            crate::agent_tools::check_scope(&std::path::PathBuf::from(&full), sandbox_root)
        {
            return Err(format!("Blocked: {} (path: {})", e, path));
        }
    }

    // 3. Risk classification, then the approval round trip.
    let (risk, reason) = classify_tool_call(tool, args, sandbox_root);
    match risk {
        crate::db::chat::CommandRisk::Blocked => Err(format!("Blocked: {}", reason)),
        crate::db::chat::CommandRisk::Confirm if !explicit_allow || tool == "mcp_configure" => {
            // Default is autonomous: run it. The person can turn review on in
            // Settings; that is the only place the policy is decided.
            if !approval_required() {
                return Ok(());
            }
            let resource = rule_resources(tool, args, sandbox_root)
                .into_iter()
                .find(|r| r != tool)
                .unwrap_or_else(|| tool.to_string());
            let preview = if FILE_MUTATION_TOOLS.contains(&tool) {
                file_preview(sandbox_root, args)
            } else {
                None
            };
            let (approval_id, rx) = match take_prestarted_approval(session_id, tool, args) {
                Some(pending) => pending,
                None => {
                    register_approval(session_id, tool, &resource, risk, &reason, args, preview)?
                }
            };
            // A memory write that is not approved is not worth two minutes of a
            // running session; everything else keeps the full window a person
            // needs to read a diff or a command.
            let timeout_ms = knowledge_write_timeout(tool, args).unwrap_or(APPROVAL_TIMEOUT_MS);
            if await_approval_with(rx, timeout_ms).await {
                Ok(())
            } else {
                // The receiver is gone; drop the prompt so the card cannot be
                // clicked after the fact, and tell the UI it is resolved.
                PENDING_APPROVALS.lock().remove(&approval_id);
                publish_approval_resolved(&approval_id, session_id, tool, &resource, false);
                Err(format!(
                    "Denied by user (or no answer within {}s): {} — {}",
                    timeout_ms / 1000,
                    tool,
                    reason
                ))
            }
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn feedback_is_a_knowledge_write_even_with_mixed_case() {
        for op in ["feedback", "Feedback", "FEEDBACK"] {
            let args = serde_json::json!({ "op": op });
            assert!(requires_write_access("vanta_memory", &args));
            assert!(knowledge_write_timeout("vanta_memory", &args).is_some());
        }
    }

    #[test]
    fn early_approval_is_narrow_and_keyed_by_call() {
        assert!(prestart_approval_eligible("write_to_file"));
        assert!(prestart_approval_eligible("run_command"));
        assert!(prestart_approval_eligible("code_mode"));
        assert!(!prestart_approval_eligible("view_file"));
        assert!(!prestart_approval_eligible("browser_click"));
        let args = serde_json::json!({ "path": "src/a.rs" });
        assert_eq!(
            approval_key("s1", "write_to_file", &args),
            approval_key("s1", "write_to_file", &args)
        );
        assert_ne!(
            approval_key("s1", "write_to_file", &args),
            approval_key("s2", "write_to_file", &args)
        );
    }

    #[test]
    fn read_tools_never_register_an_early_approval() {
        let session = format!("test-early-read-{}", uuid::Uuid::new_v4());
        assert!(!prestart_mutation_approval(
            &session,
            "view_file",
            &serde_json::json!({ "path": "src/a.rs" }),
            "/tmp/project"
        ));
    }

    #[test]
    fn wildcard_basics() {
        assert!(wildcard_match("view_file", "view_file"));
        assert!(wildcard_match("view_*", "view_file"));
        assert!(wildcard_match("*", "anything"));
        assert!(!wildcard_match("view_file", "edit_lines"));
        assert!(wildcard_match("v?ew_file", "view_file"));
        assert!(wildcard_match("v?ew_file", "vwew_file"));
        assert!(wildcard_match("git clean*", "GIT CLEAN -fd"));
        assert!(!wildcard_match("git clean*", "git status"));
        assert!(wildcard_match("*", ""));
    }

    #[test]
    fn read_only_tools_are_safe() {
        for tool in [
            "view_file",
            "list_dir",
            "grep_search",
            "git_status",
            "git_diff",
            "graph_search",
            "memory_graph",
            "check_diagnostics",
            "lsp_definition",
            "lsp_references",
            "lsp_hover",
            "lsp_document_symbols",
            "quality.check",
        ] {
            let (risk, reason) = classify_tool_call(tool, &serde_json::json!({}), "/tmp/project");
            assert_eq!(risk, crate::db::chat::CommandRisk::Safe, "{}", tool);
            assert_eq!(reason, "read-only tool", "{}", tool);
        }
    }

    #[test]
    fn quality_check_needs_no_write_access() {
        assert!(is_read_only_tool("quality.check"));
        for args in [
            serde_json::json!({}),
            serde_json::json!({ "scope": "project" }),
            serde_json::json!({ "paths": ["src/a.rs"] }),
        ] {
            assert!(
                !requires_write_access("quality.check", &args),
                "quality.check must run in plan mode: {args}"
            );
        }
        // The baseline command is a different tool and is not classified here.
        assert!(requires_write_access(
            "quality_baseline_update",
            &serde_json::json!({})
        ));
    }

    #[test]
    fn write_access_is_one_answer_across_tool_families() {
        // Reads never need write access, whatever the family.
        for tool in [
            "view_file",
            "lsp_definition",
            "git_status",
            "memory_search",
            "world_status",
            "browser_click",
            "prototype.context",
            "quality.check",
        ] {
            assert!(
                !requires_write_access(tool, &serde_json::json!({})),
                "{tool}"
            );
        }
        // MCP, Code Mode, commands, delegation and file edits do.
        for tool in [
            "mcp__filesystem__write_file",
            "code_mode",
            "run_command",
            "delegate",
            "delegate_task",
            "bot_run",
            "swarm_dag_execute",
            "write_to_file",
            "apply_patch",
            "save_memory_item",
            "browser_upload",
            "mcp_configure",
        ] {
            assert!(
                requires_write_access(tool, &serde_json::json!({})),
                "{tool}"
            );
        }
        // One name, two effects: the op decides.
        assert!(!requires_write_access(
            "vanta_memory",
            &serde_json::json!({ "op": "recall" })
        ));
        assert!(requires_write_access(
            "vanta_memory",
            &serde_json::json!({ "op": "remember" })
        ));
        assert!(!requires_write_access(
            "vanta_note",
            &serde_json::json!({ "op": "list" })
        ));
        assert!(requires_write_access(
            "vanta_note",
            &serde_json::json!({ "op": "write" })
        ));
        assert!(!requires_write_access(
            "remote",
            &serde_json::json!({ "op": "servers" })
        ));
        assert!(requires_write_access(
            "remote",
            &serde_json::json!({ "op": "exec" })
        ));
    }

    #[test]
    fn code_mode_requires_one_approval_for_the_script() {
        let (risk, reason) = classify_tool_call(
            "code_mode",
            &serde_json::json!({ "code": "console.log(1)" }),
            "/tmp/p",
        );
        assert_eq!(risk, crate::db::chat::CommandRisk::Confirm);
        assert!(reason.contains("multi-step"), "{reason}");
        assert_eq!(
            code_mode_preview(&serde_json::json!({
                "language": "js",
                "code": "await haru.read('a.rs')"
            }))
            .unwrap_or_default(),
            "--- js script ---\nawait haru.read('a.rs')"
        );
    }

    #[test]
    fn file_mutation_requires_approval() {
        for tool in FILE_MUTATION_TOOLS {
            let (risk, reason) =
                classify_tool_call(tool, &serde_json::json!({ "path": "src/a.rs" }), "/tmp/p");
            assert_eq!(risk, crate::db::chat::CommandRisk::Confirm, "{}", tool);
            assert!(!reason.is_empty());
        }
    }

    #[test]
    fn mcp_tools_require_approval() {
        let (risk, _) = classify_tool_call(
            "mcp__filesystem__write_file",
            &serde_json::json!({ "path": "x" }),
            "/tmp/p",
        );
        assert_eq!(risk, crate::db::chat::CommandRisk::Confirm);
    }

    #[test]
    fn agent_spawning_tools_require_approval() {
        for tool in ["delegate", "delegate_task", "bot_run", "swarm_dag_execute"] {
            let (risk, reason) = classify_tool_call(tool, &serde_json::json!({}), "/tmp/p");
            assert_eq!(risk, crate::db::chat::CommandRisk::Confirm, "{}", tool);
            assert!(!reason.is_empty(), "{}", tool);
        }
    }

    #[test]
    fn crew_tools_classify_reads_as_safe_and_writes_as_confirm() {
        for tool in ["crew_list", "crew_tasks"] {
            assert!(is_read_only_tool(tool), "{tool}");
            let (risk, reason) = classify_tool_call(tool, &serde_json::json!({}), "/tmp/p");
            assert_eq!(risk, crate::db::chat::CommandRisk::Safe, "{tool}");
            assert_eq!(reason, "read-only tool", "{tool}");
            assert!(
                !requires_write_access(tool, &serde_json::json!({})),
                "{tool} must not need write access"
            );
        }
        for tool in [
            "crew_create",
            "crew_update",
            "crew_cancel_task",
            "crew_retry_task",
        ] {
            assert!(!is_read_only_tool(tool), "{tool}");
            assert!(
                requires_write_access(tool, &serde_json::json!({})),
                "{tool} must need write access"
            );
            let (risk, reason) = classify_tool_call(tool, &serde_json::json!({}), "/tmp/p");
            assert_eq!(risk, crate::db::chat::CommandRisk::Confirm, "{tool}");
            assert!(!reason.is_empty(), "{tool}");
        }
    }

    #[test]
    fn connector_tools_classify_list_as_safe_and_call_as_confirm() {
        let args = serde_json::json!({});
        assert!(is_read_only_tool("connector_list"));
        let (risk, reason) = classify_tool_call("connector_list", &args, "/tmp/p");
        assert_eq!(risk, crate::db::chat::CommandRisk::Safe);
        assert_eq!(reason, "read-only tool");
        assert!(!requires_write_access("connector_list", &args));

        assert!(!is_read_only_tool("connector_call"));
        assert!(requires_write_access("connector_call", &args));
        let call_args = serde_json::json!({
            "connector_id": "conn-1",
            "action": "create_issue",
            "params": { "title": "Hello" }
        });
        let (risk, reason) = classify_tool_call("connector_call", &call_args, "/tmp/p");
        assert_eq!(risk, crate::db::chat::CommandRisk::Confirm);
        assert!(reason.contains("connector"), "{reason}");
        assert_ne!(reason, "no side effects for this tool");
    }

    #[test]
    fn artifact_tools_classify_reads_safe_and_writes_confirm() {
        for tool in ["artifact_inspect", "artifact_list", "artifact_export"] {
            assert!(is_read_only_tool(tool), "{tool}");
            let (risk, reason) = classify_tool_call(tool, &serde_json::json!({}), "/tmp/p");
            assert_eq!(risk, crate::db::chat::CommandRisk::Safe, "{tool}");
            assert_eq!(reason, "read-only tool", "{tool}");
            assert!(
                !requires_write_access(tool, &serde_json::json!({})),
                "{tool}"
            );
        }
        for tool in [
            "artifact_create",
            "artifact_update",
            "artifact_patch",
            "artifact_link",
            "artifact_restore",
            "artifact_execute",
        ] {
            assert!(!is_read_only_tool(tool), "{tool}");
            assert!(
                requires_write_access(tool, &serde_json::json!({})),
                "{tool}"
            );
            let (risk, reason) = classify_tool_call(tool, &serde_json::json!({}), "/tmp/p");
            assert_eq!(risk, crate::db::chat::CommandRisk::Confirm, "{tool}");
            assert!(!reason.is_empty(), "{tool}");
            assert_ne!(reason, "read-only tool", "{tool}");
        }
    }

    #[test]
    fn memory_write_requires_approval_and_is_never_reported_as_read_only() {
        // This arm used to answer `Safe`, which contradicted
        // `router::bridge::effect_of`'s `ToolEffect::Write` and let a state
        // change through the gate unapproved. `router::bridge` now pins the two
        // subsystems together; this half keeps the gate's own answer honest
        // about the fact that it writes.
        let (risk, reason) = classify_tool_call(
            "save_memory_item",
            &serde_json::json!({ "key": "k" }),
            "/tmp/p",
        );
        assert_eq!(risk, crate::db::chat::CommandRisk::Confirm);
        // It writes; the reason must not pretend otherwise.
        assert_ne!(reason, "read-only tool");
        assert_ne!(reason, "no side effects for this tool");
    }

    #[test]
    fn only_optional_knowledge_writes_get_the_short_approval_window() {
        assert_eq!(
            knowledge_write_timeout("save_memory_item", &serde_json::json!({})),
            Some(15_000)
        );
        assert_eq!(
            knowledge_write_timeout(
                "vanta_memory",
                &serde_json::json!({ "op": "remember", "text": "x" })
            ),
            Some(15_000)
        );
        assert_eq!(
            knowledge_write_timeout("vanta_memory", &serde_json::json!({ "op": "recall" })),
            None,
            "reads never reach the approval gate anyway"
        );
        assert_eq!(
            knowledge_write_timeout("vanta_note", &serde_json::json!({ "op": "write" })),
            None,
            "a repo file keeps the full window"
        );
        assert_eq!(
            knowledge_write_timeout("apply_patch", &serde_json::json!({ "path": "a" })),
            None
        );
        assert!(KNOWLEDGE_APPROVAL_TIMEOUT_MS < APPROVAL_TIMEOUT_MS);
    }

    #[test]
    fn blocked_command_stays_blocked_through_the_gate_classifier() {
        let (risk, _) = classify_tool_call(
            "run_command",
            &serde_json::json!({ "command": "git reset --hard HEAD~3" }),
            "/tmp/p",
        );
        assert_eq!(risk, crate::db::chat::CommandRisk::Blocked);
    }

    #[test]
    fn diagnostics_command_with_switches_and_redirection_is_not_blocked() {
        // The exact live command that Pilot rejected as an outside path:
        // `/FI` switches, a quoted filter, `&` chaining and `2>&1` are not
        // paths, and the bare program names are not either.
        let command = "tasklist /FI \"IMAGENAME eq java.exe\" & tasklist /FI \"IMAGENAME eq node.exe\" & echo ---ADB--- & adb devices 2>&1 & echo ---JAVA--- & java -version 2>&1 & echo ---JAVA--- & node -v & npm -v";
        let (risk, reason) = classify_tool_call(
            "run_command",
            &serde_json::json!({ "command": command }),
            "/work/proj",
        );
        assert_eq!(risk, crate::db::chat::CommandRisk::Safe, "{reason}");
        assert!(!reason.contains("outside the project"), "{reason}");
    }

    #[test]
    fn blocked_outside_path_names_the_token_and_the_pilot_hint() {
        let (risk, reason) = classify_tool_call(
            "run_command",
            &serde_json::json!({ "command": "rm -rf /etc/haru" }),
            "/work/proj",
        );
        assert_eq!(risk, crate::db::chat::CommandRisk::Blocked, "{reason}");
        assert!(reason.contains("'/etc/haru'"), "{reason}");
        assert!(
            reason.contains("one simple project-scoped command"),
            "{reason}"
        );
    }

    #[test]
    fn confirm_command_stays_confirm() {
        let (risk, _) = classify_tool_call(
            "run_command",
            &serde_json::json!({ "command": "git push origin main" }),
            "/tmp/p",
        );
        assert_eq!(risk, crate::db::chat::CommandRisk::Confirm);
    }

    #[test]
    fn rule_resources_cover_path_and_command() {
        let res = rule_resources(
            "apply_patch",
            &serde_json::json!({ "path": "src/a.rs" }),
            "/tmp/p",
        );
        assert!(res.contains(&"apply_patch".to_string()));
        assert!(res.contains(&"src/a.rs".to_string()));

        let res = rule_resources(
            "run_command",
            &serde_json::json!({ "command": "ls -la" }),
            "/tmp/p",
        );
        assert!(res.contains(&"ls -la".to_string()));
    }

    #[test]
    fn vanta_knowledge_reads_are_safe_and_writes_ask() {
        let (risk, _) = classify_tool_call(
            "vanta_memory",
            &serde_json::json!({ "op": "recall" }),
            "/tmp/p",
        );
        assert_eq!(risk, crate::db::chat::CommandRisk::Safe);
        let (risk, reason) = classify_tool_call(
            "vanta_memory",
            &serde_json::json!({ "op": "remember", "text": "x" }),
            "/tmp/p",
        );
        assert_eq!(risk, crate::db::chat::CommandRisk::Confirm);
        assert!(reason.contains("memory"));

        let (risk, _) =
            classify_tool_call("vanta_note", &serde_json::json!({ "op": "list" }), "/tmp/p");
        assert_eq!(risk, crate::db::chat::CommandRisk::Safe);
        let (risk, reason) = classify_tool_call(
            "vanta_note",
            &serde_json::json!({ "op": "write", "file": "src/a.rs", "body": "x" }),
            "/tmp/p",
        );
        assert_eq!(risk, crate::db::chat::CommandRisk::Confirm);
        assert!(reason.contains("note"));
    }

    #[test]
    fn browser_open_exposes_its_host_and_origin_to_rules() {
        let res = rule_resources(
            "browser_open",
            &serde_json::json!({ "url": "https://example.com/a?b=1" }),
            "/tmp/p",
        );
        assert!(res.contains(&"example.com".to_string()));
        assert!(res.contains(&"https://example.com".to_string()));
        // A later action has no URL argument, so only the tool name is a resource.
        let res = rule_resources("browser_click", &serde_json::json!({}), "/tmp/p");
        assert_eq!(res, vec!["browser_click".to_string()]);
    }

    #[test]
    fn browser_upload_asks_but_dialogs_and_frames_do_not() {
        let args = serde_json::json!({ "paths": ["assets/a.png"] });
        let (risk, reason) = classify_tool_call("browser_upload", &args, "/tmp/p");
        assert_eq!(risk, crate::db::chat::CommandRisk::Confirm);
        assert!(reason.contains("project files"), "{reason}");
        assert!(
            !is_read_only_tool("browser_upload"),
            "an upload reads the workspace and hands bytes to a page"
        );
        // Its paths are exposed to rules and the scope check.
        let resources = rule_resources("browser_upload", &args, "/tmp/p");
        assert!(resources.contains(&"assets/a.png".to_string()));

        for tool in ["browser_dialog", "browser_frames", "browser_click"] {
            let (risk, reason) = classify_tool_call(tool, &serde_json::json!({}), "/tmp/p");
            assert_eq!(risk, crate::db::chat::CommandRisk::Safe, "{tool}");
            assert!(reason.contains("agent browser"), "{tool}: {reason}");
        }
    }

    #[tokio::test]
    async fn approval_gate_denies_on_timeout() {
        let (tx, rx) = oneshot::channel::<bool>();
        // Sender kept alive but never used: the gate must time out denied.
        assert!(!await_approval_with(rx, 10).await);
        drop(tx);
    }

    #[tokio::test]
    async fn approval_gate_accepts_explicit_approval() {
        let (tx, rx) = oneshot::channel::<bool>();
        tx.send(true).expect("send");
        assert!(await_approval_with(rx, 1_000).await);
    }

    #[tokio::test]
    async fn approval_gate_denies_on_dropped_sender() {
        let (tx, rx) = oneshot::channel::<bool>();
        drop(tx);
        assert!(!await_approval_with(rx, 1_000).await);
    }

    #[test]
    fn responding_to_unknown_approval_errors() {
        assert!(respond_approval("s1", "no-such-approval", true).is_err());
    }

    #[test]
    fn scope_rejects_traversal_and_foreign_absolute_paths() {
        let root = std::env::temp_dir().join(format!("haru-scope-{}", uuid::Uuid::new_v4()));
        let inner = root.join("project");
        std::fs::create_dir_all(inner.join("src")).expect("create sandbox");
        let root_s = inner.to_string_lossy().to_string();

        assert!(crate::agent_tools::check_scope(
            &std::path::PathBuf::from(format!("{}/src", root_s)),
            &root_s
        )
        .is_ok());
        // `..` traversal out of the project.
        assert!(crate::agent_tools::check_scope(
            &std::path::PathBuf::from(format!("{}/../outside.txt", root_s)),
            &root_s
        )
        .is_err());
        // Absolute path in a sibling directory.
        let sibling = root.join("other").join("secrets.txt");
        assert!(crate::agent_tools::check_scope(&sibling, &root_s).is_err());
        // A path that does not exist yet, outside the root.
        assert!(crate::agent_tools::check_scope(
            &std::path::PathBuf::from(format!("{}/../../nope/new.rs", root_s)),
            &root_s
        )
        .is_err());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(windows)]
    #[test]
    fn scope_accepts_windows_case_differences_inside_the_root() {
        let root = std::env::temp_dir().join(format!("HaruScope{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(root.join("Src")).expect("create sandbox");
        let root_s = root.to_string_lossy().to_string();
        let recased = format!("{}\\src\\a.rs", root_s.to_lowercase());
        assert!(
            crate::agent_tools::check_scope(&std::path::PathBuf::from(recased), &root_s).is_ok()
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
