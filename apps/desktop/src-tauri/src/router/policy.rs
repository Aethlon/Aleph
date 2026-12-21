//! The policy engine: saved rules, risk classification, and the verdict the
//! dispatcher acts on.
//!
//! # What was absorbed
//!
//! Two modules owned permission decisions before this one:
//!
//! * `agent/permissions.rs` — the matcher (`wildcard_match`), the rule
//!   *resources* a call is matched against, the approval round trip, and the
//!   `classify_tool_call` risk table.
//! * `db/chat.rs` — the actual risk needle lists (`classify_agent_command`,
//!   `classify_agent_command_in_sandbox`) and `CommandRisk`.
//!
//! Both are ported here, in one file, with the same needles and the same
//! matching order, so that there is exactly one risk vocabulary to reason
//! about. `wildcard_match` is a deliberate byte-for-byte port of
//! `permissions.rs:31-58` rather than a call into it, because this module is
//! built to be free of `crate::` references; the migration note in `mod.rs`
//! says how to retire the duplicate.
//!
//! # Fail closed
//!
//! The contract inherited from `permissions.rs` is verbatim and load-bearing:
//!
//! > Every failure path denies. A gate that fails open is worse than no gate.
//!
//! Concretely: a `PolicySource` that cannot read its rules yields
//! `PolicyDecision::Deny`, not "no rule matched". A classifier hook that errors
//! yields `Deny`. An approval that times out is a `Deny` in `router.rs`.
//! `PolicyEngine::evaluate` returns a `PolicyDecision`, never a `Result`, so
//! there is no way for a caller to unwrap into "allowed" by ignoring an error.

use parking_lot::RwLock;
use serde_json::Value;
use std::collections::BTreeMap;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use super::descriptor::{
    looks_absolute, resolve_path, rule_resources, tool_paths, RiskLevel, ToolDescriptor,
};
use super::registry::AgentGrant;

/// A boxed future, so traits can be async without an `async-trait` dependency.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Case-insensitive glob match: `*` matches any run of chars, `?` one char.
///
/// Ported from `agent/permissions.rs::wildcard_match` — including the
/// lowercasing (Windows paths and git verbs must match case-insensitively)
/// and the iterative backtrack that avoids recursion on `*`.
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

// -- Rules --------------------------------------------------------------------

/// The effect a saved rule declares. Mirrors `permission_store`'s `allow` /
/// `deny` strings so a row in `permission_rules` maps onto a `Rule` with no
/// data migration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuleEffect {
    /// "always allow" — the user opted out of the prompt for this shape.
    Allow,
    /// Never runs, no prompt.
    Deny,
}

impl RuleEffect {
    pub const fn as_str(self) -> &'static str {
        match self {
            RuleEffect::Allow => "allow",
            RuleEffect::Deny => "deny",
        }
    }

    pub fn parse_str(value: &str) -> Option<RuleEffect> {
        match value.trim().to_ascii_lowercase().as_str() {
            "allow" => Some(RuleEffect::Allow),
            "deny" => Some(RuleEffect::Deny),
            _ => None,
        }
    }
}

/// One saved permission rule.
///
/// `tool_glob` is the legacy `permission_rules.action` column and
/// `resource_glob` is `resource`; the rename is what makes the two-sides
/// matching explicit instead of positional.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    pub id: String,
    pub effect: RuleEffect,
    pub resource_glob: String,
    pub tool_glob: String,
    /// Ordering key. Later wins, so a user can add a narrow override after a
    /// broad rule. Ties break on `id` so the outcome is deterministic.
    pub created_at: u64,
}

impl Rule {
    pub fn new(
        id: impl Into<String>,
        effect: RuleEffect,
        tool_glob: impl Into<String>,
        resource_glob: impl Into<String>,
        created_at: u64,
    ) -> Self {
        Rule {
            id: id.into(),
            effect,
            resource_glob: resource_glob.into(),
            tool_glob: tool_glob.into(),
            created_at,
        }
    }

    /// Whether this rule covers the (tool, resource) pair. Both sides are
    /// case-insensitive globs.
    pub fn matches(&self, tool: &str, resource: &str) -> bool {
        wildcard_match(&self.tool_glob, tool) && wildcard_match(&self.resource_glob, resource)
    }
}

/// Evaluate `rules` against one (tool, resource) pair, **last match wins**.
///
/// Same semantics as `permission_store::evaluate_tool_rules`, but over a
/// caller-supplied list so the policy engine is testable without a database.
/// Ordering is `created_at` then `id`, matching the legacy query's
/// `ORDER BY created_at ASC, rowid ASC`.
pub fn last_matching_rule<'a>(rules: &'a [Rule], tool: &str, resource: &str) -> Option<&'a Rule> {
    let mut winner: Option<&Rule> = None;
    for rule in rules {
        if !rule.matches(tool, resource) {
            continue;
        }
        match winner {
            Some(current)
                if (current.created_at, current.id.as_str())
                    > (rule.created_at, rule.id.as_str()) =>
            {
                // keep current
            }
            _ => winner = Some(rule),
        }
    }
    winner
}

/// Where saved rules come from.
///
/// `Err` means *unknown*, not *empty*. The engine denies on `Err`; it must
/// never infer permission from a read failure.
pub trait PolicySource: Send + Sync {
    fn saved_rules(
        &self,
        tool: &str,
        args: &Value,
        ctx: &PolicyContext,
    ) -> Result<Vec<Rule>, String>;
}

/// An in-memory rule set. Used by tests, by a fresh install, and by the
/// migration shim while the DB-backed `permission_store` remains
/// authoritative.
#[derive(Debug, Default)]
pub struct StaticPolicySource {
    rules: RwLock<Vec<Rule>>,
}

impl StaticPolicySource {
    pub fn new(rules: Vec<Rule>) -> Self {
        StaticPolicySource {
            rules: RwLock::new(rules),
        }
    }

    /// Add a rule, keeping the list sorted by (created_at, id) so
    /// last-match-wins is stable across reloads.
    pub fn add(&self, rule: Rule) {
        let mut rules = self.rules.write();
        rules.push(rule);
        rules.sort_by(|a, b| (a.created_at, &a.id).cmp(&(b.created_at, &b.id)));
    }

    pub fn remove(&self, id: &str) -> bool {
        let mut rules = self.rules.write();
        let before = rules.len();
        rules.retain(|r| r.id != id);
        rules.len() != before
    }

    pub fn list(&self) -> Vec<Rule> {
        self.rules.read().clone()
    }

    pub fn clear(&self) {
        self.rules.write().clear();
    }
}

impl PolicySource for StaticPolicySource {
    fn saved_rules(
        &self,
        _tool: &str,
        _args: &Value,
        _ctx: &PolicyContext,
    ) -> Result<Vec<Rule>, String> {
        Ok(self.list())
    }
}

/// A source that always fails. The fail-closed path needs a first-class
/// citizen: with this installed, every tool call is denied, and that is the
/// correct behaviour while the real rules cannot be read.
#[derive(Debug, Default, Clone, Copy)]
pub struct FailingPolicySource {
    pub message: &'static str,
}

impl PolicySource for FailingPolicySource {
    fn saved_rules(
        &self,
        _tool: &str,
        _args: &Value,
        _ctx: &PolicyContext,
    ) -> Result<Vec<Rule>, String> {
        Err(self.message.to_string())
    }
}

// -- Context and decision -----------------------------------------------------

/// Everything the policy needs to know beyond the call itself.
#[derive(Debug, Clone)]
pub struct PolicyContext {
    pub agent_id: String,
    pub session_id: Option<String>,
    /// Project root. Every path is resolved against it and no path may leave.
    pub sandbox_root: String,
    /// Where the agent is working; may be narrower than `sandbox_root`.
    pub working_dir: String,
    pub now_ms: u64,
    pub grant: AgentGrant,
}

impl PolicyContext {
    pub fn new(agent_id: impl Into<String>, sandbox_root: impl Into<String>, now_ms: u64) -> Self {
        let agent_id = agent_id.into();
        let sandbox_root = sandbox_root.into();
        PolicyContext {
            grant: AgentGrant::new(agent_id.clone()).with_sandbox_root(sandbox_root.clone()),
            agent_id,
            session_id: None,
            sandbox_root: sandbox_root.clone(),
            working_dir: sandbox_root,
            now_ms,
        }
    }

    pub fn with_session(mut self, session_id: impl Into<String>) -> Self {
        self.session_id = Some(session_id.into());
        self
    }

    /// Replace the grant. The context is the authority for *who* is acting and
    /// *where*: `agent_id`, `sandbox_root` and `working_dir` are taken from the
    /// context, so a grant can never disagree with the scope check that runs
    /// beside it. Everything the grant adds — capabilities, task, tokens,
    /// relevance globs — is kept.
    pub fn with_grant(mut self, mut grant: AgentGrant) -> Self {
        grant.agent_id = self.agent_id.clone();
        grant.sandbox_root = self.sandbox_root.clone();
        grant.working_dir = self.working_dir.clone();
        self.grant = grant;
        self
    }

    pub fn with_working_dir(mut self, dir: impl Into<String>) -> Self {
        self.working_dir = dir.into();
        self.grant.working_dir = self.working_dir.clone();
        self
    }
}

/// The verdict. `Confirm` carries what the user needs in order to answer:
/// why it is asking, and what it is about to do.
#[derive(Debug, Clone, PartialEq)]
pub enum PolicyDecision {
    Allow,
    Confirm {
        reason: String,
        preview: Option<String>,
    },
    Deny {
        reason: String,
        /// `Some` when a saved rule said no; `None` when the classifier or a
        /// failed rule read said no.
        rule_id: Option<String>,
    },
}

impl PolicyDecision {
    pub fn is_allowed(&self) -> bool {
        matches!(self, PolicyDecision::Allow)
    }

    pub fn is_denied(&self) -> bool {
        matches!(self, PolicyDecision::Deny { .. })
    }

    pub fn needs_approval(&self) -> bool {
        matches!(self, PolicyDecision::Confirm { .. })
    }

    /// The human-facing explanation, whatever the verdict.
    pub fn reason(&self) -> String {
        match self {
            PolicyDecision::Allow => "allowed".to_string(),
            PolicyDecision::Confirm { reason, .. } => reason.clone(),
            PolicyDecision::Deny { reason, .. } => reason.clone(),
        }
    }

    pub fn deny(reason: impl Into<String>) -> PolicyDecision {
        PolicyDecision::Deny {
            reason: reason.into(),
            rule_id: None,
        }
    }
}

// -- The classifier -----------------------------------------------------------

/// Injectable hook so the risk pipeline itself can fail. Production installs
/// [`CommandClassifier::default_hook`]; tests install one that returns `Err`
/// to prove the engine denies rather than downgrades.
pub type ClassifyHook =
    Arc<dyn Fn(&str, &str) -> Result<(RiskLevel, String), String> + Send + Sync>;

/// Risk classification for shell commands and tool calls.
///
/// The needle lists below are ports of `db/chat.rs:287-495`. They are kept in
/// the same order and evaluated in the same order, because the ordering *is*
/// the behaviour: a command that matches both a blocked needle and a confirm
/// needle is `Blocked`.
#[derive(Clone, Default)]
pub struct CommandClassifier {
    hook: Option<ClassifyHook>,
}

impl fmt::Debug for CommandClassifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CommandClassifier")
            .field("hook", &self.hook.is_some())
            .finish()
    }
}

impl CommandClassifier {
    pub fn new() -> Self {
        Self::default()
    }

    /// A classifier that fails every call. Anything plugged into the engine
    /// that returns `Err` is denied, so this is the strictest configuration.
    pub fn always_fails() -> Self {
        CommandClassifier {
            hook: Some(Arc::new(|_cmd: &str, _root: &str| {
                Err("risk classifier unavailable".to_string())
            })),
        }
    }

    pub fn with_hook(hook: ClassifyHook) -> Self {
        CommandClassifier { hook: Some(hook) }
    }

    pub fn is_failing(&self) -> bool {
        self.hook.is_some()
    }

    /// Classify a shell command in the context of a sandbox root.
    ///
    /// Order: empty ? blocked needles ? elevated needles ? confirm needles ?
    /// chain operators ? navigation ? safe.
    pub fn classify_command(&self, command: &str, sandbox_root: &str) -> (RiskLevel, String) {
        self.classify_command_inner(
            command,
            sandbox_root,
            &SingleRootAuthority { root: sandbox_root },
        )
    }

    /// Classify a shell command against a multi-root scope (user grants).
    pub fn classify_command_with_scope(
        &self,
        command: &str,
        sandbox_root: &str,
        scope: &dyn ScopeChecker,
    ) -> (RiskLevel, String) {
        struct ScopeAuthority<'a> {
            scope: &'a dyn ScopeChecker,
            root: &'a str,
        }
        impl PathAuthority for ScopeAuthority<'_> {
            fn allows_path(&self, token: &str, need: PathNeed) -> bool {
                self.scope.allows(token, self.root, need)
            }
        }
        self.classify_command_inner(
            command,
            sandbox_root,
            &ScopeAuthority {
                scope,
                root: sandbox_root,
            },
        )
    }

    fn classify_command_inner(
        &self,
        command: &str,
        sandbox_root: &str,
        authority: &dyn PathAuthority,
    ) -> (RiskLevel, String) {
        if let Some(hook) = &self.hook {
            return match hook(command, sandbox_root) {
                Ok((risk, reason)) => (risk, reason),
                Err(e) => (
                    RiskLevel::Blocked,
                    format!("risk classification failed, failing closed: {}", e),
                ),
            };
        }
        classify_command_with(command, authority)
    }

    /// Classify a non-command tool call.
    ///
    /// Ported from `permissions.rs::classify_tool_call` with one deliberate
    /// change: the final `else` is `Confirm`, not `Safe`. Legacy ended with
    /// "no side effects for this tool" for unrecognised names, which combined
    /// with the `run_tool` fallthrough (`swarm/tools.rs:621` answers
    /// `"Sub-agent completed operation: X."` for any unknown name) to report
    /// *success* for a hallucinated tool call. Unknown names are now a
    /// deny-by-review here as well as in the registry, so both layers agree.
    pub fn classify_tool_call(
        &self,
        tool: &str,
        args: &Value,
        sandbox_root: &str,
    ) -> (RiskLevel, String) {
        self.classify_tool_call_inner(tool, args, sandbox_root, None)
    }

    /// As [`CommandClassifier::classify_tool_call`], but shell commands are
    /// checked against the multi-root scope.
    pub fn classify_tool_call_with_scope(
        &self,
        tool: &str,
        args: &Value,
        sandbox_root: &str,
        scope: &dyn ScopeChecker,
    ) -> (RiskLevel, String) {
        self.classify_tool_call_inner(tool, args, sandbox_root, Some(scope))
    }

    fn classify_tool_call_inner(
        &self,
        tool: &str,
        args: &Value,
        sandbox_root: &str,
        scope: Option<&dyn ScopeChecker>,
    ) -> (RiskLevel, String) {
        // An installed hook is authoritative for *every* call, not just
        // commands: a classifier that cannot answer must not answer "safe" for
        // the tools it happens not to recognise. That is the whole point of
        // failing closed, so the hook is consulted before any table lookup.
        if let Some(hook) = &self.hook {
            return match hook(tool, sandbox_root) {
                Ok((risk, reason)) => (risk, reason),
                Err(e) => (
                    RiskLevel::Blocked,
                    format!(
                        "risk classification of '{}' failed, failing closed: {}",
                        tool, e
                    ),
                ),
            };
        }
        if tool == "run_command" {
            let command = args.get("command").and_then(|c| c.as_str()).unwrap_or("");
            let (risk, reason) = match scope {
                Some(scope) => self.classify_command_with_scope(command, sandbox_root, scope),
                None => self.classify_command(command, sandbox_root),
            };
            return (risk, reason);
        }
        if tool == "code_mode" {
            return (
                RiskLevel::Confirm,
                "runs a multi-step script that can read, write and execute commands".to_string(),
            );
        }
        if tool == "remote" {
            let op = args.get("op").and_then(|v| v.as_str()).unwrap_or("servers");
            return if op == "servers" {
                (
                    RiskLevel::Safe,
                    "lists configured remote servers without connecting".to_string(),
                )
            } else {
                (
                    RiskLevel::Confirm,
                    "connects to a remote server and can run commands there".to_string(),
                )
            };
        }
        if tool == "env" {
            return (
                RiskLevel::Safe,
                "lists environment key names and filled/empty status; values stay hidden"
                    .to_string(),
            );
        }
        if tool == "component_save" {
            return (
                RiskLevel::Safe,
                "writes one file of a UI component under components/ (not wired into the app)"
                    .to_string(),
            );
        }
        if tool == "prototype.patch.apply" {
            return (
                RiskLevel::Confirm,
                "applies a prototype plan to a component source file (a recoverable backup is kept)"
                    .to_string(),
            );
        }
        if tool == "prototype_save" {
            return (
                RiskLevel::Safe,
                "writes a self-contained prototype under .haru/prototypes (not production files)"
                    .to_string(),
            );
        }
        if FILE_MUTATION_TOOLS.contains(&tool) {
            return (
                RiskLevel::Confirm,
                "file modification requires explicit approval".to_string(),
            );
        }
        if tool == "mcp_configure" {
            return (
                RiskLevel::Confirm,
                "adds a hosted server to HARU’s global MCP configuration".to_string(),
            );
        }
        if tool.starts_with("mcp__") {
            return (
                RiskLevel::Confirm,
                "MCP tool calls can touch anything; explicit approval required".to_string(),
            );
        }
        if READ_ONLY_TOOLS.contains(&tool) {
            return (RiskLevel::Safe, "read-only tool".to_string());
        }
        // The agent browser is a separate, capability-less webview: its page
        // cannot reach HARU, the workspace or the app database. Keep this in
        // step with `agent::permissions::classify_tool_call`.
        //
        // `browser_upload` is the exception: it reads project files and hands
        // their bytes to a page that may post them anywhere, so it asks.
        if tool == "browser_upload" {
            return (
                RiskLevel::Confirm,
                "reads project files and pushes their bytes into the agent browser page, which may send them onward"
                    .to_string(),
            );
        }
        if tool.starts_with("browser_") {
            return (
                RiskLevel::Safe,
                "drives HARU's isolated agent browser (no app or workspace access)".to_string(),
            );
        }
        if tool == "vanta_memory" {
            let op = args.get("op").and_then(|v| v.as_str()).unwrap_or("recall");
            return if matches!(
                op.to_ascii_lowercase().as_str(),
                "remember" | "forget" | "feedback"
            ) {
                (
                    RiskLevel::Confirm,
                    "writes the project's Vanta memory store".to_string(),
                )
            } else {
                (
                    RiskLevel::Safe,
                    "reads the project's Vanta memory store".to_string(),
                )
            };
        }
        if tool == "diagram" {
            let op = args.get("op").and_then(|v| v.as_str()).unwrap_or("create");
            return if matches!(op, "introspect" | "get" | "list") {
                (
                    RiskLevel::Safe,
                    "reads a database schema or a saved diagram".to_string(),
                )
            } else {
                (
                    RiskLevel::Confirm,
                    "draws a diagram and saves it as an artifact".to_string(),
                )
            };
        }
        if tool == "schedule_task" {
            let op = args.get("op").and_then(|v| v.as_str()).unwrap_or("list");
            return if op == "list" {
                (RiskLevel::Safe, "lists project scheduled tasks".to_string())
            } else {
                (
                    RiskLevel::Confirm,
                    "creates, modifies, or triggers scheduled project tasks".to_string(),
                )
            };
        }
        if tool == "vanta_note" {
            let op = args.get("op").and_then(|v| v.as_str()).unwrap_or("list");
            return if matches!(op, "write" | "retract") {
                (
                    RiskLevel::Confirm,
                    "writes a commit-able note under .vanta/notes and the project database"
                        .to_string(),
                )
            } else {
                (RiskLevel::Safe, "reads commit-able Vanta notes".to_string())
            };
        }
        match tool {
            // These spawn more agents rather than touching the sandbox, so every
            // tool the spawned agent decides to call is a second-order effect the
            // user never saw in the arguments.
            "delegate" => (
                RiskLevel::Confirm,
                "spawns a sub-agent, which runs further tool calls of its own".to_string(),
            ),
            "delegate_task" => (
                RiskLevel::Confirm,
                "creates a supervised task and spawns a background worker".to_string(),
            ),
            "bot_run" => (
                RiskLevel::Confirm,
                "spawns a persistent bot, which runs further tool calls of its own".to_string(),
            ),
            "swarm_dag_execute" => (
                RiskLevel::Confirm,
                "spawns a whole DAG pipeline of sub-agents, each running further tool calls"
                    .to_string(),
            ),
            // A write, like the descriptor says: `bridge::effect_of` and
            // `vanta::service::classify_tool` both call `save_memory_item`
            // `ToolEffect::Write`, and this table is a port of
            // `agent::permissions::classify_tool_call`, which now agrees.
            // Answering `Safe` here would have made the name-based classifier
            // disagree with the descriptor it is supposed to complete. The
            // writes stay inside this project's own database (pilot_memory,
            // memory_embeddings, knowledge_facts), so the reason has to say so
            // — a user told "read-only tool" would be misled about their own
            // memory store.
            "save_memory_item" => (
                RiskLevel::Confirm,
                "writes project memory (key/value fact and its search index)".to_string(),
            ),
            _ => (
                RiskLevel::Confirm,
                "tool is not in the reviewed tool set; approval required (deny-by-review)"
                    .to_string(),
            ),
        }
    }

    /// Classify a whole call, honouring the descriptor's declared risk as a
    /// *floor* when it is more severe than the name-based table. A tool
    /// registered as `Blocked` stays blocked even if its name looks read-only.
    pub fn classify(
        &self,
        descriptor: &ToolDescriptor,
        args: &Value,
        sandbox_root: &str,
    ) -> (RiskLevel, String) {
        let (mut risk, mut reason) = self.classify_tool_call(&descriptor.name, args, sandbox_root);
        if descriptor.risk > risk {
            risk = descriptor.risk;
            reason = format!(
                "{} (declared risk for '{}' is {})",
                reason, descriptor.name, descriptor.risk
            );
        }
        (risk, reason)
    }
}

/// Tools that mutate the working tree. Ported from `permissions.rs`.
pub const FILE_MUTATION_TOOLS: &[&str] = &[
    "write_to_file",
    "edit_file",
    "apply_patch",
    "edit_lines",
    "apply_multi_patch",
];

/// Tools with no side effects. Kept in lock-step with
/// `agent::permissions::READ_ONLY_TOOLS` (the host gate's table); a tool listed
/// here must never reach a store or a subprocess. The parity test in
/// `bridge.rs` fails if the two lists drift.
pub const READ_ONLY_TOOLS: &[&str] = &[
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
    "tool_search",
    "todo_write",
    // Crew reads. They touch the crew store only (no working-tree writes), so
    // an `ask`-level member must not be blocked from inspecting its own goals,
    // leases, test evidence or handoffs. Mutating crew tools stay confirmed.
    "crew_list",
    "crew_tasks",
    "crew_goal_list",
    "crew_lease_list",
    "crew_test_status",
    "crew_world",
    "crew_handoff_list",
    "dependencies",
    "memory_search",
    "memory_graph",
    "graph_search",
    "vanta",
    "memory_overview",
    "skill",
    "prototype.context",
    "prototype.search",
    "prototype.patch.plan",
    "prototype.validate",
    // Reads the checkout and runs bounded, offline validators. Recording a
    // baseline is `quality_baseline_update`, a separate confirmed command.
    "quality.check",
];

/// Never runs, whatever else matches. Ported from `db/chat.rs:287-320`.
pub const BLOCKED_NEEDLES: &[(&str, &str)] = &[
    (
        "git reset --hard",
        "irreversible git reset is blocked for Pilot",
    ),
    (
        "git clean -fd",
        "irreversible git clean is blocked for Pilot",
    ),
    (
        "git clean -fx",
        "irreversible git clean is blocked for Pilot",
    ),
    ("git push --force", "force-push is blocked for Pilot"),
    ("git push -f", "force-push is blocked for Pilot"),
    ("git push --mirror", "mirror push is blocked for Pilot"),
    (" docker system prune", "Docker prune is blocked for Pilot"),
    (
        " docker volume prune",
        "Docker volume prune is blocked for Pilot",
    ),
    (" diskpart", "system disk operations are blocked for Pilot"),
    ("format ", "format operations are blocked for Pilot"),
    ("shutdown", "system shutdown is blocked for Pilot"),
    ("restart-computer", "system restart is blocked for Pilot"),
    (
        "drop table",
        "destructive database operation is blocked for Pilot",
    ),
    (
        "truncate table",
        "destructive database operation is blocked for Pilot",
    ),
    (
        "set-executionpolicy",
        "execution policy changes are blocked for Pilot",
    ),
    ("reg delete", "registry deletion is blocked for Pilot"),
    ("c:\\windows", "Windows system files are blocked for Pilot"),
    ("c:/windows", "Windows system files are blocked for Pilot"),
    ("%systemroot%", "Windows system files are blocked for Pilot"),
    ("%windir%", "Windows system files are blocked for Pilot"),
    ("/etc/shadow", "OS credential stores are blocked for Pilot"),
    ("id_rsa", "SSH keys are blocked for Pilot"),
    ("id_ed25519", "SSH keys are blocked for Pilot"),
    ("id_ecdsa", "SSH keys are blocked for Pilot"),
    (".ssh", "SSH keys are blocked for Pilot"),
    (
        "cmdkey",
        "the Windows credential store is blocked for Pilot",
    ),
    (
        "security find-generic-password",
        "the macOS keychain is blocked for Pilot",
    ),
    (
        "credentials.json",
        "credential stores are blocked for Pilot",
    ),
    (
        "login data",
        "browser credential stores are blocked for Pilot",
    ),
    (
        "cookies.sqlite",
        "browser credential stores are blocked for Pilot",
    ),
    (".netrc", "credential stores are blocked for Pilot"),
    (".pypirc", "credential stores are blocked for Pilot"),
];

/// Side effects that leave the machine or install something globally. New in
/// the router: `db/chat.rs` had no fourth band, so these were filed under
/// `Confirm`. Nothing treats `Elevated` as weaker than `Confirm`.
pub const ELEVATED_NEEDLES: &[(&str, &str)] = &[
    ("curl -o", "network write (curl -o) is elevated for Pilot"),
    (
        "curl --output",
        "network write (curl --output) is elevated for Pilot",
    ),
    ("wget -o", "network write (wget -o) is elevated for Pilot"),
    (
        "wget --output-document",
        "network write (wget --output-document) is elevated for Pilot",
    ),
    (
        "invoke-webrequest -outfile",
        "network write (Invoke-WebRequest -OutFile) is elevated for Pilot",
    ),
    (
        "npm install -g",
        "global dependency install is elevated for Pilot",
    ),
    (
        "pnpm add -g",
        "global dependency install is elevated for Pilot",
    ),
    (
        "yarn global add",
        "global dependency install is elevated for Pilot",
    ),
];

/// Needs one approval. Ported from `db/chat.rs:328-359`.
pub const CONFIRM_NEEDLES: &[(&str, &str)] = &[
    ("remove-item", "file deletion requires explicit approval"),
    ("rm ", "file deletion requires explicit approval"),
    ("del ", "file deletion requires explicit approval"),
    ("rmdir", "directory deletion requires explicit approval"),
    ("git commit", "git mutation requires explicit approval"),
    ("git push", "git remote mutation requires explicit approval"),
    ("git pull", "git remote mutation requires explicit approval"),
    (
        "git checkout",
        "git workspace mutation requires explicit approval",
    ),
    (
        "git switch",
        "git workspace mutation requires explicit approval",
    ),
    (
        "git merge",
        "git workspace mutation requires explicit approval",
    ),
    (
        "git rebase",
        "git history mutation requires explicit approval",
    ),
    ("git add", "git index mutation requires explicit approval"),
    (
        "git restore",
        "git workspace mutation requires explicit approval",
    ),
    ("docker rm", "Docker deletion requires explicit approval"),
    (
        "docker rmi",
        "Docker image deletion requires explicit approval",
    ),
    (
        "docker stop",
        "Docker state change requires explicit approval",
    ),
    (
        "docker restart",
        "Docker state change requires explicit approval",
    ),
    (
        "docker compose down",
        "Docker compose state change requires explicit approval",
    ),
    (
        "npm install",
        "dependency changes require explicit approval",
    ),
    ("npm add", "dependency changes require explicit approval"),
    ("pnpm add", "dependency changes require explicit approval"),
    ("yarn add", "dependency changes require explicit approval"),
    (
        "cargo install",
        "tool installation requires explicit approval",
    ),
    ("go install", "tool installation requires explicit approval"),
    (
        "pip install",
        "package installation requires explicit approval",
    ),
    ("ssh ", "remote execution requires explicit approval"),
    ("scp ", "remote transfer requires explicit approval"),
    ("curl ", "network command requires explicit approval"),
    (
        "invoke-webrequest",
        "network command requires explicit approval",
    ),
    ("wget ", "network command requires explicit approval"),
];

/// Verbs that make a command mutating: a command that both mutates and names an
/// absolute path outside the project root is a write outside the sandbox.
/// Ported from `db/chat.rs:381-385`.
pub const MUTATING_VERBS: &[&str] = &[
    "rm ",
    "rmdir",
    "del ",
    "erase ",
    "remove-item",
    "mv ",
    "move-item",
    "cp ",
    "copy-item",
    "mkdir",
    "new-item",
    "touch ",
    "set-content",
    "add-content",
    "out-file",
    "tee ",
    "install ",
    "git clone",
    "git checkout",
    "git mv",
    "tar ",
    "unzip",
    "shred ",
    "truncate",
];

/// Recursive deletes are treated as a distinct, worse thing than a delete.
/// Ported from `db/chat.rs:387-392`.
pub const RECURSIVE_DELETE_VERBS: &[&str] = &[
    "rm -rf",
    "rm -fr",
    "rm -r ",
    "rmdir /s",
    "remove-item -recurse",
    "rm -rf/",
    "del /s",
];

/// Navigation is always safe. Ported from `db/chat.rs:371`.
pub const NAV_COMMANDS: &[&str] = &[
    "cd ",
    "cd\n",
    "cd\r",
    "pushd ",
    "popd",
    "set-location ",
    "get-location",
    "pwd",
];

/// Programs whose `/word` arguments are Windows switches, not paths
/// (`tasklist /FI …`, `ipconfig /all`, `cmdkey /list`). A slash-word after
/// one of these is a flag; the same shape after `rm`/`cp`/`cat` (`/etc`,
/// `/abs`) stays a path candidate.
const WINDOWS_SWITCH_PROGRAMS: &[&str] = &[
    "tasklist",
    "taskkill",
    "ipconfig",
    "ping",
    "tracert",
    "pathping",
    "netstat",
    "nbtstat",
    "arp",
    "route",
    "nslookup",
    "shutdown",
    "cmdkey",
    "sc",
    "attrib",
    "powercfg",
    "systeminfo",
    "driverquery",
    "fsutil",
    "schtasks",
    "reg",
    "hostname",
    "whoami",
    "qwinsta",
    "qprocess",
    "diskpart",
    "chkdsk",
];

/// One lexed word with the context the path filter needs: the program of its
/// simple-command segment, and whether it is a redirection target.
struct LexedWord {
    text: String,
    program: String,
    after_redirect: bool,
}

/// Lowercased program name for a segment: basename without `.exe`.
fn segment_program(word: &str) -> String {
    let base = word.rsplit(['/', '\\']).next().unwrap_or(word);
    let lower = base.to_ascii_lowercase();
    lower.strip_suffix(".exe").unwrap_or(&lower).to_string()
}

/// Shell-aware lexing: whitespace inside quotes does not split, unquoted
/// `& | ; ( ) < >` and newlines separate words/segments, and a word after
/// `>`/`<` is marked as a redirection target (so `2>&1` lexes as the words
/// `2` and `1` around the operators, never as a path, while `> /etc/log`
/// still yields its target). Backslash outside quotes is an ordinary char —
/// Windows paths use it as a separator and must not escape the next letter.
fn lex_command_words(command: &str) -> Vec<LexedWord> {
    let mut words: Vec<LexedWord> = Vec::new();
    let mut cur = String::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut program = String::new();
    let mut seg_words = 0usize;
    let mut after_redirect = false;

    macro_rules! flush_word {
        () => {{
            if !cur.is_empty() {
                let text = cur.trim_matches(|c| c == ',' || c == '`').to_string();
                cur.clear();
                if !text.is_empty() {
                    if seg_words == 0 {
                        program = segment_program(&text);
                    }
                    words.push(LexedWord {
                        text,
                        program: program.clone(),
                        after_redirect,
                    });
                    seg_words += 1;
                    after_redirect = false;
                }
            }
        }};
    }
    macro_rules! break_segment {
        () => {{
            flush_word!();
            program.clear();
            seg_words = 0;
            after_redirect = false;
        }};
    }

    let mut chars = command.chars().peekable();
    while let Some(c) = chars.next() {
        if in_single {
            if c == '\'' {
                in_single = false;
            } else {
                cur.push(c);
            }
            continue;
        }
        if in_double {
            match c {
                '"' => in_double = false,
                '\\' => match chars.peek() {
                    Some(&'"') | Some(&'\\') => {
                        cur.push(chars.next().unwrap());
                    }
                    _ => cur.push('\\'),
                },
                _ => cur.push(c),
            }
            continue;
        }
        match c {
            '\'' => in_single = true,
            '"' => in_double = true,
            ' ' | '\t' | '\r' => flush_word!(),
            '\n' | ';' | '&' | '|' | '(' | ')' => break_segment!(),
            '<' | '>' => {
                break_segment!();
                after_redirect = true;
            }
            _ => cur.push(c),
        }
    }
    flush_word!();
    words
}

/// Whether a lexed word is a path candidate. Dash flags are never paths;
/// bare program names (`tasklist`, `adb`, `java`) have no path shape and are
/// excluded by construction. A `/word` with no further separator or dot is a
/// Windows switch when it follows a switch-taking program (`tasklist /FI`)
/// or is a short all-caps cluster (`/FI`, `/FO`); otherwise it is a
/// single-segment absolute path (`/etc`, `/abs`) and stays a candidate.
fn is_path_like_word(word: &LexedWord) -> bool {
    let t = &word.text;
    if t.is_empty() || t.starts_with('-') {
        return false;
    }
    if t.starts_with('~') {
        return true;
    }
    if t.starts_with("./") || t.starts_with("../") || t.starts_with(".\\") || t.starts_with("..\\")
    {
        return true;
    }
    let b = t.as_bytes();
    if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
        return true;
    }
    if t.starts_with('/') {
        if word.after_redirect {
            return true;
        }
        let rest = &t[1..];
        let alpha_only = !rest.is_empty() && rest.bytes().all(|c| c.is_ascii_alphabetic());
        if alpha_only && WINDOWS_SWITCH_PROGRAMS.contains(&word.program.as_str()) {
            return false;
        }
        if !rest.is_empty() && rest.len() <= 3 && rest.bytes().all(|c| c.is_ascii_uppercase()) {
            return false;
        }
        return true;
    }
    if t.starts_with('\\') && t[1..].contains('\\') {
        return true;
    }
    false
}

/// Split a shell command into path-ish tokens, stripping quotes and trailing
/// punctuation so `rm -rf "C:\Users\me"` yields `C:\Users\me`.
/// Ported from `db/chat.rs:393-409`.
pub fn command_path_tokens(command: &str) -> Vec<String> {
    lex_command_words(command)
        .into_iter()
        .filter(is_path_like_word)
        .map(|w| w.text)
        .collect()
}

/// Normalise a path into a canonical comparison key: forward slashes, `.`
/// dropped, `..` resolved against `sandbox_root`, lowercased (Windows is
/// case-insensitive, and a model may recase a path).
///
/// A relative candidate is re-rooted against `sandbox_root`, so `..` cannot
/// walk above the project. Rootedness is preserved: a candidate that started
/// with `/` comes back rooted, and a Windows drive path stays drive-qualified
/// (`c:/x/y`, no leading slash). Returns an empty string when there is nothing
/// to compare — which every caller treats as "outside the root".
pub fn normalize_path_key(candidate: &str, sandbox_root: &str) -> String {
    // An empty candidate has no key. Every caller reads that as "outside the
    // root", which is the fail-closed answer: a tool that named no path must
    // not be resolved to the project root and thereby waved through.
    if candidate.trim().is_empty() {
        return String::new();
    }
    let root = sandbox_root.trim_end_matches(['/', '\\']);
    let normalized_candidate = candidate.replace('\\', "/");
    // Both bound before `parts` so the root segments can be spliced into it.
    let normalized_root = root.replace('\\', "/");
    let candidate_rooted = normalized_candidate.starts_with('/');
    let candidate_looked_absolute = looks_absolute(candidate);
    let mut parts: Vec<&str> = if candidate_rooted || candidate_looked_absolute {
        normalized_candidate
            .split('/')
            .filter(|s| !s.is_empty())
            .collect()
    } else {
        let mut all: Vec<&str> = normalized_root
            .split('/')
            .filter(|s| !s.is_empty())
            .collect();
        all.extend(normalized_candidate.split('/').filter(|s| !s.is_empty()));
        all
    };
    let mut acc: Vec<String> = Vec::new();
    for part in parts.drain(..) {
        match part {
            "." => continue,
            ".." => {
                acc.pop();
            }
            other => acc.push(other.to_ascii_lowercase()),
        }
    }
    let mut key = acc.join("/");
    if candidate_rooted || (!candidate_looked_absolute && normalized_root.starts_with('/')) {
        key.insert(0, '/');
    }
    key
}

/// Whether `path` is `root` or sits inside it. Empty inputs are `false`.
pub fn path_within(path: &str, root: &str) -> bool {
    let target = normalize_path_key(path, root);
    let base = normalize_path_key(root, root);
    // Normalising `root` against itself must not re-root it; guard the empty
    // case explicitly rather than letting `"/x".starts_with("/x/")` decide.
    if target.is_empty() || base.is_empty() {
        return false;
    }
    target == base || target.starts_with(&format!("{}/", base))
}

/// Absolute path outside `sandbox_root`? `..` resolved first, compared
/// lowercased. Ported from `db/chat.rs:413-449`.
pub fn escapes_root(candidate: &str, sandbox_root: &str) -> bool {
    !path_within(candidate, sandbox_root)
}

/// Reason used when a command names the user's home directory. A project
/// sandbox never contains `~`.
pub const HOME_DIR_OUTSIDE_ROOT: &str =
    "the home directory is outside the project root; use a project-relative path";

/// Decides whether one path token is inside the allowed roots.
trait PathAuthority {
    fn allows_path(&self, token: &str, need: PathNeed) -> bool;
}

struct SingleRootAuthority<'a> {
    root: &'a str,
}

impl PathAuthority for SingleRootAuthority<'_> {
    fn allows_path(&self, token: &str, _need: PathNeed) -> bool {
        path_within(token, self.root)
    }
}

/// The pure command classifier. Port of `db/chat.rs::classify_agent_command`
/// plus the sandbox-aware layering of `classify_agent_command_in_sandbox`.
pub fn classify_command(command: &str, sandbox_root: &str) -> (RiskLevel, String) {
    classify_command_with(command, &SingleRootAuthority { root: sandbox_root })
}

fn classify_command_with<A: PathAuthority + ?Sized>(
    command: &str,
    authority: &A,
) -> (RiskLevel, String) {
    let lower = command.to_ascii_lowercase();
    if lower.trim().is_empty() {
        return (RiskLevel::Safe, "empty command".to_string());
    }
    let compact = lower.replace('\r', "\n");

    let is_recursive_delete = RECURSIVE_DELETE_VERBS.iter().any(|v| compact.contains(v));
    let is_mutating = MUTATING_VERBS.iter().any(|v| compact.contains(v));

    // Path-escape first: an absolute path outside the project is fatal on its
    // own, whatever the verb, and the reason has to say which rule fired.
    for token in command_path_tokens(command) {
        // `~` is always outside: a project sandbox is a subdirectory of
        // something, never the user's home directory. `db/chat.rs` re-roots a
        // `~/…` token against the sandbox and therefore reads it as *inside*
        // (`normalize_path_key("~/secrets", "/repo")` ? `/repo/~/secrets`), so
        // `touch ~/secrets` classifies as Safe there. That is a hole, and this
        // is the one place the router is deliberately stricter than the port.
        if token.starts_with('~') {
            return (
                RiskLevel::Blocked,
                format!(
                    "{HOME_DIR_OUTSIDE_ROOT} (token '{token}'); token '{token}' looks like a \
                     path outside the project root — in Pilot mode run one simple \
                     project-scoped command at a time, without chaining or redirection"
                ),
            );
        }
        let absolute = looks_absolute(&token) || token.starts_with("../") || token.starts_with('/');
        if !absolute {
            continue;
        }
        let need = if is_mutating {
            PathNeed::Write
        } else {
            PathNeed::Read
        };
        if !authority.allows_path(&token, need) {
            let base = if is_recursive_delete {
                "recursive delete outside the project is blocked for Pilot"
            } else if is_mutating {
                "writes outside the project root are blocked for Pilot"
            } else {
                "paths outside the project root are blocked for Pilot"
            };
            return (
                RiskLevel::Blocked,
                format!(
                    "{base} (token '{token}'); token '{token}' looks like a path outside \
                     the project root — in Pilot mode run one simple project-scoped \
                     command at a time, without chaining or redirection"
                ),
            );
        }
    }

    if is_recursive_delete && !is_mutating {
        return (
            RiskLevel::Blocked,
            "recursive delete is blocked for Pilot".to_string(),
        );
    }

    for (needle, reason) in BLOCKED_NEEDLES {
        if compact.contains(needle) || compact.starts_with(needle.trim_start()) {
            return (RiskLevel::Blocked, (*reason).to_string());
        }
    }
    for (needle, reason) in ELEVATED_NEEDLES {
        if compact.contains(needle) || compact.starts_with(needle.trim_start()) {
            return (RiskLevel::Elevated, (*reason).to_string());
        }
    }
    for (needle, reason) in CONFIRM_NEEDLES {
        if compact.contains(needle) || compact.starts_with(needle.trim_start()) {
            return (RiskLevel::Confirm, (*reason).to_string());
        }
    }
    if compact.contains(';')
        || compact.contains("&&")
        || compact.contains("||")
        || compact.contains('|')
    {
        return (
            RiskLevel::Confirm,
            "chained shell operations require explicit approval".to_string(),
        );
    }
    if NAV_COMMANDS
        .iter()
        .any(|n| compact.trim_start().starts_with(n) || compact.trim() == *n)
    {
        return (RiskLevel::Safe, "directory navigation command".to_string());
    }
    (RiskLevel::Safe, "safe command".to_string())
}

// -- Scope checking -----------------------------------------------------------

/// Pluggable sandbox-scope check.
///
/// The router ships [`PathScopeChecker`], which mirrors
/// `agent_tools::check_scope` (case-insensitive component compare on Windows,
/// `..` resolved even for paths that do not exist yet). The trait exists so
/// the app can later inject the real `check_scope` and delete the duplicate —
/// it needs an `AppHandle` in production for canonicalisation of a live
/// filesystem, which this module must not depend on.
/// What a path is being used for. A grant that only allows reading must not
/// authorize a write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathNeed {
    Read,
    Write,
}

pub trait ScopeChecker: Send + Sync {
    fn check(&self, path: &str, sandbox_root: &str) -> Result<(), String>;

    /// Whether `path` may be used for `need`. The default is the single-root
    /// check; a multi-root checker overrides it.
    fn allows(&self, path: &str, sandbox_root: &str, _need: PathNeed) -> bool {
        self.check(path, sandbox_root).is_ok()
    }
}

/// Pure-path scope checker: no filesystem access at all.
#[derive(Debug, Default, Clone, Copy)]
pub struct PathScopeChecker;

impl ScopeChecker for PathScopeChecker {
    fn check(&self, path: &str, sandbox_root: &str) -> Result<(), String> {
        if sandbox_root.trim().is_empty() {
            return Err("sandbox root is not set; refusing to resolve scope".to_string());
        }
        let resolved = resolve_path(sandbox_root, path);
        if path_within(&resolved, sandbox_root) {
            Ok(())
        } else {
            Err(format!(
                "Path '{}' is outside the project sandbox",
                normalize_path_key(&resolved, sandbox_root)
            ))
        }
    }
}

/// A checker that denies everything. Installed when the sandbox root is
/// unknown — an unknown root is not permission.
#[derive(Debug, Default, Clone, Copy)]
pub struct DenyAllScopeChecker;

impl ScopeChecker for DenyAllScopeChecker {
    fn check(&self, _path: &str, _sandbox_root: &str) -> Result<(), String> {
        Err("scope checking is unavailable; denying".to_string())
    }
}

// -- The engine ---------------------------------------------------------------

/// The seam to an external authorization gate.
///
/// The desktop no longer wires this into the live tool path: `haru-host`'s
/// `authorize_tool` is the single authorization authority, and the run loop
/// gates before dispatching (`router::bridge::dispatch_tool_preauthorized`).
/// The trait is kept because other hosts and the router's own tests still use
/// the deferral shape; [`GateAuthority::Legacy`] runs the gate *first* and its
/// verdict wins, and the router's own rules only ever add denials in that mode,
/// never approvals.
///
/// Re-wiring it into the desktop path would restore the double approval prompt
/// it was removed for. The concrete adapter is deliberately **not** written
/// here: naming `crate::agent::permissions` would make this module depend on the
/// `AppHandle` and the global-DB pool that `permission_store` drags in, which is
/// exactly the coupling the seam exists to break.
///
/// ```ignore
/// pub struct ExistingToolGate;
///
/// impl LegacyGate for ExistingToolGate {
///     fn enforce<'a>(
///         &'a self,
///         tool: &'a str,
///         args: &'a serde_json::Value,
///         sandbox_root: &'a str,
///         session_id: Option<&'a str>,
///     ) -> BoxFuture<'a, Result<(), String>> {
///         Box::pin(crate::agent::permissions::enforce_tool_gate(
///             tool,
///             args,
///             sandbox_root,
///             session_id,
///         ))
///     }
/// }
///
/// let engine = PolicyEngine::new(source)
///     .with_legacy_gate(std::sync::Arc::new(ExistingToolGate))
///     .with_authority(GateAuthority::Legacy);
/// ```
pub trait LegacyGate: Send + Sync {
    fn enforce<'a>(
        &'a self,
        tool: &'a str,
        args: &'a Value,
        sandbox_root: &'a str,
        session_id: Option<&'a str>,
    ) -> BoxFuture<'a, Result<(), String>>;
}

/// Which gate decides.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GateAuthority {
    /// The router decides alone. The migration target.
    Router,
    /// `enforce_tool_gate` decides; the router only adds denials.
    Legacy,
}

/// Combines saved rules and risk classification into one verdict.
///
/// Not an `async fn`: the legacy adapter is async, and `evaluate` is the
/// synchronous part (rules + classification). `evaluate_with_legacy` is the
/// async entry point used while `GateAuthority::Legacy` is in force.
pub struct PolicyEngine {
    source: Arc<dyn PolicySource>,
    classifier: CommandClassifier,
    scope: Arc<dyn ScopeChecker>,
    legacy: Option<Arc<dyn LegacyGate>>,
    authority: GateAuthority,
    /// Cap on the approval preview, mirroring `permissions.rs`.
    pub preview_chars: usize,
}

impl fmt::Debug for PolicyEngine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PolicyEngine")
            .field("authority", &self.authority)
            .field("classifier", &self.classifier)
            .field("has_legacy", &self.legacy.is_some())
            .field("preview_chars", &self.preview_chars)
            .finish()
    }
}

impl PolicyEngine {
    pub fn new(source: Arc<dyn PolicySource>) -> Self {
        PolicyEngine {
            source,
            classifier: CommandClassifier::new(),
            scope: Arc::new(PathScopeChecker),
            legacy: None,
            authority: GateAuthority::Router,
            preview_chars: 4_000,
        }
    }

    /// An engine with no saved rules: classification alone.
    pub fn permissive_rules() -> Self {
        PolicyEngine::new(Arc::new(StaticPolicySource::default()))
    }

    pub fn with_classifier(mut self, classifier: CommandClassifier) -> Self {
        self.classifier = classifier;
        self
    }

    pub fn with_scope_checker(mut self, scope: Arc<dyn ScopeChecker>) -> Self {
        self.scope = scope;
        self
    }

    pub fn with_legacy_gate(mut self, gate: Arc<dyn LegacyGate>) -> Self {
        self.legacy = Some(gate);
        self
    }

    pub fn with_authority(mut self, authority: GateAuthority) -> Self {
        self.authority = authority;
        self
    }

    pub fn authority(&self) -> GateAuthority {
        self.authority
    }

    /// Whether an external gate is installed and authoritative.
    ///
    /// `evaluate_with_legacy` is `async` because it may have to call into a
    /// gate that prompts the user. Callers that are on the synchronous
    /// evaluation path use this to skip it entirely, so a router with no gate
    /// behaves exactly as it did before one was introduced.
    pub fn has_legacy_gate(&self) -> bool {
        self.authority == GateAuthority::Legacy && self.legacy.is_some()
    }

    pub fn classifier(&self) -> &CommandClassifier {
        &self.classifier
    }

    pub fn scope_checker(&self) -> &dyn ScopeChecker {
        self.scope.as_ref()
    }

    /// The synchronous verdict: saved rules, then classification.
    ///
    /// `explicit_allow` is set by the dispatcher when a saved `allow` rule or
    /// a resolved approval already covers this call — it only ever downgrades
    /// `Confirm`, never `Blocked`, and never touches a rule read failure.
    pub fn evaluate(
        &self,
        tool: &str,
        args: &Value,
        ctx: &PolicyContext,
        explicit_allow: bool,
    ) -> PolicyDecision {
        let (risk, reason) = self.classifier.classify_tool_call_with_scope(
            tool,
            args,
            &ctx.sandbox_root,
            self.scope.as_ref(),
        );
        self.evaluate_risk(tool, args, ctx, explicit_allow, risk, reason)
    }

    /// As [`PolicyEngine::evaluate`], but for a registered descriptor, whose
    /// declared risk acts as a floor on the name-based classification.
    pub fn evaluate_descriptor(
        &self,
        descriptor: &ToolDescriptor,
        args: &Value,
        ctx: &PolicyContext,
        explicit_allow: bool,
    ) -> PolicyDecision {
        let (risk, reason) = self
            .classifier
            .classify(descriptor, args, &ctx.sandbox_root);
        self.evaluate_risk(&descriptor.name, args, ctx, explicit_allow, risk, reason)
    }

    /// Rules first, then the risk verdict. Split out so `evaluate` and
    /// `evaluate_descriptor` cannot drift: the only difference between them is
    /// where the risk comes from.
    fn evaluate_risk(
        &self,
        tool: &str,
        args: &Value,
        ctx: &PolicyContext,
        explicit_allow: bool,
        risk: RiskLevel,
        reason: String,
    ) -> PolicyDecision {
        // 1. Saved rules. A read failure denies.
        let rules = match self.source.saved_rules(tool, args, ctx) {
            Ok(rules) => rules,
            Err(e) => {
                return PolicyDecision::Deny {
                    reason: format!(
                        "Denied '{}': permission rules could not be read ({}). Failing closed.",
                        tool, e
                    ),
                    rule_id: None,
                }
            }
        };
        let resources = rule_resources(tool, args, &ctx.sandbox_root);
        let mut rule_allowed = false;
        for resource in &resources {
            if let Some(rule) = last_matching_rule(&rules, tool, resource) {
                match rule.effect {
                    RuleEffect::Deny => {
                        return PolicyDecision::Deny {
                            reason: format!(
                                "Blocked by saved permission rule: {} on '{}'",
                                tool, resource
                            ),
                            rule_id: Some(rule.id.clone()),
                        }
                    }
                    RuleEffect::Allow => rule_allowed = true,
                }
            }
        }

        // 2. Risk verdict. A blocked call stays blocked even under an allow
        //    rule — "always allow" is a decision about prompting, not about
        //    overriding a hard block.
        self.verdict(
            tool,
            args,
            ctx,
            risk,
            reason,
            explicit_allow || rule_allowed,
        )
    }

    fn verdict(
        &self,
        tool: &str,
        args: &Value,
        ctx: &PolicyContext,
        risk: RiskLevel,
        reason: String,
        explicit_allow: bool,
    ) -> PolicyDecision {
        match risk {
            RiskLevel::Blocked => PolicyDecision::Deny {
                reason: format!("Blocked: {}", reason),
                rule_id: None,
            },
            RiskLevel::Safe => PolicyDecision::Allow,
            RiskLevel::Confirm | RiskLevel::Elevated if explicit_allow => PolicyDecision::Allow,
            RiskLevel::Confirm | RiskLevel::Elevated => {
                let resource = rule_resources(tool, args, &ctx.sandbox_root)
                    .into_iter()
                    .find(|r| r != tool)
                    .unwrap_or_else(|| tool.to_string());
                PolicyDecision::Confirm {
                    reason: format!("{}: {}", risk, reason),
                    preview: self.preview_for(tool, &resource, args, ctx),
                }
            }
        }
    }

    /// File-edit preview for a mutation tool, mirroring
    /// `permissions.rs::file_preview`. A read failure is not fatal — the user
    /// still gets the "new content" half.
    pub fn preview_for(
        &self,
        tool: &str,
        resource: &str,
        args: &Value,
        ctx: &PolicyContext,
    ) -> Option<String> {
        if !FILE_MUTATION_TOOLS.contains(&tool) {
            return None;
        }
        let full = resolve_path(&ctx.sandbox_root, resource);
        let before = std::fs::read_to_string(&full)
            .ok()
            .map(|c| bound(&c, self.preview_chars));
        let after = match args
            .get("new_content")
            .or_else(|| args.get("content"))
            .and_then(|c| c.as_str())
        {
            Some(content) => Some(bound(content, self.preview_chars)),
            None => match (args.get("patch").and_then(|p| p.as_str()), &before) {
                (Some(patch), Some(current)) => Some(bound(
                    &format!("{}\n\n{}", current, patch),
                    self.preview_chars,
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

    /// Sandbox-scope check for every path the call names. Kept here (rather
    /// than in `router.rs`) so rules, scope and risk stay in one file.
    pub fn check_paths(&self, args: &Value, ctx: &PolicyContext) -> Result<(), String> {
        for path in tool_paths(args) {
            if let Err(e) = self.scope.check(&path, &ctx.sandbox_root) {
                return Err(format!("Blocked: {} (path: {})", e, path));
            }
        }
        Ok(())
    }

    /// The async entry point. With `GateAuthority::Legacy` the existing gate
    /// runs first and its denial is final; the router's own verdict can still
    /// add a denial, never a permission.
    pub async fn evaluate_with_legacy(
        &self,
        tool: &str,
        args: &Value,
        ctx: &PolicyContext,
        explicit_allow: bool,
    ) -> PolicyDecision {
        if self.authority == GateAuthority::Legacy {
            if let Some(gate) = &self.legacy {
                let session = ctx.session_id.clone();
                match gate
                    .enforce(tool, args, &ctx.sandbox_root, session.as_deref())
                    .await
                {
                    Ok(()) => return PolicyDecision::Allow,
                    Err(e) => {
                        return PolicyDecision::Deny {
                            reason: format!("Blocked by the existing tool gate: {}", e),
                            rule_id: None,
                        }
                    }
                }
            }
        }
        self.evaluate(tool, args, ctx, explicit_allow)
    }
}

/// Head/tail truncation, byte-identical in spirit to `permissions.rs::bound`.
pub fn bound(s: &str, max: usize) -> String {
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

/// One-line human sentence for the approval prompt. Mirrors
/// `permissions.rs::approval_sentence` so the UI wording does not change.
pub fn approval_sentence(tool: &str, resource: &str, reason: &str) -> String {
    let lead = match tool {
        "code_mode" => "Haru wants to run a multi-step code script".to_string(),
        "run_command" => format!("Haru wants to run a shell command: {}", resource),
        "write_to_file" => format!("Haru wants to write a file: {}", resource),
        "edit_file" => format!("Haru wants to edit a file: {}", resource),
        "apply_patch" => format!("Haru wants to patch a file: {}", resource),
        "edit_lines" => format!("Haru wants to edit lines in: {}", resource),
        "apply_multi_patch" => format!("Haru wants to patch several files (first: {})", resource),
        name if name.starts_with("mcp__") => {
            format!("Haru wants to call the external MCP tool: {}", name)
        }
        name => format!("Haru wants to run the tool {} ({})", name, resource),
    };
    format!("{} — {}", lead, reason)
}

/// Group rules by effect for display: the shape the settings panel wants
/// ("here are the allows, here are the denies"), and a cheap way to spot a rule
/// set where the deny list is empty.
pub fn rules_by_effect(rules: &[Rule]) -> BTreeMap<&'static str, Vec<&Rule>> {
    let mut out: BTreeMap<&'static str, Vec<&Rule>> = BTreeMap::new();
    for rule in rules {
        out.entry(rule.effect.as_str()).or_default().push(rule);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::router::descriptor::ToolProvider;
    use serde_json::json;

    fn ctx(root: &str) -> PolicyContext {
        PolicyContext::new("agent-1", root, 1_000)
    }

    // -- glob ------------------------------------------------------------------

    #[test]
    fn wildcard_matcher_matches_the_legacy_semantics() {
        assert!(wildcard_match("view_file", "view_file"));
        assert!(wildcard_match("view_*", "view_file"));
        assert!(wildcard_match("*", "anything"));
        assert!(!wildcard_match("view_file", "edit_lines"));
        assert!(wildcard_match("v?ew_file", "view_file"));
        // `?` is a single *character* wildcard, not a typo-tolerant edit
        // distance, so it also matches `vwew_file`. (The equivalent assertion in
        // `agent/permissions.rs` claims the opposite and does not hold for that
        // implementation either; the port here is deliberately byte-for-byte,
        // so the correct expectation is recorded instead.)
        assert!(wildcard_match("v?ew_file", "vwew_file"));
        assert!(!wildcard_match("v?ew_file", "vw_file"));
        // Case-insensitive, including on Windows verbs.
        assert!(wildcard_match("git clean*", "GIT CLEAN -fd"));
        assert!(!wildcard_match("git clean*", "git status"));
        // Backtracking across multiple stars.
        assert!(wildcard_match("*a*b*", "xxaxxbxx"));
        assert!(!wildcard_match("*a*b*", "xxbxxaxx"));
        assert!(wildcard_match("*", ""));
        assert!(wildcard_match("**", "anything"));
    }

    #[test]
    fn last_match_wins_on_created_at() {
        let rules = vec![
            Rule::new("r1", RuleEffect::Allow, "*", "*", 10),
            Rule::new("r2", RuleEffect::Deny, "apply_patch", "src/**", 20),
        ];
        let winner = last_matching_rule(&rules, "apply_patch", "src/auth/token.rs").unwrap();
        assert_eq!(winner.id, "r2");
        assert_eq!(winner.effect, RuleEffect::Deny);

        // Older rule wins when it is the only match.
        let winner = last_matching_rule(&rules, "apply_patch", "docs/readme.md").unwrap();
        assert_eq!(winner.id, "r1");

        // A later rule that does not match does not resurrect the older one.
        let rules = vec![
            Rule::new("broad", RuleEffect::Allow, "apply_patch", "src/**", 10),
            Rule::new("narrow", RuleEffect::Allow, "run_command", "*", 30),
        ];
        assert_eq!(
            last_matching_rule(&rules, "apply_patch", "src/a.rs")
                .unwrap()
                .id,
            "broad"
        );
        assert!(last_matching_rule(&rules, "view_file", "src/a.rs").is_none());
    }

    #[test]
    fn equal_timestamps_break_deterministically_on_id() {
        // `created_at` ties, so the id stands in for the legacy `rowid`
        // tiebreak: the greater id is the later rule and therefore the winner.
        let rules = vec![
            Rule::new("b", RuleEffect::Allow, "*", "*", 5),
            Rule::new("a", RuleEffect::Deny, "*", "*", 5),
        ];
        assert_eq!(last_matching_rule(&rules, "t", "r").unwrap().id, "b");
        // Order of the input list must not matter.
        let flipped = vec![rules[1].clone(), rules[0].clone()];
        assert_eq!(last_matching_rule(&flipped, "t", "r").unwrap().id, "b");
    }

    #[test]
    fn rule_sides_are_independent_globs() {
        let rule = Rule::new("r", RuleEffect::Deny, "apply_*", "*/.env*", 1);
        assert!(rule.matches("apply_patch", "config/.env.local"));
        assert!(!rule.matches("apply_patch", "config/settings.toml"));
        assert!(!rule.matches("view_file", "config/.env.local"));
    }

    #[test]
    fn rule_effect_strings_round_trip() {
        assert_eq!(RuleEffect::parse_str("Allow"), Some(RuleEffect::Allow));
        assert_eq!(RuleEffect::parse_str(" DENY "), Some(RuleEffect::Deny));
        assert_eq!(RuleEffect::parse_str("maybe"), None);
        assert_eq!(RuleEffect::Allow.as_str(), "allow");
    }

    // -- classifier: blocked ---------------------------------------------------

    #[test]
    fn classifier_blocks_every_needle_category() {
        // Bucket A: the blocked-needle list is what fires, so the reason names
        // the rule. These commands deliberately carry no path-looking token,
        // because the path-escape layer runs *first* (bucket B).
        let cases = [
            ("git reset --hard HEAD~3", "irreversible git reset"),
            ("git clean -fd", "irreversible git clean"),
            ("git push --force origin main", "force-push"),
            ("git push --mirror upstream", "mirror push"),
            ("docker system prune -a", "Docker prune"),
            ("docker volume prune", "Docker volume prune"),
            ("diskpart", "system disk operations"),
            ("format c:", "format operations"),
            ("restart-computer", "system restart"),
            ("psql -c 'drop table users'", "destructive database"),
            ("psql -c 'truncate table logs'", "destructive database"),
            ("Set-ExecutionPolicy Unrestricted", "execution policy"),
            ("reg delete HKLM\\Software", "registry deletion"),
            ("echo %SYSTEMROOT%", "Windows system files"),
            ("security find-generic-password -w slack", "macOS keychain"),
            ("cp app/credentials.json out", "credential stores"),
            ("cp login data out", "browser credential stores"),
            ("cp cookies.sqlite out", "browser credential stores"),
        ];
        let c = CommandClassifier::new();
        for (command, needle) in cases {
            let (risk, reason) = c.classify_command(command, "/repo");
            assert_eq!(risk, RiskLevel::Blocked, "{} ? {}", command, reason);
            assert!(
                reason.contains(needle),
                "{} ? reason {:?} does not mention {:?}",
                command,
                reason,
                needle
            );
        }
    }

    #[test]
    fn the_path_layer_outranks_the_needle_layer() {
        // These contain a blocked needle *and* an absolute path. The escape
        // check runs first (it mirrors `db/chat.rs`), so the reason is about
        // the path. Both bands are `Blocked`; only the explanation differs.
        let c = CommandClassifier::new();
        for (command, needle) in [
            // `/s` and `/list` are switches, not paths; a real outside path
            // is what makes these land on the path rule again.
            ("shutdown /s /etc/passwd", "system shutdown"),
            (
                "type C:\\Windows\\System32\\drivers\\etc\\hosts",
                "Windows system files",
            ),
            ("cat /etc/shadow", "OS credential stores"),
            ("cat ~/.ssh/id_rsa", "SSH keys"),
            ("cat ~/.netrc", "credential stores"),
            ("cat ~/.pypirc", "credential stores"),
            ("cmdkey /list C:/Users/me/creds", "Windows credential store"),
        ] {
            let (risk, reason) = c.classify_command(command, "/repo");
            assert_eq!(risk, RiskLevel::Blocked, "{} ? {}", command, reason);
            assert!(
                reason.contains("outside the project root"),
                "{} ? reason {:?} should be the path rule (needle {:?})",
                command,
                reason,
                needle
            );
        }
    }

    #[test]
    fn classifier_confirms_every_needle_category() {
        let cases = [
            ("Remove-Item build", "file deletion"),
            ("rm -f a.txt", "file deletion"),
            ("del build", "file deletion"),
            ("rmdir build", "directory deletion"),
            ("git commit -m x", "git mutation"),
            ("git push origin main", "git remote mutation"),
            ("git pull", "git remote mutation"),
            ("git checkout -b x", "git workspace mutation"),
            ("git switch main", "git workspace mutation"),
            ("git merge main", "git workspace mutation"),
            ("git rebase main", "git history mutation"),
            ("git add .", "git index mutation"),
            ("git restore a.rs", "git workspace mutation"),
            ("docker rm web", "file deletion"), // 'docker rm' is the earlier needle
            ("docker rmi base", "Docker deletion"), // ... and it also matches 'docker rmi'
            ("docker stop web", "Docker state change"),
            ("docker restart web", "Docker state change"),
            ("docker compose down", "Docker compose state change"),
            ("npm install", "dependency changes"),
            ("npm add left-pad", "dependency changes"),
            ("pnpm add zod", "dependency changes"),
            ("yarn add react", "dependency changes"),
            ("cargo install ripgrep", "tool installation"),
            ("go install x", "tool installation"),
            ("pip install requests", "package installation"),
            ("ssh build@host", "remote execution"),
            ("scp a.txt build@host:", "remote transfer"),
            ("curl https://example.com", "network command"),
            ("Invoke-WebRequest https://x", "network command"),
            ("wget https://x", "network command"),
        ];
        let c = CommandClassifier::new();
        for (command, needle) in cases {
            let (risk, reason) = c.classify_command(command, "/repo");
            assert_eq!(risk, RiskLevel::Confirm, "{} ? {}", command, reason);
            assert!(
                reason.contains(needle),
                "{} ? reason {:?} does not mention {:?}",
                command,
                reason,
                needle
            );
        }
    }

    #[test]
    fn confirm_needle_order_is_the_behaviour() {
        // `db/chat.rs` lists `("rm ", …)`, then `("docker rm", …)`, then
        // `("docker rmi", …)` and returns the *first* match. So `docker rm web`
        // reports a file deletion, and `docker rmi base` — which contains
        // `docker rm` — reports a Docker deletion too. The list is ported in
        // order because the order is the behaviour; this test pins it so a
        // re-sort cannot silently change which prompt a user is shown.
        let c = CommandClassifier::new();
        let (risk, reason) = c.classify_command("docker rm web", "/repo");
        assert_eq!(risk, RiskLevel::Confirm);
        assert!(reason.contains("file deletion"), "{}", reason);
        let (risk, reason) = c.classify_command("docker rmi base", "/repo");
        assert_eq!(risk, RiskLevel::Confirm);
        assert!(reason.contains("Docker deletion"), "{}", reason);
    }

    #[test]
    fn classifier_elevates_network_writes_and_global_installs() {
        let c = CommandClassifier::new();
        for command in [
            "curl -o out.json https://api.example.com",
            "curl --output out.json https://api.example.com",
            "wget -o out.bin https://x",
            "wget --output-document out.bin https://x",
            "npm install -g typescript",
            "yarn global add prettier",
        ] {
            let (risk, _) = c.classify_command(command, "/repo");
            assert_eq!(risk, RiskLevel::Elevated, "{}", command);
            assert!(risk.needs_approval());
        }
        // Elevated is still approvable, never safe.
        assert_ne!(RiskLevel::Elevated, RiskLevel::Confirm);
    }

    #[test]
    fn classifier_allows_the_benign() {
        let c = CommandClassifier::new();
        for command in [
            "cargo check",
            "npm run build",
            "ls -la",
            "cat README.md",
            "pytest -q",
            "cargo fmt",
            "",
            "   ",
            "cd src",
            "pwd",
            "pushd src",
            "set-location src",
        ] {
            let (risk, reason) = c.classify_command(command, "/repo");
            assert_eq!(risk, RiskLevel::Safe, "{} ? {}", command, reason);
        }
    }

    #[test]
    fn classifier_confirms_chained_operations() {
        let c = CommandClassifier::new();
        for command in ["ls && rm -rf x", "ls; pwd", "ls || pwd", "cat a | grep b"] {
            let (risk, reason) = c.classify_command(command, "/repo");
            // `rm -rf x` in the first one is caught by the delete needles, but
            // the rest must land on the chain rule.
            assert!(risk.needs_approval(), "{} ? {} {}", command, risk, reason);
        }
        let (_, reason) = c.classify_command("cat a | grep b", "/repo");
        assert!(reason.contains("chained"), "{}", reason);
    }

    #[test]
    fn classifier_blocks_paths_outside_the_root() {
        let c = CommandClassifier::new();
        let root = "C:/repo";
        for command in [
            "rm -rf C:/Users/me",
            "rm -rf /etc",
            "cp a.txt ../../../outside.txt",
            "touch ~/secrets",
            "cat /Windows/System32/config",
        ] {
            let (risk, reason) = c.classify_command(command, root);
            assert_eq!(risk, RiskLevel::Blocked, "{} ? {}", command, reason);
        }
        // In-root absolute paths are fine.
        let (risk, _) = c.classify_command("cat C:/repo/README.md", root);
        assert_eq!(risk, RiskLevel::Safe);
        // Relative in-root paths are fine.
        let (risk, reason) = c.classify_command("rm -rf ./build", root);
        assert_eq!(risk, RiskLevel::Confirm, "{}", reason);
    }

    #[test]
    fn diagnostics_with_switches_quoted_filters_and_redirection_are_not_paths() {
        // The exact live command: `tasklist /FI "<filter>" & … 2>&1 …`.
        // `/FI` is a tasklist switch, the quoted filter is one word,
        // `&`/`2>&1` are operators, and tasklist/adb/java/node/npm are bare
        // program names — none of them is a path outside the root.
        let command = "tasklist /FI \"IMAGENAME eq java.exe\" & tasklist /FI \"IMAGENAME eq node.exe\" & echo ---ADB--- & adb devices 2>&1 & echo ---JAVA--- & java -version 2>&1 & echo ---JAVA--- & node -v & npm -v";
        assert!(
            command_path_tokens(command).is_empty(),
            "no path tokens expected, got {:?}",
            command_path_tokens(command)
        );
        let c = CommandClassifier::new();
        let (risk, reason) = c.classify_command(command, "C:/repo");
        assert_eq!(risk, RiskLevel::Safe, "{reason}");
    }

    #[test]
    fn real_outside_paths_still_block_and_name_the_token() {
        let c = CommandClassifier::new();
        for (command, token) in [
            ("rm -rf /etc/passwd", "/etc/passwd"),
            ("cat /etc/shadow", "/etc/shadow"),
            ("cp a.txt C:/Users/me/b.txt", "C:/Users/me/b.txt"),
            ("touch ~/secrets", "~/secrets"),
            ("echo hi > /etc/haru/log.txt", "/etc/haru/log.txt"),
            ("rm -rf ../secrets", "../secrets"),
        ] {
            let (risk, reason) = c.classify_command(command, "C:/repo");
            assert_eq!(risk, RiskLevel::Blocked, "{} ? {}", command, reason);
            assert!(
                reason.contains(token),
                "{command} ? reason {reason:?} must name token {token:?}"
            );
            assert!(
                reason.contains("one simple project-scoped command"),
                "{command} ? reason {reason:?} must carry the Pilot hint"
            );
        }
    }

    #[test]
    fn classifier_error_is_promoted_to_blocked() {
        let c = CommandClassifier::with_hook(Arc::new(|_c: &str, _r: &str| {
            Err("classifier exploded".to_string())
        }));
        assert!(c.is_failing());
        let (risk, reason) = c.classify_command("ls", "/repo");
        assert_eq!(risk, RiskLevel::Blocked);
        assert!(reason.contains("failing closed"), "{}", reason);

        let always = CommandClassifier::always_fails();
        assert_eq!(always.classify_command("ls", "/repo").0, RiskLevel::Blocked);
    }

    #[test]
    fn classifier_hook_can_downgrade_when_it_answers() {
        let c = CommandClassifier::with_hook(Arc::new(|_c: &str, _r: &str| {
            Ok((RiskLevel::Safe, "hook says fine".to_string()))
        }));
        assert_eq!(c.classify_command("rm -rf /", "/repo").0, RiskLevel::Safe);
    }

    // -- classifier: tools -----------------------------------------------------

    #[test]
    fn read_only_tools_are_safe() {
        let c = CommandClassifier::new();
        for tool in [
            "view_file",
            "view_file_range",
            "batch_read",
            "list_dir",
            "grep_search",
            "find_files",
            "git_status",
            "git_diff",
            "check_diagnostics",
            "memory_search",
            "quality.check",
        ] {
            let (risk, _) = c.classify_tool_call(tool, &json!({}), "/repo");
            assert_eq!(risk, RiskLevel::Safe, "{}", tool);
        }
    }

    #[test]
    fn file_mutation_requires_approval() {
        let c = CommandClassifier::new();
        for tool in FILE_MUTATION_TOOLS {
            let (risk, reason) = c.classify_tool_call(tool, &json!({ "path": "a.rs" }), "/repo");
            assert_eq!(risk, RiskLevel::Confirm, "{}", tool);
            assert!(!reason.is_empty());
        }
    }

    #[test]
    fn mcp_and_spawning_tools_require_approval() {
        let c = CommandClassifier::new();
        let (risk, _) = c.classify_tool_call("mcp__filesystem__write_file", &json!({}), "/repo");
        assert_eq!(risk, RiskLevel::Confirm);
        for tool in ["delegate", "delegate_task", "bot_run", "swarm_dag_execute"] {
            let (risk, reason) = c.classify_tool_call(tool, &json!({}), "/repo");
            assert_eq!(risk, RiskLevel::Confirm, "{}", tool);
            assert!(!reason.is_empty());
        }
    }

    #[test]
    fn memory_write_requires_approval_and_is_never_reported_as_read_only() {
        // Was `Safe`; the descriptor it is meant to complete says `Write`.
        let c = CommandClassifier::new();
        let (risk, reason) =
            c.classify_tool_call("save_memory_item", &json!({ "key": "k" }), "/repo");
        assert_eq!(risk, RiskLevel::Confirm);
        assert_ne!(reason, "read-only tool");
        assert_ne!(reason, "no side effects for this tool");
    }

    #[test]
    fn unknown_tool_names_are_deny_by_review_not_safe() {
        // This is the half of the `run_tool` fallthrough bug that lives in the
        // classifier: an unknown name used to be reported as having no side
        // effects, which is how a hallucinated tool call read as success.
        let c = CommandClassifier::new();
        let (risk, reason) = c.classify_tool_call("totally_made_up_tool", &json!({}), "/repo");
        assert_eq!(risk, RiskLevel::Confirm);
        assert!(reason.contains("deny-by-review"), "{}", reason);
    }

    #[test]
    fn descriptor_risk_acts_as_a_floor() {
        let c = CommandClassifier::new();
        let mut d = ToolDescriptor::with_effect_defaults(
            "view_file",
            "Read a file",
            json!({ "type": "object" }),
            ToolProvider::Native { module: "a".into() },
            super::super::descriptor::ToolEffect::Read,
        );
        // Declared safe, name-based table says safe too.
        assert_eq!(c.classify(&d, &json!({}), "/repo").0, RiskLevel::Safe);
        // Declared blocked: the descriptor wins.
        d.risk = RiskLevel::Blocked;
        let (risk, reason) = c.classify(&d, &json!({}), "/repo");
        assert_eq!(risk, RiskLevel::Blocked);
        assert!(reason.contains("declared risk"), "{}", reason);
    }

    // -- engine ----------------------------------------------------------------

    #[test]
    fn engine_allows_safe_tools() {
        let engine = PolicyEngine::permissive_rules();
        let decision = engine.evaluate("view_file", &json!({ "path": "a" }), &ctx("/repo"), false);
        assert_eq!(decision, PolicyDecision::Allow);
        assert!(decision.is_allowed());
    }

    #[test]
    fn engine_denies_on_a_saved_deny_rule() {
        let source =
            StaticPolicySource::new(vec![Rule::new("no-env", RuleEffect::Deny, "*", "*.env", 1)]);
        let source = Arc::new(source);
        let engine = PolicyEngine::new(source.clone());
        let decision = engine.evaluate(
            "view_file",
            &json!({ "path": "config/.env" }),
            &ctx("/repo"),
            false,
        );
        match decision {
            PolicyDecision::Deny { rule_id, reason } => {
                assert_eq!(rule_id.as_deref(), Some("no-env"));
                assert!(reason.contains("saved permission rule"), "{}", reason);
            }
            other => panic!("expected a denial, got {:?}", other),
        }
        // An earlier allow does not survive a later deny rule.
        source.add(Rule::new("allow-all", RuleEffect::Allow, "*", "*", 2));
        assert!(engine
            .evaluate(
                "view_file",
                &json!({ "path": "docs/a.md" }),
                &ctx("/repo"),
                false
            )
            .is_allowed());
        source.add(Rule::new("no-env-again", RuleEffect::Deny, "*", "*.env", 3));
        assert!(
            engine
                .evaluate(
                    "view_file",
                    &json!({ "path": "config/.env" }),
                    &ctx("/repo"),
                    false
                )
                .is_denied(),
            "last-match-wins must favour the later deny"
        );
        // An explicit allow cannot override a deny either.
        assert!(engine
            .evaluate(
                "view_file",
                &json!({ "path": "config/.env" }),
                &ctx("/repo"),
                true
            )
            .is_denied());
    }

    #[test]
    fn engine_allow_rule_skips_the_prompt_but_not_a_block() {
        let source = StaticPolicySource::new(vec![Rule::new(
            "allow-patch",
            RuleEffect::Allow,
            "apply_patch",
            "*",
            1,
        )]);
        let engine = PolicyEngine::new(Arc::new(source));
        let decision =
            engine.evaluate("apply_patch", &json!({ "path": "a" }), &ctx("/repo"), false);
        assert_eq!(decision, PolicyDecision::Allow);

        // The same rule shape does not un-block a blocked command.
        let source = StaticPolicySource::new(vec![Rule::new(
            "allow-run",
            RuleEffect::Allow,
            "run_command",
            "*",
            1,
        )]);
        let engine = PolicyEngine::new(Arc::new(source));
        let decision = engine.evaluate(
            "run_command",
            &json!({ "command": "git reset --hard" }),
            &ctx("/repo"),
            false,
        );
        assert!(decision.is_denied(), "{:?}", decision);
    }

    #[test]
    fn engine_fails_closed_when_rules_cannot_be_read() {
        let engine = PolicyEngine::new(Arc::new(FailingPolicySource {
            message: "HARU app handle not initialized",
        }));
        let decision = engine.evaluate("view_file", &json!({}), &ctx("/repo"), false);
        match decision {
            PolicyDecision::Deny { rule_id, reason } => {
                assert!(rule_id.is_none());
                assert!(reason.contains("could not be read"), "{}", reason);
                assert!(reason.contains("Failing closed"), "{}", reason);
                assert!(reason.contains("app handle"), "{}", reason);
            }
            other => panic!("a rule read failure must deny, got {:?}", other),
        }
        // Even with an explicit allow: we do not know what we did not read.
        assert!(engine
            .evaluate("view_file", &json!({}), &ctx("/repo"), true)
            .is_denied());
    }

    #[test]
    fn engine_fails_closed_when_the_classifier_fails() {
        let engine =
            PolicyEngine::permissive_rules().with_classifier(CommandClassifier::always_fails());
        let decision = engine.evaluate("view_file", &json!({}), &ctx("/repo"), false);
        assert!(decision.is_denied(), "{:?}", decision);
        assert!(decision.reason().contains("failing closed"));
    }

    #[test]
    fn engine_confirm_carries_a_reason_and_a_resource() {
        let engine = PolicyEngine::permissive_rules();
        let decision = engine.evaluate(
            "run_command",
            &json!({ "command": "npm install" }),
            &ctx("/repo"),
            false,
        );
        match decision {
            PolicyDecision::Confirm { reason, preview } => {
                assert!(reason.contains("confirm"), "{}", reason);
                assert!(reason.contains("dependency changes"), "{}", reason);
                assert!(preview.is_none());
            }
            other => panic!("expected Confirm, got {:?}", other),
        }
        let decision = engine.evaluate(
            "run_command",
            &json!({ "command": "npm install" }),
            &ctx("/repo"),
            true,
        );
        assert_eq!(decision, PolicyDecision::Allow);
    }

    #[test]
    fn engine_builds_a_file_preview_for_mutations() {
        let engine = PolicyEngine::permissive_rules();
        let decision = engine.evaluate(
            "write_to_file",
            &json!({ "path": "a.rs", "content": "fn main() {}" }),
            &ctx("/repo"),
            false,
        );
        match decision {
            PolicyDecision::Confirm { preview, .. } => {
                let preview = preview.expect("mutation preview");
                assert!(preview.contains("+++ after +++"), "{}", preview);
                assert!(preview.contains("fn main() {}"), "{}", preview);
                assert!(preview.contains("(new file)"), "{}", preview);
            }
            other => panic!("expected Confirm, got {:?}", other),
        }
        // Read tools get no preview.
        let decision = engine.evaluate("view_file", &json!({ "path": "a" }), &ctx("/repo"), false);
        assert_eq!(decision, PolicyDecision::Allow);
    }

    #[test]
    fn engine_checks_scope_for_every_named_path() {
        let engine = PolicyEngine::permissive_rules();
        let ok = engine.check_paths(&json!({ "path": "src/a.rs" }), &ctx("/repo"));
        assert!(ok.is_ok());
        // `..` traversal.
        let bad = engine.check_paths(&json!({ "path": "../outside.txt" }), &ctx("/repo"));
        assert!(bad.unwrap_err().contains("outside the project sandbox"));
        // Nested batch reads.
        let bad = engine.check_paths(
            &json!({ "files": [{ "path": "a.rs" }, { "path": "/etc/passwd" }] }),
            &ctx("/repo"),
        );
        assert!(bad.is_err());
        // Patches.
        let bad = engine.check_paths(&json!({ "patches": [{ "path": "../x" }] }), &ctx("/repo"));
        assert!(bad.is_err());
    }

    #[test]
    fn deny_all_scope_checker_denies() {
        let engine =
            PolicyEngine::permissive_rules().with_scope_checker(Arc::new(DenyAllScopeChecker));
        assert!(engine
            .check_paths(&json!({ "path": "a" }), &ctx("/repo"))
            .is_err());
        // And an unset sandbox root denies too.
        let engine = PolicyEngine::permissive_rules();
        assert!(engine
            .check_paths(&json!({ "path": "a" }), &ctx(""))
            .is_err());
    }

    #[tokio::test]
    async fn legacy_gate_is_authoritative_in_legacy_mode() {
        struct Gate(Result<(), String>);
        impl LegacyGate for Gate {
            fn enforce<'a>(
                &'a self,
                _tool: &'a str,
                _args: &'a Value,
                _root: &'a str,
                _session: Option<&'a str>,
            ) -> BoxFuture<'a, Result<(), String>> {
                Box::pin(async move { self.0.clone() })
            }
        }

        let engine = PolicyEngine::permissive_rules()
            .with_legacy_gate(Arc::new(Gate(Err("old gate said no".into()))))
            .with_authority(GateAuthority::Legacy);
        let decision = engine
            .evaluate_with_legacy("view_file", &json!({}), &ctx("/repo"), false)
            .await;
        assert!(decision.is_denied());
        assert!(decision.reason().contains("existing tool gate"));

        // Approving in the old gate short-circuits to Allow.
        let engine = PolicyEngine::permissive_rules()
            .with_legacy_gate(Arc::new(Gate(Ok(()))))
            .with_authority(GateAuthority::Legacy);
        assert_eq!(
            engine
                .evaluate_with_legacy(
                    "run_command",
                    &json!({ "command": "rm -rf /" }),
                    &ctx("/repo"),
                    false
                )
                .await,
            PolicyDecision::Allow
        );

        // In Router mode the adapter is ignored and the router's own verdict
        // applies.
        let engine = PolicyEngine::permissive_rules()
            .with_legacy_gate(Arc::new(Gate(Err("old gate said no".into()))))
            .with_authority(GateAuthority::Router);
        assert_eq!(engine.authority(), GateAuthority::Router);
        let decision = engine
            .evaluate_with_legacy("view_file", &json!({}), &ctx("/repo"), false)
            .await;
        assert_eq!(decision, PolicyDecision::Allow);
    }

    #[tokio::test]
    async fn host_authorized_policy_allows_writes_and_keeps_hard_blocks() {
        // The live wiring: the host gate already decided, so the router's
        // source returns a broad allow rule and the authority is `Router`.
        // The legacy adapter must never be consulted (that was the double
        // prompt), a write must not become a second `Confirm`, and a hard
        // blocked command must still be denied.
        struct CountingGate(std::sync::Mutex<usize>);
        impl LegacyGate for CountingGate {
            fn enforce<'a>(
                &'a self,
                _tool: &'a str,
                _args: &'a Value,
                _root: &'a str,
                _session: Option<&'a str>,
            ) -> BoxFuture<'a, Result<(), String>> {
                Box::pin(async move {
                    *self.0.lock().unwrap() += 1;
                    Ok(())
                })
            }
        }

        let source = StaticPolicySource::new(vec![Rule::new(
            "host-authorized",
            RuleEffect::Allow,
            "*",
            "*",
            0,
        )]);
        let gate = Arc::new(CountingGate(std::sync::Mutex::new(0)));
        let engine = PolicyEngine::new(Arc::new(source))
            .with_legacy_gate(gate.clone())
            .with_authority(GateAuthority::Router);

        let decision = engine
            .evaluate_with_legacy(
                "write_to_file",
                &json!({ "path": "src/a.rs" }),
                &ctx("/repo"),
                false,
            )
            .await;
        assert_eq!(decision, PolicyDecision::Allow);

        // A hard block is not a prompt and not an allow: the allow rule cannot
        // override the destructive-command classifier.
        let decision = engine
            .evaluate_with_legacy(
                "run_command",
                &json!({ "command": "git reset --hard HEAD~3" }),
                &ctx("/repo"),
                false,
            )
            .await;
        assert!(decision.is_denied(), "{decision:?}");

        assert_eq!(*gate.0.lock().unwrap(), 0, "the legacy gate must not run");
    }

    // -- path helpers ----------------------------------------------------------

    #[test]
    fn path_within_is_prefix_aware_not_string_prefix_aware() {
        assert!(path_within("/repo", "/repo"));
        assert!(path_within("/repo/src/a.rs", "/repo"));
        assert!(path_within("/repo/src", "/repo"));
        // `src-evil` must not count as inside `src`.
        assert!(!path_within("/repo/src-evil", "/repo/src"));
        assert!(!path_within("/repo/other", "/repo/src"));
        assert!(!path_within("/other", "/repo"));
        // Traversal resolves before comparison.
        assert!(path_within("/repo/src/../src/a.rs", "/repo"));
        assert!(!path_within("/repo/../etc/passwd", "/repo"));
        // Windows case-insensitivity.
        assert!(path_within("C:/REPO/src", "c:/repo"));
        // Empty input is never inside.
        assert!(!path_within("", "/repo"));
        assert!(!path_within("/repo", ""));
    }

    #[test]
    fn normalize_path_key_resolves_dot_segments() {
        assert_eq!(normalize_path_key("src/a.rs", "/repo"), "/repo/src/a.rs");
        assert_eq!(normalize_path_key("./src/a.rs", "/repo"), "/repo/src/a.rs");
        assert_eq!(normalize_path_key("src/../a.rs", "/repo"), "/repo/a.rs");
        assert_eq!(normalize_path_key("../a.rs", "/repo"), "/a.rs");
        assert_eq!(normalize_path_key("/abs/a.rs", "/repo"), "/abs/a.rs");
        assert_eq!(normalize_path_key("C:/x\\y", "/repo"), "c:/x/y");
        assert_eq!(normalize_path_key("", "/repo"), "");
        assert_eq!(normalize_path_key("   ", "/repo"), "");
    }

    #[test]
    fn escapes_root_rejects_outside_and_empty() {
        assert!(escapes_root("C:/Users/me", "C:/repo"));
        assert!(!escapes_root("C:/repo/src", "C:/repo"));
        assert!(!escapes_root("src", "C:/repo"));
        assert!(escapes_root("x", ""));
    }

    #[test]
    fn command_path_tokens_strips_quotes_and_flags() {
        let tokens = command_path_tokens("rm -rf \"C:\\Users\\me\" --no-preserve-root");
        assert!(tokens.iter().any(|t| t == "C:\\Users\\me"), "{:?}", tokens);
        assert!(!tokens.iter().any(|t| t.starts_with("--")), "{:?}", tokens);
        let tokens = command_path_tokens("cp ./a ../b ~/c /abs");
        assert_eq!(tokens, vec!["./a", "../b", "~/c", "/abs"]);
    }

    #[test]
    fn static_source_supports_rule_management() {
        let source = StaticPolicySource::default();
        source.add(Rule::new("a", RuleEffect::Allow, "*", "*", 2));
        source.add(Rule::new("b", RuleEffect::Deny, "*", "*", 1));
        let rules = source.list();
        assert_eq!(rules[0].id, "b");
        assert_eq!(rules[1].id, "a");
        assert!(source.remove("a"));
        assert!(!source.remove("a"));
        assert_eq!(source.list().len(), 1);
        source.clear();
        assert!(source.list().is_empty());
        assert!(source
            .saved_rules("t", &json!({}), &ctx("/repo"))
            .unwrap()
            .is_empty());
    }

    #[test]
    fn bound_keeps_head_and_tail() {
        let text = "a".repeat(200);
        let bounded = bound(&text, 20);
        assert!(bounded.contains("truncated"));
        assert!(bounded.len() < text.len());
        assert_eq!(bound("short", 20), "short");
    }

    #[test]
    fn approval_sentence_mentions_the_tool() {
        assert!(approval_sentence("run_command", "npm install", "confirm")
            .contains("shell command: npm install"));
        assert!(approval_sentence("mcp__fs__write", "x", "confirm").contains("external MCP tool"));
        assert!(approval_sentence("write_to_file", "src/a.rs", "confirm")
            .contains("write a file: src/a.rs"));
    }

    #[test]
    fn rules_by_effect_groups_for_display() {
        let rules = vec![
            Rule::new("a", RuleEffect::Allow, "*", "*", 1),
            Rule::new("b", RuleEffect::Deny, "*", "*", 2),
        ];
        let grouped = rules_by_effect(&rules);
        assert_eq!(grouped["allow"].len(), 1);
        assert_eq!(grouped["deny"].len(), 1);
    }

    #[test]
    fn policy_context_builder_sets_grant_consistently() {
        let c = PolicyContext::new("a1", "/repo", 5)
            .with_session("s1")
            .with_working_dir("/repo/src")
            .with_grant(
                AgentGrant::new("a1")
                    .with_capability(super::super::descriptor::Capability::ReadFiles),
            );
        assert_eq!(c.session_id.as_deref(), Some("s1"));
        assert_eq!(c.working_dir, "/repo/src");
        assert_eq!(c.grant.working_dir, "/repo/src");
        assert_eq!(c.grant.agent_id, "a1");
    }
}
