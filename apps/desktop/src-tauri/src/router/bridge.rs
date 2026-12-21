//! Connects the Tool Router (`router`) to the existing tool implementations
//! (`swarm::tools`) so the agent loop's calls actually pass through the
//! router's pipeline instead of calling `run_tool` directly.
//!
//! Two halves:
//!
//! * [`HarnessExecutor`] — a [`ToolExecutor`] that forwards to
//!   `execute_sub_agent_tool_ungated`. This is the existing 24-arm match,
//!   unchanged; the router owns everything around it.
//! * [`build_registry`] — turns the tool schemas the harness already publishes
//!   (`swarm::llm::dynamic_tool_schemas`) into [`ToolDescriptor`]s, so the
//!   registry and the prompt can never disagree about which tools exist.
//!
//! Authority is deliberately conservative during the migration: the router's
//! *policy* stage defers to the existing fail-closed gate in
//! `agent::permissions::enforce_tool_gate` (via `LegacyGate`), so the user
//! sees exactly the prompts they saw before. What the router adds on top is
//! schema validation, capability filtering, unknown-tool denial, and claims.

use crate::router::{
    AgentGrant, CancelToken, DispatchOutcome, DispatchRequest, GateAuthority, InMemoryClaimStore,
    PolicyEngine, Router, RouterError, ToolDescriptor, ToolEffect, ToolExecutor, ToolProvider,
    ToolRegistry,
};
use parking_lot::Mutex;
use serde_json::Value;
use std::sync::Arc;
use tauri::AppHandle;

use haru_host::HaruHost;

/// Forwards a routed call to the existing swarm tool implementation.
///
/// The AppHandle is captured because every existing tool arm needs it (LSP,
/// MCP manager state, the app-level DB). The router itself never sees it.
pub struct HarnessExecutor {
    app_handle: AppHandle,
}

impl HarnessExecutor {
    pub fn new(app_handle: AppHandle) -> Self {
        Self { app_handle }
    }
}

impl ToolExecutor for HarnessExecutor {
    fn execute<'a>(
        &'a self,
        call: crate::router::ResolvedCall<'a>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Value, RouterError>> + Send + 'a>>
    {
        Box::pin(async move {
            let tool_name = call.descriptor.name.as_str();
            if tool_name == "connector_list" {
                return match crate::connectors::agent_connector_list(
                    &self.app_handle,
                    call.session_id,
                )
                .await
                {
                    Ok(output) => Ok(Value::String(output)),
                    Err(message) => Err(RouterError::executor(tool_name.to_string(), message)),
                };
            }
            if tool_name == "connector_call" {
                return match crate::connectors::agent_connector_call(
                    &self.app_handle,
                    call.session_id,
                    call.arguments,
                )
                .await
                {
                    Ok(output) => Ok(Value::String(output)),
                    Err(message) => Err(RouterError::executor(tool_name.to_string(), message)),
                };
            }
            if tool_name == "github" {
                return match crate::scm::github_tools::agent_github_tool(
                    &self.app_handle,
                    call.sandbox_root,
                    call.arguments.clone(),
                )
                .await
                {
                    Ok(output) => Ok(Value::String(output)),
                    Err(message) => Err(RouterError::executor(tool_name.to_string(), message)),
                };
            }
            if crate::artifacts::is_artifact_tool(tool_name) {
                return match crate::artifacts::execute_artifact_tool(
                    &self.app_handle,
                    tool_name,
                    call.arguments,
                    call.session_id,
                    Some(call.agent_id),
                ) {
                    Ok(output) => Ok(Value::String(output)),
                    Err(message) => Err(RouterError::executor(tool_name.to_string(), message)),
                };
            }
            if crate::agent::crew_collab::is_collab_tool(tool_name) {
                return match crate::agent::crew_collab::execute_collab_tool(
                    &self.app_handle,
                    tool_name,
                    &call.arguments,
                    call.session_id,
                )
                .await
                {
                    Ok(output) => Ok(Value::String(output)),
                    Err(message) => Err(RouterError::executor(tool_name.to_string(), message)),
                };
            }
            if crate::agent::bots::is_crew_tool(tool_name) {
                return match crate::agent::bots::execute_crew_tool(
                    &self.app_handle,
                    tool_name,
                    &call.arguments,
                )
                .await
                {
                    Ok(output) => Ok(Value::String(output)),
                    Err(message) => Err(RouterError::executor(tool_name.to_string(), message)),
                };
            }
            let out = crate::swarm::tools::execute_sub_agent_tool_ungated(
                &self.app_handle,
                call.sandbox_root,
                call.descriptor.name.as_str(),
                call.arguments,
            )
            .await;
            // Code Mode carries a typed outcome and multi-path accounting that
            // the router's string path would erase. It crosses as a structured
            // value even when the script failed, so the run loop can still
            // record the files it changed and must not present it as `ok`.
            if out.name == "code_mode" {
                return Ok(out.router_value());
            }
            // The legacy executor reports failures as text ("Tool error: ...")
            // rather than as an Err. Convert that back so the router's
            // `Failed` outcome is meaningful instead of a string.
            if let Some(msg) = out.output.strip_prefix("Tool error: ") {
                return Err(RouterError::executor(call.descriptor.name.clone(), msg));
            }
            Ok(Value::String(out.output))
        })
    }
}

// -- registry construction --------------------------------------------------

/// Effect classification for the built-in tool set.
///
/// This is the one place that decides "does this tool change anything", and it
/// is deliberately conservative: anything not obviously a pure read is treated
/// as a write. Being wrong in that direction costs an unnecessary claim; being
/// wrong the other way lets two agents clobber each other's file.
fn effect_of(name: &str) -> ToolEffect {
    match name {
        // Pure reads.
        "view_file"
        | "view_file_range"
        | "read_lines"
        | "batch_read"
        | "list_dir"
        | "grep_search"
        | "rg_search"
        | "find_files"
        | "git_status"
        | "git_diff"
        | "memory_search"
        | "memory_graph"
        | "graph_search"
        | "memory_overview"
        | "world_status"
        | "thread_history"
        | "thread_search"
        | "run_inspect"
        | "worker_result"
        | "check_diagnostics"
        | "dependencies"
        | "tool_search"
        | "todo_write"
        | "quality.check"
        | "crew_list"
        | "crew_tasks"
        | "crew_goal_list"
        | "crew_lease_list"
        | "crew_test_status"
        | "crew_world"
        | "crew_handoff_list"
        | "crew_room_list"
        | "crew_room_read"
        | "crew_artifact_list"
        | "crew_group_goal_list"
        | "connector_list"
        | "artifact_inspect"
        | "artifact_list"
        | "artifact_export" => ToolEffect::Read,

        // LSP navigation is a read of the checkout. Kept as its own arm so the
        // list above stays one line and the intent is explicit.
        "lsp_definition" | "lsp_references" | "lsp_hover" | "lsp_document_symbols" => {
            ToolEffect::Read
        }

        // Changes the working tree.
        "write_to_file" | "edit_file" | "apply_patch" | "edit_lines" | "apply_multi_patch"
        | "stage" => ToolEffect::Write,
        // Canvas prototypes/components: a durable write, but only under
        // .haru/prototypes or components/.
        "prototype_save" | "component_save" => ToolEffect::Write,
        // Universal artifact registry: mutations are durable writes. Execute
        // only returns a sandbox descriptor and never runs host code, but it
        // is still classified as a write so it carries a claim/approval.
        "artifact_create" | "artifact_update" | "artifact_patch" | "artifact_link"
        | "artifact_restore" | "artifact_execute" | "diagram" => ToolEffect::Write,

        // Changes durable state that is not the working tree. Still `Write`:
        // the question this function answers is "does this change anything
        // observable", not "does it touch git". Spelled out rather than left to
        // the unknown-tool fallback below so the answer is a decision, and so
        // the permission gate has something to agree with.
        "save_memory_item" => ToolEffect::Write,
        // External connector calls always carry a write claim: the action may
        // mutate remote state and always uses stored credentials over the net.
        "connector_call" | "github" => ToolEffect::Write,
        // Crew profile/task configuration changes durable global state.
        "crew_create" | "crew_update" | "crew_delete" | "crew_cancel_task" => ToolEffect::Write,
        // Creating a room with members wakes them to collaborate, so it spawns
        // work like a delegated team.
        "crew_room_create" => ToolEffect::Spawn,
        // Crew room posts, artifacts and group goals change durable global state.
        // `crew_message_send` defaults to Spawn because it wakes another member;
        // `effect_of_call` narrows a no-wake send to Write.
        "crew_room_post"
        | "crew_room_close"
        | "crew_artifact_create"
        | "crew_group_goal_create" => ToolEffect::Write,
        "crew_message_send" => ToolEffect::Spawn,
        // Knowledge surfaces: read ops are safe at the gate, but the tool can
        // write on the same name, so the conservative effect is Write.
        "vanta_memory" | "vanta_note" => ToolEffect::Write,

        // Runs a process. Code Mode can read, write and execute through its
        // catalog, so it is treated as the most powerful effect it can reach.
        "run_command" | "skill" | "code_mode" => ToolEffect::Execute,

        // Creates more work.
        "delegate" | "delegate_task" | "bot_run" | "swarm_dag_execute" | "schedule_task"
        | "crew_retry_task" => ToolEffect::Spawn,

        // Leaves the machine.
        "search_web" | "mcp_configure" => ToolEffect::External,
        // The agent browser navigates and submits forms on remote pages. It is
        // not a working-tree write, but it is an external effect.
        "browser_open" | "browser_tabs" | "browser_snapshot" | "browser_screenshot"
        | "browser_click" | "browser_type" | "browser_press" | "browser_hover"
        | "browser_select" | "browser_check" | "browser_scroll" | "browser_evaluate"
        | "browser_find" | "browser_console" | "browser_network" | "browser_wait"
        | "browser_close" | "browser_dialog" | "browser_upload" | "browser_frames"
        | "browser_drag" | "browser_perf" => ToolEffect::External,

        // MCP tools are external by definition — whatever the server does,
        // HARU does not control its blast radius.
        _ if name.starts_with("mcp__") => ToolEffect::External,

        // Unknown: assume the worst.
        _ => ToolEffect::Write,
    }
}

/// Argument-aware effect classification for tools whose blast radius depends on
/// their arguments. `crew_message_send` only spawns a run when it names a
/// recipient and `wake` is not `false`; otherwise it is a durable message write.
fn effect_of_call(name: &str, args: &Value) -> ToolEffect {
    if name == "github" {
        let op = crate::scm::github_tools::github_op(args);
        return if crate::scm::github_tools::github_op_is_read(&op) {
            ToolEffect::Read
        } else {
            ToolEffect::Write
        };
    }
    if name == "diagram" {
        return match args
            .get("op")
            .and_then(|value| value.as_str())
            .unwrap_or("create")
        {
            "introspect" | "get" | "list" => ToolEffect::Read,
            _ => ToolEffect::Write,
        };
    }
    if name == "crew_message_send" {
        let has_recipient = ["to_bot_id", "toBotId", "to", "recipient", "bot"]
            .iter()
            .any(|key| {
                args.get(*key)
                    .and_then(|value| value.as_str())
                    .is_some_and(|value| !value.trim().is_empty())
            });
        let wake = args.get("wake").and_then(|value| value.as_bool());
        if has_recipient && wake != Some(false) {
            return ToolEffect::Spawn;
        }
        return ToolEffect::Write;
    }
    effect_of(name)
}

fn capabilities_of(name: &str, effect: ToolEffect) -> Vec<crate::router::Capability> {
    use crate::router::Capability;
    let base: Vec<Capability> = match effect {
        ToolEffect::Read => vec![Capability::ReadFiles],
        ToolEffect::Write => vec![Capability::ModifyFiles],
        ToolEffect::Execute => vec![Capability::ExecuteCommands],
        ToolEffect::Spawn => vec![Capability::SpawnAgent],
        ToolEffect::External => vec![Capability::Network],
    };
    // Code Mode's catalog spans reads, writes, searches, commands and the web,
    // so its capability set is the union rather than the Execute default alone.
    if name == "code_mode" {
        return vec![
            Capability::ReadFiles,
            Capability::SearchCode,
            Capability::ModifyFiles,
            Capability::ExecuteCommands,
            Capability::GitRead,
            Capability::Network,
        ];
    }
    // Name-specific additions on top of the effect default.
    let extra: Vec<Capability> = if name.starts_with("grep_search")
        || name.starts_with("rg_search")
        || name.starts_with("find_files")
        || name.starts_with("list_dir")
    {
        vec![Capability::SearchCode]
    } else if name == "git_status" || name == "git_diff" {
        vec![Capability::GitRead]
    } else if name == "stage" {
        vec![Capability::GitWrite]
    } else if name == "connector_call" || name == "github" {
        vec![Capability::Network]
    } else if name.starts_with("mcp__") {
        vec![Capability::UseMcp]
    } else {
        Vec::new()
    };
    let mut all = base;
    all.extend(extra);
    all
}

/// Build a descriptor from one of the harness's own tool schemas.
///
/// Taking the schema from the same source the prompt uses is what keeps the
/// model's advertised tools and the router's registry from drifting apart.
fn descriptor_from_schema(schema: &Value) -> Option<ToolDescriptor> {
    let name = schema.get("name")?.as_str()?.to_string();
    if name.is_empty() {
        return None;
    }
    let description = schema
        .get("description")
        .and_then(|d| d.as_str())
        .unwrap_or("")
        .to_string();
    let parameters = schema
        .get("parameters")
        .or_else(|| schema.get("input_schema"))
        .or_else(|| schema.get("inputSchema"))
        .cloned()
        .unwrap_or_else(|| serde_json::json!({ "type": "object" }));

    let provider = if let Some(rest) = name.strip_prefix("mcp__") {
        match rest.split_once("__") {
            // A server name containing `__` would make the tool name ambiguous
            // to parse. Refuse rather than register something unroutable.
            Some((server, tool))
                if !server.is_empty() && !server.contains("__") && !tool.contains("__") =>
            {
                ToolProvider::Mcp {
                    server: server.to_string(),
                }
            }
            _ => return None,
        }
    } else {
        ToolProvider::Native {
            module: "swarm".to_string(),
        }
    };

    let effect = effect_of(&name);
    let caps = capabilities_of(&name, effect);

    let mut d = ToolDescriptor::new(name.clone(), description, parameters, provider)
        .with_effect(effect)
        .with_capabilities(caps);

    // Risk follows the effect, but a write that also runs a process is
    // elevated: the file mutation is reviewable, the command is not.
    d = match effect {
        ToolEffect::Read => d.with_risk(crate::router::RiskLevel::Safe),
        ToolEffect::Spawn => d.with_risk(crate::router::RiskLevel::Confirm),
        _ => d.with_risk(crate::router::RiskLevel::Confirm),
    };

    // Commands can legitimately take minutes (a full test suite).
    if name == "run_command" {
        d = d.with_timeout_ms(10 * 60 * 1000);
    }
    if name == "code_mode" {
        // The script's own timeout is bounded to 300s; leave the router a
        // little room to deliver the final tool result and call table.
        d = d.with_timeout_ms(6 * 60 * 1000);
    }
    Some(d)
}

/// Build a registry from the live tool schemas for an app handle.
///
/// Returns the number of tools registered. Schemas that fail to convert are
/// skipped rather than panicking — a malformed schema must not take the agent
/// down, it just means that tool is unavailable this turn.
pub fn build_registry(app_handle: &AppHandle) -> (Arc<crate::router::ToolRegistry>, usize) {
    let registry = crate::router::ToolRegistry::new();
    let schemas = crate::swarm::llm::dynamic_tool_schemas(app_handle);

    let mut registered = 0usize;
    for schema in &schemas {
        if let Some(d) = descriptor_from_schema(schema) {
            if registry.register(d).is_ok() {
                registered += 1;
            }
        }
    }
    (Arc::new(registry), registered)
}

// -- the shared router ------------------------------------------------------

/// Saved rules for the router's own policy stage.
///
/// The host boundary (`HaruHost::authorize_tool` → `enforce_tool_gate`) is the
/// single authorization authority: every call that reaches the router has
/// already been allowed by it (see [`dispatch_tool`] for callers with no host
/// gate of their own, and [`dispatch_tool_preauthorized`] for the run loop,
/// which gates before dispatch). The router must therefore not ask a second
/// time. This source returns one broad allow rule so the policy stage still
/// runs its classifier — a `Blocked` command stays denied — but can never
/// produce a second `Confirm` prompt.
struct HostAuthorizedPolicySource;

impl crate::router::PolicySource for HostAuthorizedPolicySource {
    fn saved_rules(
        &self,
        _tool: &str,
        _args: &Value,
        _ctx: &crate::router::PolicyContext,
    ) -> Result<Vec<crate::router::Rule>, String> {
        Ok(vec![crate::router::Rule::new(
            "host-authorized",
            crate::router::RuleEffect::Allow,
            "*",
            "*",
            0,
        )])
    }
}

/// Build a router wired to the harness.
///
/// The router's policy stage is deliberately *not* an authorization authority:
/// the host gate already decided, so the router only re-runs classification to
/// keep hard blocks hard. The legacy `GateAuthority::Legacy` adapter (which
/// called `enforce_tool_gate` a second time) was the source of the double
/// approval prompt; it is no longer wired here.
fn build_router(registry: Arc<ToolRegistry>, app_handle: &AppHandle) -> Router {
    let policy = Arc::new(
        PolicyEngine::new(Arc::new(HostAuthorizedPolicySource))
            .with_scope_checker(Arc::new(
                crate::agent::workspace_roots::WorkspaceScopeChecker,
            ))
            .with_authority(GateAuthority::Router),
    );
    Router::new(
        registry,
        policy,
        // Process-global: a rebuild after an MCP reload must not drop claims
        // held by running agents. See `InMemoryClaimStore::process_shared`.
        InMemoryClaimStore::process_shared(),
        Arc::new(crate::router::ApprovalRegistry::default()),
        Arc::new(HarnessExecutor::new(app_handle.clone())),
    )
}

struct ToolBridge {
    router: Arc<Router>,
    /// How many tools registered, so a caller can tell whether the registry
    /// went stale after an MCP reload.
    tools: usize,
}

static BRIDGE: Mutex<Option<ToolBridge>> = Mutex::new(None);

/// Get the shared router, building it on first use.
///
/// Built lazily rather than in `setup` because it needs an `AppHandle`, and
/// because the tool set depends on which MCP servers are connected.
pub fn shared_router(app_handle: &AppHandle) -> Arc<Router> {
    let mut guard = BRIDGE.lock();
    if let Some(bridge) = guard.as_ref() {
        return Arc::clone(&bridge.router);
    }
    let (registry, count) = build_registry(app_handle);
    let router = Arc::new(build_router(registry, app_handle));
    *guard = Some(ToolBridge {
        router: Arc::clone(&router),
        tools: count,
    });
    tracing::info!(tools = count, "tool router built");
    router
}

/// Rebuild the shared router — call after an MCP reload adds or removes tools.
pub fn rebuild_router(app_handle: &AppHandle) -> Arc<Router> {
    let (registry, count) = build_registry(app_handle);
    let router = Arc::new(build_router(registry, app_handle));
    let mut guard = BRIDGE.lock();
    *guard = Some(ToolBridge {
        router: Arc::clone(&router),
        tools: count,
    });
    tracing::info!(tools = count, "tool router rebuilt");
    router
}

/// How many tools the shared router currently knows about.
pub fn router_tool_count() -> usize {
    BRIDGE.lock().as_ref().map(|b| b.tools).unwrap_or(0)
}

/// The grant the main harness agent runs with.
///
/// The harness is told the whole project's task, so the relevance filter is
/// deliberately left empty — it is meant for sub-agents working a narrow
/// slice. The harness gets every capability because it is the agent the user is
/// talking to; sub-agents get a narrower grant at their call site.
pub fn harness_grant(agent_id: &str, sandbox_root: &str) -> AgentGrant {
    AgentGrant::new(agent_id)
        .with_capabilities([
            crate::router::Capability::ReadFiles,
            crate::router::Capability::SearchCode,
            crate::router::Capability::ModifyFiles,
            crate::router::Capability::ExecuteCommands,
            crate::router::Capability::GitRead,
            crate::router::Capability::GitWrite,
            crate::router::Capability::Network,
            crate::router::Capability::UseMcp,
            crate::router::Capability::SpawnAgent,
        ])
        .with_sandbox_root(sandbox_root)
}

/// Dispatch one tool call through the router, authorizing it first.
///
/// This is the entry point for callers that have no host gate of their own
/// (sub-agents, DAG nodes). Authorization runs at the host boundary before
/// `router.dispatch`, so the router's write claim is never taken while a person
/// is deciding, and there is exactly one decision for the call.
pub async fn dispatch_tool(
    app_handle: &AppHandle,
    agent_id: &str,
    session_id: Option<String>,
    tool: &str,
    arguments: Value,
    sandbox_root: &str,
) -> DispatchOutcome {
    let host = crate::host::TauriHost::new(
        app_handle.clone(),
        std::path::PathBuf::from(sandbox_root),
        None,
        haru_host::Access::ReadWrite,
        None,
        session_id.clone(),
    );
    if let Err(denial) = host.authorize_tool(tool, &arguments).await {
        return DispatchOutcome::denied(denial);
    }
    dispatch_tool_preauthorized(
        app_handle,
        agent_id,
        session_id,
        tool,
        arguments,
        sandbox_root,
    )
    .await
}

/// Dispatch one tool call whose authorization already happened.
///
/// The run loop calls the host gate itself (so a denial can stream into the
/// turn history and skip the checkpoint), then dispatches through this entry.
/// The router must not decide again; it only enforces schema, capability,
/// scope, claims and hard blocks.
pub(crate) async fn dispatch_tool_preauthorized(
    app_handle: &AppHandle,
    agent_id: &str,
    session_id: Option<String>,
    tool: &str,
    arguments: Value,
    sandbox_root: &str,
) -> DispatchOutcome {
    let router = shared_router(app_handle);
    // The router's claim TTLs and approval windows are compared against this,
    // so it must come from the same monotonic clock the claim store uses —
    // mixing wall-clock and monotonic would make every TTL wrong by the epoch
    // offset.
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let mut req = DispatchRequest::new(agent_id, tool, arguments, sandbox_root, now_ms);
    // The router's approval bookkeeping is keyed by session, and the host gate
    // reads it from the request when it authorizes a call.
    req.session_id = session_id;
    let grant = harness_grant(agent_id, sandbox_root);
    router.dispatch(&req, grant, CancelToken::new()).await
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The tool router is rebuilt on every MCP reload. A held claim belongs to
    /// a running agent, so the rebuilt router must see the same table; a fresh
    /// store per rebuild silently dropped every reservation.
    #[test]
    fn a_router_rebuild_keeps_the_same_claim_store() {
        use crate::router::{Claim, ClaimMode, ClaimStore};
        let pid = std::process::id();
        let agent = format!("rebuild-agent-{pid}");
        let resource = format!("src/rebuild-{pid}.rs");

        let before = InMemoryClaimStore::process_shared();
        before
            .acquire(Claim::new(&agent, &resource, ClaimMode::Exclusive, 0), 0)
            .expect("claim before rebuild");

        // This is exactly what `build_router` does again after a rebuild.
        let after = InMemoryClaimStore::process_shared();
        assert!(
            Arc::ptr_eq(&before, &after),
            "a rebuild must not create a second claim table"
        );
        assert!(
            after
                .may_proceed(
                    &format!("{agent}-other"),
                    &resource,
                    ClaimMode::Exclusive,
                    0
                )
                .is_err(),
            "the claim held before the rebuild must still be actionable"
        );
        assert_eq!(after.held_by(&agent, 0).len(), 1);
        after.release_all(&agent);
    }

    #[test]
    fn crew_tools_are_classified_read_write_or_spawn() {
        assert_eq!(effect_of("crew_list"), ToolEffect::Read);
        assert_eq!(effect_of("crew_tasks"), ToolEffect::Read);
        assert_eq!(effect_of("crew_create"), ToolEffect::Write);
        assert_eq!(effect_of("crew_update"), ToolEffect::Write);
        assert_eq!(effect_of("crew_cancel_task"), ToolEffect::Write);
        assert_eq!(effect_of("crew_retry_task"), ToolEffect::Spawn);
        assert!(capabilities_of("crew_retry_task", ToolEffect::Spawn)
            .contains(&crate::router::Capability::SpawnAgent));
    }

    #[test]
    fn crew_collab_tools_are_classified_read_write_or_spawn() {
        for tool in [
            "crew_room_list",
            "crew_artifact_list",
            "crew_group_goal_list",
        ] {
            assert_eq!(effect_of(tool), ToolEffect::Read, "{tool}");
        }
        for tool in [
            "crew_room_post",
            "crew_artifact_create",
            "crew_group_goal_create",
        ] {
            assert_eq!(effect_of(tool), ToolEffect::Write, "{tool}");
        }
        assert_eq!(effect_of("crew_message_send"), ToolEffect::Spawn);
        assert_eq!(
            effect_of_call(
                "crew_message_send",
                &serde_json::json!({ "to_bot_id": "bot-a", "content": "hi" })
            ),
            ToolEffect::Spawn
        );
        assert_eq!(
            effect_of_call(
                "crew_message_send",
                &serde_json::json!({ "to_bot_id": "bot-a", "content": "hi", "wake": false })
            ),
            ToolEffect::Write
        );
        assert_eq!(
            effect_of_call(
                "crew_message_send",
                &serde_json::json!({ "content": "hi", "wake": true })
            ),
            ToolEffect::Write
        );
        assert!(capabilities_of(
            "crew_message_send",
            effect_of_call(
                "crew_message_send",
                &serde_json::json!({ "to_bot_id": "bot-a", "content": "hi" })
            )
        )
        .contains(&crate::router::Capability::SpawnAgent));
    }

    #[test]
    fn connector_tools_are_classified_list_read_call_write() {
        assert_eq!(effect_of("connector_list"), ToolEffect::Read);
        assert_eq!(effect_of("connector_call"), ToolEffect::Write);
        assert_eq!(
            descriptor_from_schema(&serde_json::json!({
                "name": "connector_list",
                "parameters": { "type": "object" }
            }))
            .unwrap()
            .effect,
            ToolEffect::Read
        );
        let call = descriptor_from_schema(&serde_json::json!({
            "name": "connector_call",
            "parameters": { "type": "object" }
        }))
        .unwrap();
        assert_eq!(call.effect, ToolEffect::Write);
        assert_eq!(call.risk, crate::router::RiskLevel::Confirm);
        let caps = capabilities_of("connector_call", ToolEffect::Write);
        assert!(caps.contains(&crate::router::Capability::ModifyFiles));
        assert!(caps.contains(&crate::router::Capability::Network));
    }

    #[test]
    fn artifact_tools_are_classified_read_or_write() {
        for tool in ["artifact_inspect", "artifact_list", "artifact_export"] {
            assert_eq!(effect_of(tool), ToolEffect::Read, "{tool}");
            let descriptor = descriptor_from_schema(&serde_json::json!({
                "name": tool,
                "parameters": { "type": "object" }
            }))
            .unwrap();
            assert_eq!(descriptor.effect, ToolEffect::Read, "{tool}");
            assert_eq!(descriptor.risk, crate::router::RiskLevel::Safe, "{tool}");
            assert!(!capabilities_of(tool, ToolEffect::Read)
                .contains(&crate::router::Capability::ModifyFiles));
        }
        for tool in [
            "artifact_create",
            "artifact_update",
            "artifact_patch",
            "artifact_link",
            "artifact_restore",
            "artifact_execute",
        ] {
            assert_eq!(effect_of(tool), ToolEffect::Write, "{tool}");
            let descriptor = descriptor_from_schema(&serde_json::json!({
                "name": tool,
                "parameters": { "type": "object" }
            }))
            .unwrap();
            assert_eq!(descriptor.effect, ToolEffect::Write, "{tool}");
            assert_eq!(descriptor.risk, crate::router::RiskLevel::Confirm, "{tool}");
            assert!(capabilities_of(tool, ToolEffect::Write)
                .contains(&crate::router::Capability::ModifyFiles));
        }
    }

    #[test]
    fn unknown_tools_are_treated_as_writes() {
        // A tool nobody has classified must be assumed to mutate. Getting this
        // wrong in the other direction lets two agents clobber a file.
        assert_eq!(effect_of("some_tool_nobody_defined"), ToolEffect::Write);
        assert_eq!(effect_of("mcp__whatever__do_thing"), ToolEffect::External);
        assert_eq!(effect_of("view_file"), ToolEffect::Read);
        assert_eq!(effect_of("run_command"), ToolEffect::Execute);
        assert_eq!(effect_of("code_mode"), ToolEffect::Execute);
        assert_eq!(effect_of("delegate"), ToolEffect::Spawn);
        assert_eq!(effect_of("delegate_task"), ToolEffect::Spawn);
        assert_eq!(effect_of("bot_run"), ToolEffect::Spawn);

        let caps = capabilities_of("code_mode", ToolEffect::Execute);
        assert!(caps.contains(&crate::router::Capability::ReadFiles));
        assert!(caps.contains(&crate::router::Capability::ModifyFiles));
        assert!(caps.contains(&crate::router::Capability::ExecuteCommands));
    }

    #[test]
    fn the_two_risk_tables_agree_across_tool_families() {
        // `agent::permissions::classify_tool_call` is the host gate's table.
        // `router::CommandClassifier` is the copy the router keeps for its own
        // policy stage. They must answer the same thing for every tool family
        // the harness can dispatch: native reads/writes, MCP, LSP, browser,
        // Code Mode, knowledge, delegation and the prototype tools. Only
        // `run_command` is excluded: the two command classifiers differ on
        // purpose (the router adds the `Elevated` band and blocks `~`).
        fn risk_of(r: crate::db::chat::CommandRisk) -> crate::router::RiskLevel {
            match r {
                crate::db::chat::CommandRisk::Safe => crate::router::RiskLevel::Safe,
                crate::db::chat::CommandRisk::Confirm => crate::router::RiskLevel::Confirm,
                crate::db::chat::CommandRisk::Blocked => crate::router::RiskLevel::Blocked,
            }
        }

        let cases: &[(&str, serde_json::Value)] = &[
            ("view_file", serde_json::json!({ "path": "src/a.rs" })),
            ("world_board", serde_json::json!({})),
            ("lsp_references", serde_json::json!({ "path": "src/a.ts" })),
            ("git_diff", serde_json::json!({})),
            ("write_to_file", serde_json::json!({ "path": "src/a.rs" })),
            ("apply_patch", serde_json::json!({ "path": "src/a.rs" })),
            (
                "mcp__filesystem__read_file",
                serde_json::json!({ "path": "a" }),
            ),
            ("browser_click", serde_json::json!({})),
            ("browser_upload", serde_json::json!({ "paths": ["a.png"] })),
            ("code_mode", serde_json::json!({ "code": "1" })),
            ("vanta_memory", serde_json::json!({ "op": "recall" })),
            ("vanta_memory", serde_json::json!({ "op": "remember" })),
            ("vanta_note", serde_json::json!({ "op": "list" })),
            ("vanta_note", serde_json::json!({ "op": "write" })),
            ("save_memory_item", serde_json::json!({ "key": "k" })),
            ("delegate", serde_json::json!({})),
            ("delegate_task", serde_json::json!({})),
            (
                "bot_run",
                serde_json::json!({ "bot": "scout", "task": "look" }),
            ),
            ("remote", serde_json::json!({ "op": "servers" })),
            ("remote", serde_json::json!({ "op": "exec" })),
            ("env", serde_json::json!({})),
            ("schedule_task", serde_json::json!({ "op": "list" })),
            ("schedule_task", serde_json::json!({ "op": "create" })),
            ("diagram", serde_json::json!({ "op": "introspect" })),
            ("diagram", serde_json::json!({ "op": "create" })),
            ("component_save", serde_json::json!({})),
            ("prototype.context", serde_json::json!({})),
            ("prototype.patch.apply", serde_json::json!({})),
            ("prototype_save", serde_json::json!({})),
            (
                "mcp_configure",
                serde_json::json!({ "url": "https://example.com" }),
            ),
        ];

        let router = crate::router::CommandClassifier::new();
        for (tool, args) in cases {
            let (host_risk, host_reason) =
                crate::agent::permissions::classify_tool_call(tool, args, "/tmp/project");
            let (expected, router_reason) = router.classify_tool_call(tool, args, "/tmp/project");
            assert_eq!(
                risk_of(host_risk),
                expected,
                "{tool}: host said {:?} ({}), router said {:?} ({})",
                host_risk,
                host_reason,
                expected,
                router_reason
            );
        }
    }

    /// The two vocabularies must not drift apart.
    ///
    /// `ToolEffect` (this module) is the authority on what a tool *does* — it
    /// drives claims, capability filtering and the declared risk floor.
    /// `db::chat::CommandRisk` (in `agent::permissions`, the gate held up as
    /// the authority by `GateAuthority::Legacy`) is what the user is asked.
    /// They used to answer `Write` and `Safe` for the same tool, which reads as
    /// working — nothing errors when one subsystem under-approves — so the
    /// agreement is pinned here for every tool where the two could plausibly
    /// differ: a write, a memory write, and the searches.
    #[test]
    fn memory_write_is_a_write_in_every_subsystem() {
        assert_eq!(effect_of("save_memory_item"), ToolEffect::Write);
        assert_eq!(
            crate::vanta::service::classify_tool("save_memory_item"),
            crate::vanta::service::ToolEffect::Write
        );
        let args = serde_json::json!({ "key": "k", "value": "v" });
        let (risk, reason) = crate::agent::permissions::classify_tool_call(
            "save_memory_item",
            &args,
            "/tmp/project",
        );
        // `CommandRisk` has no `Write` band; `Confirm` is the write band — the
        // call needs a decision rather than being waved through. `Safe` here is
        // the bug this test exists for.
        assert_eq!(
            risk,
            crate::db::chat::CommandRisk::Confirm,
            "reason: {}",
            reason
        );
        assert_ne!(reason, "read-only tool");
        let (router_risk, _) = crate::router::CommandClassifier::new().classify_tool_call(
            "save_memory_item",
            &args,
            "/tmp/project",
        );
        assert_eq!(router_risk, crate::router::RiskLevel::Confirm);
    }

    /// The converse half: a search must stay a read in all of them, or the
    /// `rg_search` wiring above it would start prompting on every search.
    #[test]
    fn searches_are_reads_in_every_subsystem() {
        for tool in ["rg_search", "grep_search"] {
            assert_eq!(effect_of(tool), ToolEffect::Read, "{}", tool);
            let (risk, reason) = crate::agent::permissions::classify_tool_call(
                tool,
                &serde_json::json!({}),
                "/tmp/project",
            );
            assert_eq!(risk, crate::db::chat::CommandRisk::Safe, "{}", tool);
            assert_eq!(reason, "read-only tool", "{}", tool);
        }
    }

    /// LSP navigation is a pure read in every subsystem. These tools are
    /// advertised to the harness and to sub-agents, so a disagreement here is
    /// visible to the model as "the tool exists but the run cannot use it".
    #[test]
    fn lsp_navigation_is_a_read_in_every_subsystem() {
        for tool in [
            "check_diagnostics",
            "lsp_definition",
            "lsp_references",
            "lsp_hover",
            "lsp_document_symbols",
        ] {
            assert_eq!(effect_of(tool), ToolEffect::Read, "{tool}");
            let (risk, reason) = crate::agent::permissions::classify_tool_call(
                tool,
                &serde_json::json!({ "path": "src/a.ts" }),
                "/tmp/project",
            );
            assert_eq!(risk, crate::db::chat::CommandRisk::Safe, "{tool}");
            assert_eq!(reason, "read-only tool", "{tool}");
            let (router_risk, router_reason) = crate::router::CommandClassifier::new()
                .classify_tool_call(
                    tool,
                    &serde_json::json!({ "path": "src/a.ts" }),
                    "/tmp/project",
                );
            assert_eq!(
                router_risk,
                crate::router::RiskLevel::Safe,
                "{tool}: {router_reason}"
            );
            assert_eq!(
                crate::vanta::service::classify_tool(tool),
                crate::vanta::service::ToolEffect::Read,
                "{tool}"
            );
            assert!(
                capabilities_of(tool, ToolEffect::Read)
                    .contains(&crate::router::Capability::ReadFiles),
                "{tool} must advertise ReadFiles"
            );
            assert!(
                !capabilities_of(tool, ToolEffect::Read)
                    .contains(&crate::router::Capability::ModifyFiles),
                "{tool} must not advertise ModifyFiles"
            );
        }
    }

    /// The quality gate only reads the checkout, so every subsystem that
    /// classifies tools must agree. Recording a baseline is a separate,
    /// confirmed command (`quality_baseline_update`) and must not appear here.
    #[test]
    fn quality_check_is_a_read_in_every_subsystem() {
        let tool = "quality.check";
        let args = serde_json::json!({ "scope": "changed_files" });
        assert_eq!(effect_of(tool), ToolEffect::Read);

        let (risk, reason) =
            crate::agent::permissions::classify_tool_call(tool, &args, "/tmp/project");
        assert_eq!(risk, crate::db::chat::CommandRisk::Safe);
        assert_eq!(reason, "read-only tool");

        let (router_risk, router_reason) =
            crate::router::CommandClassifier::new().classify_tool_call(tool, &args, "/tmp/project");
        assert_eq!(
            router_risk,
            crate::router::RiskLevel::Safe,
            "{router_reason}"
        );

        assert_eq!(
            crate::vanta::service::classify_tool(tool),
            crate::vanta::service::ToolEffect::Read
        );
        assert!(
            capabilities_of(tool, ToolEffect::Read).contains(&crate::router::Capability::ReadFiles)
        );
        assert!(!capabilities_of(tool, ToolEffect::Read)
            .contains(&crate::router::Capability::ModifyFiles));
    }

    #[test]
    fn effect_and_capability_agree() {
        for tool in ["view_file", "run_command", "search_web", "write_to_file"] {
            let e = effect_of(tool);
            let caps = capabilities_of(tool, e);
            assert!(!caps.is_empty(), "{tool} has no capability");
        }
        // Search tools need SearchCode, not just ReadFiles.
        assert!(capabilities_of("grep_search", ToolEffect::Read)
            .contains(&crate::router::Capability::SearchCode));
        // MCP tools need UseMcp.
        assert!(capabilities_of("mcp__gh__search", ToolEffect::External)
            .contains(&crate::router::Capability::UseMcp));
    }

    #[test]
    fn mcp_names_with_double_underscore_in_the_server_are_rejected() {
        // `mcp__a__b__c` cannot be split unambiguously, so it must not register.
        let schema = serde_json::json!({
            "name": "mcp__a__b__c",
            "parameters": { "type": "object" }
        });
        assert!(descriptor_from_schema(&schema).is_none());

        let good = serde_json::json!({
            "name": "mcp__github__search",
            "parameters": { "type": "object" }
        });
        let d = descriptor_from_schema(&good).expect("valid mcp tool registers");
        assert!(matches!(d.provider, ToolProvider::Mcp { .. }));
    }

    #[test]
    fn schemas_without_a_name_are_skipped() {
        assert!(descriptor_from_schema(&serde_json::json!({})).is_none());
        assert!(descriptor_from_schema(&serde_json::json!({ "name": "" })).is_none());
        assert!(descriptor_from_schema(&serde_json::json!({ "name": 42 })).is_none());
    }

    #[test]
    fn parameters_are_read_from_either_schema_dialect() {
        // The harness uses `parameters`; MCP servers send `inputSchema`.
        let a = serde_json::json!({ "name": "t", "parameters": { "type": "object", "x": 1 } });
        let b = serde_json::json!({ "name": "t", "inputSchema": { "type": "object", "x": 2 } });
        let da = descriptor_from_schema(&a).unwrap();
        let db = descriptor_from_schema(&b).unwrap();
        assert_eq!(da.parameters["x"], 1);
        assert_eq!(db.parameters["x"], 2);
    }

    #[test]
    fn run_command_gets_a_longer_timeout_than_a_file_read() {
        let rc = serde_json::json!({ "name": "run_command", "parameters": {} });
        let vf = serde_json::json!({ "name": "view_file", "parameters": {} });
        assert!(
            descriptor_from_schema(&rc).unwrap().timeout_ms
                > descriptor_from_schema(&vf).unwrap().timeout_ms
        );
    }
}
