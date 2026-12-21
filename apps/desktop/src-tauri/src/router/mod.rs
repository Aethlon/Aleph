//! # The tool router
//!
//! One gate between "a model asked for a tool" and "something happened on this
//! machine". The router owns the toolset, the exposure filter, the permission
//! verdict, the write locks and the execution contract, in one place, so that
//! adding a tool is a registration and not a hunt through three modules for the
//! places that need to learn its name.
//!
//! ## What was wrong before
//!
//! | # | Problem | Where | What this module does |
//! |---|---|---|---|
//! | 1 | An unknown tool name reports **success** — `"Sub-agent completed operation: X."` is the `run_tool` fallthrough | `swarm/tools.rs:621` | Stage 1 resolves the name in a registry; a miss is `DispatchOutcome::Denied` |
//! | 2 | MCP tool schemas are injected wholesale: every tool of every connected server, for every agent, every turn | `swarm/llm.rs:1452` | `ToolRegistry::for_agent` filters by capability, scope and task relevance |
//! | 3 | Parallel tool calls are lossy — only the first Anthropic tool call is accumulated | `swarm/llm.rs:950` | Out of scope here (an LLM-parsing concern); the router is happy to be called N times per turn, which is what makes the fix safe to land |
//! | 4 | **No resource claims.** `DagTaskSpec::target_files` is stored and never enforced; two DAG nodes with overlapping targets run concurrently in `chunks(5)` and the second write wins | `swarm/commands.rs:26,346` | `claims.rs`: path-prefix-aware exclusive/shared claims with a TTL |
//! | 5 | Risk vocabulary split across three files, keyed on string prefixes (`write_`/`edit_` also in VANTA's `RuleSet`) | `permissions.rs`, `db/chat.rs`, `vanta/service.rs` | `descriptor.rs` (`Capability`, `ToolEffect`, `RiskLevel`) + `policy.rs` (one classifier) |
//! | 6 | Every caller must remember to call `enforce_tool_gate` first | `permissions.rs:432` | Stages 3–6 are inside `dispatch` |
//!
//! ## Layout
//!
//! | file | responsibility |
//! |---|---|
//! | [`descriptor`] | the `ToolDescriptor` record, `Capability`, `ToolProvider`, `ToolEffect`, `RiskLevel`, JSON-Schema validation |
//! | [`registry`] | name ? descriptor, collision detection, and the capability + scope + relevance **exposure** filter |
//! | [`policy`] | saved rules (last-match-wins globs), risk classification, the legacy-gate seam, scope checking |
//! | [`claims`] | resource claims: the concurrency primitive the tool path never had |
//! | [`router`] | the eight-stage dispatch pipeline, approvals, idempotency, result normalisation |
//!
//! ## The `Capability` enum, and VANTA
//!
//! `descriptor::Capability` is defined here rather than imported from
//! `crate::vanta::service`, because VANTA's policy surface is owned by another
//! workstream and the router must outlive any single agent-policy subsystem.
//! The variant set, declaration order and `as_str()` spellings are identical,
//! so the two are interchangeable by name:
//!
//! | router | vanta `service.rs` | mapped tools |
//! |---|---|---|
//! | `ReadFiles` | `ReadFiles` | `view_file`, `batch_read`, `read_lines` |
//! | `SearchCode` | `SearchCode` | `grep_search`, `rg_search`, `find_files`, `list_dir` |
//! | `ModifyFiles` | `ModifyFiles` | `write_to_file`, `apply_patch`, `edit_lines` |
//! | `ExecuteCommands` | `ExecuteCommands` | `run_command` |
//! | `GitRead` | `GitRead` | `git_status`, `git_diff` |
//! | `GitWrite` | `GitWrite` | commit / checkout / push |
//! | `Network` | `Network` | `search_web`, `curl` |
//! | `UseMcp` | `UseMcp` | `mcp__<server>__<tool>` |
//! | `SpawnAgent` | `SpawnAgent` | `delegate`, `swarm_dag_execute` |
//!
//! The two enums also agree on the *spelling*, which is what a profile needs to
//! be portable. They deliberately do **not** claim to agree on the grouping:
//! `ToolEffect::required_capabilities` here is a registration convenience, and
//! a descriptor may override it with `with_only_capabilities` — an MCP tool
//! needs `UseMcp`, not `Network`, because the server may be a local filesystem.
//! Reconciling the two types is a rename plus a delete, not a data migration;
//! do it once `registry::AgentGrant` has absorbed VANTA's profile data, since
//! the grant is where the extra state lives (working dir, task, relevance
//! globs) and VANTA has no concept of it.
//!
//! ## Adapted vs. duplicated, and how to retire the duplicates
//!
//! **Adapted (shared, one implementation):**
//!
//! * `agent_tools::check_scope` — reached through the
//!   [`policy::ScopeChecker`] trait. The router ships `PathScopeChecker`, which
//!   mirrors the real one's semantics (case-insensitive component compare on
//!   Windows, `..` resolved even for paths that do not exist) but touches no
//!   filesystem, so it can be unit-tested. **Retire it** by injecting
//!   `agent_tools::check_scope` into `PolicyEngine::with_scope_checker` and
//!   deleting `PathScopeChecker`; the trait exists for exactly that.
//! * `swarm::tools::run_tool` — reached through the [`router::ToolExecutor`]
//!   trait, via `testing::LegacyExecutor`. No match arm was copied.
//! * `agent::permissions::enforce_tool_gate` — reached through the
//!   [`policy::LegacyGate`] trait with `GateAuthority::Legacy`.
//!
//! **Duplicated on purpose (and how each is retired):**
//!
//! * `wildcard_match` (`policy.rs`) is a byte-for-byte port of
//!   `permissions.rs:31-58`. This module is built free of `crate::`
//!   references, which is what makes it testable in isolation and free of the
//!   `AppHandle`/DB dependency that `permission_store` drags in. **Retire it**
//!   by moving the function to a leaf module (`crate::glob`) and having both
//!   sides call it; the port exists to break the dependency, not to fork the
//!   behaviour.
//! * The risk needle lists (`policy.rs`) are ports of
//!   `db/chat.rs:287-495`, kept in the same order because the order is the
//!   behaviour. **Retire them** when `db::chat` stops classifying commands for
//!   the UI; until then `classify_command` is the single source for the agent
//!   path and `db::chat` keeps its own copy for the terminal panel. The
//!   `Elevated` band is new information the three-band vocabulary cannot carry.
//! * `Rule` (`policy.rs`) mirrors the `permission_rules` table: `tool_glob` is
//!   `action`, `resource_glob` is `resource`, `created_at` is the ordering key.
//!   **Retire it** with `permission_store::evaluate_tool_rules`, behind a
//!   `PolicySource` impl that queries the table.
//!
//! ## Where this module is deliberately stricter than what it ports
//!
//! A port that is only *faithful* would carry two holes forward. Both are
//! documented at the code site and pinned by a test:
//!
//! 1. **`~` is always outside the sandbox.** `db/chat.rs::escapes_root`
//!    re-roots a `~/...` token against the project, so `~/secrets` normalises to
//!    `/repo/~/secrets`, reads as *inside*, and `touch ~/secrets` classifies as
//!    **Safe**. The router blocks it (`policy::HOME_DIR_OUTSIDE_ROOT`).
//! 2. **An unknown tool is a deny-by-review, not "no side effects."**
//!    `permissions.rs::classify_tool_call` ends with `Safe` for names it does
//!    not recognise, which combined with the `run_tool` fallthrough is how a
//!    hallucinated tool call reported success.
//!
//! Everything else matches the port exactly, including the parts that look
//! wrong: `wildcard_match`'s `?` matches any character, and the confirm-needle
//! order (`rm ` before `docker rm`) is the behaviour, not an accident.
//!
//! ## Migration posture
//!
//! While any code still calls `swarm::tools::run_tool` directly, the existing
//! gate stays **authoritative**: build the engine with
//! `GateAuthority::Legacy` and the router defers to `enforce_tool_gate` for
//! every verdict, adding denials of its own (claims, relevance, schema) but
//! never a permission. When the harness dispatches through the router, flip to
//! `GateAuthority::Router`, delete the adapter, and delete the duplicates above
//! in the order listed. Nothing in this module depends on the old path, so each
//! step is independently shippable.

mod claims;
mod descriptor;
mod policy;
mod registry;
// The harness-facing adapter: binds the router to `swarm::tools` and to the
// existing fail-closed permission gate.
pub mod bridge;
// `router::router` holds the dispatch path, so the name repeats. Renaming the
// file would break the one-file-per-concern layout the rest of the backend
// uses (`swarm/llm.rs`, `agent/permissions.rs`, …).
#[allow(clippy::module_inception)]
mod router;

// The inner modules are private, so anything meant to be reachable from
// outside has to be re-exported here. `testing` ships on purpose: the
// harness's integration tests and a future dry-run mode both need a mock
// executor and the legacy-gate adapter.
pub use router::testing;

pub use claims::{
    normalize_resource, resources_overlap, Claim, ClaimConflict, ClaimError, ClaimEvent,
    ClaimGuard, ClaimMode, ClaimNotify, ClaimStore, InMemoryClaimStore, DEFAULT_CLAIM_TTL_MS,
};
pub use descriptor::{
    validate_arguments, validate_object_schema, validate_tool_name, Capability, DescriptorError,
    RiskLevel, ToolDescriptor, ToolEffect, ToolProvider, DEFAULT_TIMEOUT_MS, MAX_TIMEOUT_MS,
    MAX_TOOL_NAME_LEN, MIN_TIMEOUT_MS,
};
pub use policy::{
    approval_sentence, bound, classify_command, command_path_tokens, escapes_root,
    last_matching_rule, normalize_path_key, path_within, rules_by_effect, wildcard_match,
    BoxFuture, CommandClassifier, DenyAllScopeChecker, FailingPolicySource, GateAuthority,
    LegacyGate, PathNeed, PathScopeChecker, PolicyContext, PolicyDecision, PolicyEngine,
    PolicySource, Rule, RuleEffect, ScopeChecker, StaticPolicySource, BLOCKED_NEEDLES,
    CONFIRM_NEEDLES, ELEVATED_NEEDLES, FILE_MUTATION_TOOLS, HOME_DIR_OUTSIDE_ROOT, MUTATING_VERBS,
    NAV_COMMANDS, READ_ONLY_TOOLS, RECURSIVE_DELETE_VERBS,
};
pub use registry::{
    relevance, strong_tokens, tokenize, weak_tokens, AgentGrant, RegistryError, RegistrySummary,
    Relevance, ToolRegistry, RELEVANCE_PROVIDER_GLOB, RELEVANCE_STRONG_GLOB,
    RELEVANCE_STRONG_TOKEN, RELEVANCE_THRESHOLD, RELEVANCE_WEAK_CAP, RELEVANCE_WEAK_TOKEN,
};
pub use router::{
    bound_middle, next_sequence, ApprovalError, ApprovalRegistry, ApprovalRequest, CancelToken,
    DispatchOutcome, DispatchRequest, ResolvedCall, ResultNormalizer, Router, RouterError,
    ToolExecutor, UnconfiguredExecutor, APPROVAL_ARG_PREVIEW_CHARS, DEFAULT_APPROVAL_TIMEOUT_MS,
    DEFAULT_MAX_PENDING_APPROVALS,
};

/// A ready-to-use router: the in-memory policy source, the in-memory claim
/// store, the standard approval registry, and an executor that refuses
/// everything.
///
/// Constructing a `Router` by hand is allowed; this constructor exists so the
/// common wiring is one line and so the default is a *denying* executor rather
/// than an accidentally permissive one.
impl Router {
    /// The zero-configuration router. Nothing can run until an executor is
    /// supplied with [`Router::with_executor`].
    pub fn in_memory(registry: std::sync::Arc<ToolRegistry>) -> Router {
        Router::new(
            registry,
            std::sync::Arc::new(PolicyEngine::permissive_rules()),
            InMemoryClaimStore::shared(),
            std::sync::Arc::new(ApprovalRegistry::default()),
            std::sync::Arc::new(UnconfiguredExecutor),
        )
    }

    /// Swap in the executor, consuming the router. Builder, so the whole
    /// pipeline can be assembled in one expression.
    pub fn with_executor(mut self, executor: std::sync::Arc<dyn ToolExecutor>) -> Router {
        self.replace_executor(executor);
        self
    }

    /// Replace the executor in place — for a harness that rebuilds the executor
    /// when the MCP manager changes.
    pub fn replace_executor(&mut self, executor: std::sync::Arc<dyn ToolExecutor>) {
        *self.executor_slot() = executor;
    }

    /// Build a policy engine backed by an in-memory rule source, for callers
    /// that want to seed rules before the router exists.
    pub fn static_policy(rules: Vec<Rule>) -> (std::sync::Arc<StaticPolicySource>, PolicyEngine) {
        let source = std::sync::Arc::new(StaticPolicySource::new(rules));
        let engine = PolicyEngine::new(source.clone());
        (source, engine)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn in_memory_router_refuses_to_execute_anything() {
        let registry = std::sync::Arc::new(ToolRegistry::new());
        registry
            .register(
                ToolDescriptor::with_effect_defaults(
                    "view_file",
                    "Read a file",
                    json!({ "type": "object" }),
                    ToolProvider::Native {
                        module: "agent_tools".into(),
                    },
                    ToolEffect::Read,
                )
                .with_risk(RiskLevel::Safe),
            )
            .unwrap();
        let router = Router::in_memory(registry.clone());
        assert_eq!(registry.len(), 1);
        // The default executor denies, so the pipeline reaches stage 7 and no
        // further.
        let ctx = PolicyContext::new("a1", "/repo", 0);
        let descriptor = registry.get("view_file").unwrap();
        assert!(router.capability_stage(&descriptor, &ctx).is_err());
        assert!(router
            .policy_stage(&descriptor, &json!({}), &ctx, false)
            .is_allowed());
    }

    #[tokio::test]
    async fn with_executor_makes_the_router_runnable() {
        let registry = std::sync::Arc::new(ToolRegistry::new());
        registry
            .register(
                ToolDescriptor::with_effect_defaults(
                    "view_file",
                    "Read a file",
                    json!({ "type": "object" }),
                    ToolProvider::Native {
                        module: "agent_tools".into(),
                    },
                    ToolEffect::Read,
                )
                .with_risk(RiskLevel::Safe)
                .with_capability(Capability::ReadFiles),
            )
            .unwrap();
        let executor = std::sync::Arc::new(router::testing::MockExecutor::ok(json!("contents")));
        let router = Router::in_memory(registry).with_executor(executor);
        let req = DispatchRequest::new("a1", "view_file", json!({}), "/repo", 0);
        let grant = AgentGrant::new("a1")
            .with_capabilities(Capability::ALL)
            .with_sandbox_root("/repo")
            .with_working_dir("/repo");
        let outcome = router.dispatch(&req, grant, CancelToken::new()).await;
        assert_eq!(
            outcome.result().expect("result")["output"],
            json!("contents")
        );
    }

    #[test]
    fn static_policy_seeds_rules() {
        let (source, engine) =
            Router::static_policy(vec![Rule::new("r1", RuleEffect::Allow, "view_*", "*", 1)]);
        assert_eq!(source.list().len(), 1);
        let ctx = PolicyContext::new("a1", "/repo", 0);
        assert!(engine
            .evaluate("view_file", &json!({}), &ctx, false)
            .is_allowed());
    }
}
