//! The unified tool descriptor: one record that says what a tool is, where it
//! came from, what it can do, what it is allowed to touch and how risky it is.
//!
//! Before this type the product had three parallel vocabularies for the same
//! concepts:
//!
//! | concept | where it lived | shape |
//! |---|---|---|
//! | tool metadata | `swarm/llm.rs::default_tool_schemas` | bare `serde_json` |
//! | risk | `db/chat.rs::CommandRisk` | 3 bands, `String` needles |
//! | allow/deny | `agent/permissions.rs` + `permission_store` | tool-name string lists |
//!
//! A `ToolDescriptor` collapses all three so that registration, exposure,
//! policy and execution all read the same record. Nothing here executes
//! anything; `descriptor` is pure data plus the validation that keeps the
//! data honest.
//!
//! # `Capability`
//!
//! This module defines its own `Capability` enum on purpose. `vanta`'s
//! `crate::vanta::service::Capability` is owned by another workstream and this
//! module must not couple to it (the router is meant to outlive any one
//! agent-policy subsystem). The variant set was chosen to be identical to
//! vanta's, variant for variant, in the same declaration order, so that
//! `as_str()` values agree and a profile can be translated by name without a
//! lookup table:
//!
//! | this module | vanta `service.rs` | notes |
//! |---|---|---|
//! | `ReadFiles` | `ReadFiles` | `view_file`, `batch_read` |
//! | `SearchCode` | `SearchCode` | `grep_search`, `find_files`, `list_dir` |
//! | `ModifyFiles` | `ModifyFiles` | `write_to_file`, `apply_patch`, … |
//! | `ExecuteCommands` | `ExecuteCommands` | `run_command` |
//! | `GitRead` | `GitRead` | `git_status`, `git_diff` |
//! | `GitWrite` | `GitWrite` | commit / branch / push |
//! | `Network` | `Network` | `search_web`, `curl` |
//! | `UseMcp` | `UseMcp` | any `mcp__<server>__<tool>` |
//! | `SpawnAgent` | `SpawnAgent` | `delegate`, `swarm_dag_execute` |
//!
//! Both enums serialise to the same snake_case strings and both are
//! append-only wire formats, so the migration is a rename of the type
//! (`vanta::Capability` ? `router::Capability`) plus deleting the duplicate,
//! not a data migration. See `crate::router::docs` in `mod.rs`.
//!
//! # Fail-closed by construction
//!
//! `validate()` rejects a descriptor that would be *implicitly* reachable:
//! an empty name, a schema that is not an object schema, a zero/absurd
//! timeout, an empty path scope, and — importantly — a descriptor with **no**
//! required capabilities. "No capabilities" would mean "every agent gets this
//! tool", which is exactly the class of bug a gate exists to prevent.

use serde_json::{Map, Value};
use std::collections::BTreeSet;
use std::fmt;

/// Shortest accepted tool timeout. A tool that must be instant does not exist.
pub const MIN_TIMEOUT_MS: u64 = 1;
/// Longest accepted tool timeout. Anything longer is a stuck subprocess.
pub const MAX_TIMEOUT_MS: u64 = 600_000;
/// Timeout applied when a descriptor does not name one.
pub const DEFAULT_TIMEOUT_MS: u64 = 120_000;
/// Tool names are LLM-visible tokens; a long one is a description, not a name.
pub const MAX_TOOL_NAME_LEN: usize = 128;

// -- Capability ---------------------------------------------------------------

/// A permission an agent must hold before a tool may even be offered to it.
///
/// Ordered by blast radius rather than alphabetically so that a `BTreeSet`
/// serialises in a stable, readable order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Capability {
    /// Read file contents (`view_file`, `batch_read`, `read_lines`).
    ReadFiles,
    /// Search the repository (`grep_search`, `rg_search`, `find_files`, `list_dir`).
    SearchCode,
    /// Create or change file contents (`write_to_file`, `apply_patch`, `edit_lines`).
    ModifyFiles,
    /// Run a process (`run_command`).
    ExecuteCommands,
    /// Read git state (`git_status`, `git_diff`).
    GitRead,
    /// Move git state (commit, checkout, push).
    GitWrite,
    /// Reach the network (`search_web`, `curl`, MCP servers that do HTTP).
    Network,
    /// Call a connected MCP server (`mcp__<server>__<tool>`).
    UseMcp,
    /// Spawn another agent (`delegate`, `swarm_dag_execute`).
    SpawnAgent,
}

impl Capability {
    /// Every capability, in declaration order.
    pub const ALL: [Capability; 9] = [
        Capability::ReadFiles,
        Capability::SearchCode,
        Capability::ModifyFiles,
        Capability::ExecuteCommands,
        Capability::GitRead,
        Capability::GitWrite,
        Capability::Network,
        Capability::UseMcp,
        Capability::SpawnAgent,
    ];

    /// Stable snake_case spelling. This is a wire format (config, DB rows,
    /// prompt text) and is append-only.
    pub const fn as_str(self) -> &'static str {
        match self {
            Capability::ReadFiles => "read_files",
            Capability::SearchCode => "search_code",
            Capability::ModifyFiles => "modify_files",
            Capability::ExecuteCommands => "execute_commands",
            Capability::GitRead => "git_read",
            Capability::GitWrite => "git_write",
            Capability::Network => "network",
            Capability::UseMcp => "use_mcp",
            Capability::SpawnAgent => "spawn_agent",
        }
    }

    /// Parse the spelling from [`Capability::as_str`].
    pub fn parse_str(name: &str) -> Option<Capability> {
        let want = name.trim().to_ascii_lowercase();
        Capability::ALL.into_iter().find(|c| c.as_str() == want)
    }
}

impl fmt::Display for Capability {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

// -- ToolProvider -------------------------------------------------------------

/// Where a tool's implementation lives.
///
/// The namespace is the stable identity used in logs, claims and the UI:
/// `haru.<tool>`, `mcp.<server>.<tool>`, `python.<worker>.<tool>`,
/// `vanta.<tool>`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ToolProvider {
    /// A Rust arm in this app (`swarm::tools::run_tool` today).
    Native {
        /// Owning module, e.g. `agent_tools`, `swarm`.
        module: String,
    },
    /// An MCP server reachable through `McpManager`.
    Mcp {
        /// Server name as registered with the MCP manager.
        server: String,
    },
    /// A Python worker process.
    Python {
        /// Worker name, e.g. `pdf`.
        worker: String,
    },
    /// VANTA world-state tools.
    Vanta,
}

impl ToolProvider {
    /// The namespace *prefix* for this provider, without the tool name.
    pub fn prefix(&self) -> String {
        match self {
            ToolProvider::Native { .. } => "haru".to_string(),
            ToolProvider::Mcp { server } => format!("mcp.{}", server),
            ToolProvider::Python { worker } => format!("python.{}", worker),
            ToolProvider::Vanta => "vanta".to_string(),
        }
    }

    /// Dotted namespace for `tool_name`, e.g. `mcp.filesystem.write_file`.
    pub fn namespace(&self, tool_name: &str) -> String {
        format!("{}.{}", self.prefix(), tool_name)
    }

    /// The provider-local segment this tool belongs to (module / server /
    /// worker), used for relevance filtering and for group-by queries.
    pub fn segment(&self) -> &str {
        match self {
            ToolProvider::Native { module } => module,
            ToolProvider::Mcp { server } => server,
            ToolProvider::Python { worker } => worker,
            ToolProvider::Vanta => "vanta",
        }
    }

    /// Stable one-word label, used in error messages and duplicate reports.
    pub fn label(&self) -> String {
        match self {
            ToolProvider::Native { module } => format!("native:{}", module),
            ToolProvider::Mcp { server } => format!("mcp:{}", server),
            ToolProvider::Python { worker } => format!("python:{}", worker),
            ToolProvider::Vanta => "vanta".to_string(),
        }
    }

    /// Validate a provider segment (MCP server / Python worker / module name).
    ///
    /// `__` is **rejected**: the MCP wire format is `mcp__<server>__<tool>`,
    /// parsed with `split_once("__")` (`swarm/tools.rs:606`). A server
    /// called `my__server` would be unparseable, and a name containing `.`
    /// would collide in the dotted namespace.
    pub fn validate_segment(kind: &str, value: &str) -> Result<(), DescriptorError> {
        if value.is_empty() {
            return Err(DescriptorError::BadProviderSegment {
                kind: kind.to_string(),
                value: value.to_string(),
                problem: "segment is empty".to_string(),
            });
        }
        if value.len() > 64 {
            return Err(DescriptorError::BadProviderSegment {
                kind: kind.to_string(),
                value: value.to_string(),
                problem: "segment is longer than 64 characters".to_string(),
            });
        }
        if value.contains("__") {
            return Err(DescriptorError::BadProviderSegment {
                kind: kind.to_string(),
                value: value.to_string(),
                problem: "'__' is reserved: it separates the segments of \
                          mcp__<server>__<tool> and would make the name unparseable"
                    .to_string(),
            });
        }
        if value.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err(DescriptorError::BadProviderSegment {
                kind: kind.to_string(),
                value: value.to_string(),
                problem: "segment contains whitespace or control characters".to_string(),
            });
        }
        if value.contains('.') {
            return Err(DescriptorError::BadProviderSegment {
                kind: kind.to_string(),
                value: value.to_string(),
                problem: "'.' is reserved: it separates the dotted namespace".to_string(),
            });
        }
        Ok(())
    }

    /// Validate the MCP wire form `mcp__<server>__<tool>` and check that the
    /// embedded server matches the declared provider. Catching this at
    /// registration is what stops a typo'd server from becoming an
    /// un-dispatchable tool that reports success (see `router.rs`).
    pub fn validate_mcp_name(&self, name: &str) -> Result<String, DescriptorError> {
        let server = match self {
            ToolProvider::Mcp { server } => server,
            other => {
                return Err(DescriptorError::McpNameMismatch {
                    name: name.to_string(),
                    expected_server: None,
                    found_server: Some(other.label()),
                })
            }
        };
        ToolProvider::validate_segment("MCP server", server)?;
        let rest = name
            .strip_prefix("mcp__")
            .ok_or_else(|| DescriptorError::McpNameMismatch {
                name: name.to_string(),
                expected_server: Some(server.clone()),
                found_server: None,
            })?;
        // `split_once` — the *first* `__` separates server from tool, so a
        // tool name may itself contain `__` but the server may not.
        let (found_server, tool) =
            rest.split_once("__")
                .ok_or_else(|| DescriptorError::McpNameMismatch {
                    name: name.to_string(),
                    expected_server: Some(server.clone()),
                    found_server: None,
                })?;
        if found_server.is_empty() || tool.is_empty() {
            return Err(DescriptorError::McpNameMismatch {
                name: name.to_string(),
                expected_server: Some(server.clone()),
                found_server: Some(found_server.to_string()),
            });
        }
        if found_server != server {
            return Err(DescriptorError::McpNameMismatch {
                name: name.to_string(),
                expected_server: Some(server.clone()),
                found_server: Some(found_server.to_string()),
            });
        }
        Ok(tool.to_string())
    }
}

impl fmt::Display for ToolProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.label())
    }
}

// -- Effect / risk ------------------------------------------------------------

/// What a tool does to the world, independent of *what* it is called.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ToolEffect {
    /// Observes without changing anything.
    Read,
    /// Changes the working tree or a file.
    Write,
    /// Runs a process on the host.
    Execute,
    /// Leaves the machine: network, MCP, remote APIs.
    External,
    /// Creates more work (sub-agent, DAG).
    Spawn,
}

impl ToolEffect {
    /// Whether the tool can change observable state. Drives both the approval
    /// surface and whether the dispatcher takes a resource claim.
    pub fn is_mutation(self) -> bool {
        !matches!(self, ToolEffect::Read)
    }

    /// The capabilities a tool of this effect normally needs. Used by
    /// `ToolDescriptor::with_effect_defaults`; a descriptor may still declare
    /// a wider or narrower set, and `validate()` refuses an empty one.
    ///
    /// `Read` asks for `ReadFiles` only — *not* `SearchCode`. A plain
    /// `view_file` has no business requiring the ability to grep the repo, and
    /// collapsing the two would hide every read tool from a reader-only grant.
    /// Search-shaped tools (`grep_search`, `find_files`, `list_dir`) add
    /// `SearchCode` explicitly.
    pub const fn required_capabilities(self) -> &'static [Capability] {
        match self {
            ToolEffect::Read => &[Capability::ReadFiles],
            ToolEffect::Write => &[Capability::ReadFiles, Capability::ModifyFiles],
            ToolEffect::Execute => &[Capability::ExecuteCommands],
            ToolEffect::External => &[Capability::Network],
            ToolEffect::Spawn => &[Capability::SpawnAgent],
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            ToolEffect::Read => "read",
            ToolEffect::Write => "write",
            ToolEffect::Execute => "execute",
            ToolEffect::External => "external",
            ToolEffect::Spawn => "spawn",
        }
    }
}

/// Four-band risk. `db::chat::CommandRisk` has three; the extra band is
/// `Elevated` = "needs approval *and* should be surfaced prominently" (network
/// writes, global installs). Nothing in the policy treats `Elevated` as
/// weaker than `Confirm` — see `policy.rs`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RiskLevel {
    /// No side effects that matter.
    Safe,
    /// Side effects the user should see once.
    Confirm,
    /// Side effects that leave the machine or reach outside the project.
    Elevated,
    /// Never runs.
    Blocked,
}

impl RiskLevel {
    pub const fn as_str(self) -> &'static str {
        match self {
            RiskLevel::Safe => "safe",
            RiskLevel::Confirm => "confirm",
            RiskLevel::Elevated => "elevated",
            RiskLevel::Blocked => "blocked",
        }
    }

    /// Translation from the three-band `db::chat::CommandRisk` vocabulary the
    /// frontend renders today. `Elevated` has no legacy spelling; it is new
    /// information, so nothing maps onto it here.
    pub fn from_legacy_label(label: &str) -> Option<RiskLevel> {
        match label.trim().to_ascii_lowercase().as_str() {
            "safe" => Some(RiskLevel::Safe),
            "confirm" => Some(RiskLevel::Confirm),
            "blocked" => Some(RiskLevel::Blocked),
            _ => None,
        }
    }

    /// Whether the call may not proceed without a human decision.
    pub fn needs_approval(self) -> bool {
        !matches!(self, RiskLevel::Safe)
    }
}

impl fmt::Display for RiskLevel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

// -- Descriptor ---------------------------------------------------------------

/// Everything the router knows about one tool.
///
/// `name` is the **wire name the model emits** — `apply_patch`,
/// `mcp__filesystem__write_file` — because that is what `DispatchRequest::tool`
/// carries and what `swarm::tools::run_tool` matches on. For an MCP provider
/// the name must be the full `mcp__<server>__<tool>` form and the server half
/// must equal the provider's server; `validate()` enforces both.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolDescriptor {
    pub name: String,
    pub description: String,
    /// JSON Schema for the arguments. Must be an *object* schema.
    pub parameters: Value,
    pub provider: ToolProvider,
    pub effect: ToolEffect,
    /// Capabilities an agent must hold for this tool to be exposed.
    pub capabilities: BTreeSet<Capability>,
    pub risk: RiskLevel,
    pub enabled: bool,
    pub timeout_ms: u64,
    /// Path scope for path tools: a project-relative path prefix the agent's
    /// working dir must sit inside. `None` = "not path-scoped".
    pub scope: Option<String>,
}

impl ToolDescriptor {
    /// Minimal descriptor. Callers must add capabilities (or use
    /// [`ToolDescriptor::with_effect_defaults`]) before `validate()` passes.
    pub fn new(
        name: impl Into<String>,
        description: impl Into<String>,
        parameters: Value,
        provider: ToolProvider,
    ) -> Self {
        ToolDescriptor {
            name: name.into(),
            description: description.into(),
            parameters,
            provider,
            effect: ToolEffect::Read,
            capabilities: BTreeSet::new(),
            risk: RiskLevel::Confirm,
            enabled: true,
            timeout_ms: DEFAULT_TIMEOUT_MS,
            scope: None,
        }
    }

    /// Descriptor with the effect's default capability set — the common case,
    /// and safe because `validate()` then has something to check.
    pub fn with_effect_defaults(
        name: impl Into<String>,
        description: impl Into<String>,
        parameters: Value,
        provider: ToolProvider,
        effect: ToolEffect,
    ) -> Self {
        let mut d = ToolDescriptor::new(name, description, parameters, provider);
        d.effect = effect;
        d.capabilities = effect.required_capabilities().iter().copied().collect();
        d.risk = default_risk(effect);
        d
    }

    pub fn with_description(mut self, description: impl Into<String>) -> Self {
        self.description = description.into();
        self
    }

    pub fn with_effect(mut self, effect: ToolEffect) -> Self {
        self.effect = effect;
        self
    }

    pub fn with_capability(mut self, capability: Capability) -> Self {
        self.capabilities.insert(capability);
        self
    }

    pub fn with_capabilities<I: IntoIterator<Item = Capability>>(mut self, caps: I) -> Self {
        self.capabilities.extend(caps);
        self
    }

    /// Replace the capability set outright, discarding the effect's defaults.
    ///
    /// Needed whenever the effect's default is wrong for the tool. An MCP tool
    /// is the standing example: `ToolEffect::External` defaults to `Network`,
    /// but an MCP server is just as often a local filesystem or a stdio
    /// process, so MCP tools declare `UseMcp` and add `Network` only when the
    /// specific server really does make HTTP calls.
    pub fn with_only_capabilities<I: IntoIterator<Item = Capability>>(mut self, caps: I) -> Self {
        self.capabilities = caps.into_iter().collect();
        self
    }

    pub fn with_risk(mut self, risk: RiskLevel) -> Self {
        self.risk = risk;
        self
    }

    pub fn with_timeout_ms(mut self, timeout_ms: u64) -> Self {
        self.timeout_ms = timeout_ms;
        self
    }

    pub fn with_scope(mut self, scope: impl Into<String>) -> Self {
        self.scope = Some(scope.into());
        self
    }

    pub fn with_enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    pub fn disable(mut self) -> Self {
        self.enabled = false;
        self
    }

    /// Whether the tool can change observable state.
    pub fn is_mutation(&self) -> bool {
        self.effect.is_mutation()
    }

    /// `mcp.<server>.<tool>` style identity, for logs and claims.
    pub fn namespace(&self) -> String {
        self.provider.namespace(&self.name)
    }

    /// Provider-local tool name: the tool half of an MCP wire name, or the
    /// whole name for every other provider.
    pub fn local_name(&self) -> String {
        match self.provider {
            ToolProvider::Mcp { .. } => self
                .name
                .strip_prefix("mcp__")
                .and_then(|rest| rest.split_once("__").map(|(_, tool)| tool))
                .unwrap_or(&self.name)
                .to_string(),
            _ => self.name.clone(),
        }
    }

    /// Check every invariant a descriptor must satisfy before it may be
    /// registered. Returns the *first* problem; the registry rejects the
    /// whole descriptor rather than registering a partly-valid one.
    pub fn validate(&self) -> Result<(), DescriptorError> {
        validate_tool_name(&self.name)?;
        if self.description.trim().is_empty() {
            return Err(DescriptorError::EmptyDescription);
        }
        if self.description.chars().count() > 4_000 {
            return Err(DescriptorError::DescriptionTooLong(
                self.description.chars().count(),
            ));
        }
        validate_object_schema(&self.parameters)?;
        if self.timeout_ms < MIN_TIMEOUT_MS || self.timeout_ms > MAX_TIMEOUT_MS {
            return Err(DescriptorError::BadTimeout(self.timeout_ms));
        }
        if self.capabilities.is_empty() {
            return Err(DescriptorError::NoCapabilities(self.name.clone()));
        }
        if let Some(scope) = &self.scope {
            validate_scope(scope)?;
        }
        match &self.provider {
            ToolProvider::Native { module } => {
                ToolProvider::validate_segment("native module", module)?;
            }
            ToolProvider::Mcp { server } => {
                self.provider.validate_mcp_name(&self.name)?;
                let _ = server;
            }
            ToolProvider::Python { worker } => {
                ToolProvider::validate_segment("python worker", worker)?;
            }
            ToolProvider::Vanta => {}
        }
        Ok(())
    }

    /// The resources a claim must cover before this tool runs, or `None` when
    /// the tool is not resource-claimable.
    ///
    /// Only file writes are claimable: they are the operations two agents can
    /// interleave on the same bytes and lose data (`chunks(5)` in the DAG
    /// runner is last-writer-win today). Processes and network calls are
    /// guarded by approval and risk classification instead, because they do
    /// not name a resource we can key a lock on.
    pub fn claim_resource(&self, args: &Value) -> Option<String> {
        if self.effect != ToolEffect::Write {
            return None;
        }
        let paths = tool_paths(args);
        if let Some(first) = paths.first() {
            return Some(first.clone());
        }
        self.scope.clone()
    }
}

/// Risk implied by an effect when the descriptor does not say otherwise.
/// `Execute` and `External` stay `Confirm` — the tool *name* does not say
/// whether this particular command is `ls` or `rm -rf`; the classifier does.
pub const fn default_risk(effect: ToolEffect) -> RiskLevel {
    match effect {
        ToolEffect::Read => RiskLevel::Safe,
        ToolEffect::Write => RiskLevel::Confirm,
        ToolEffect::Execute => RiskLevel::Confirm,
        ToolEffect::External => RiskLevel::Confirm,
        ToolEffect::Spawn => RiskLevel::Confirm,
    }
}

// -- Argument introspection ---------------------------------------------------

/// Paths a tool call can touch, read from `path`, `paths[]`, `files[].path`
/// and `patches[].path`. Mirrors `permissions.rs::tool_paths` — the router
/// needs it for scope checks *and* for claims, and cannot call the original
/// (this module is deliberately free of `crate::` references).
pub fn tool_paths(args: &Value) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(p) = args.get("path").and_then(|p| p.as_str()) {
        out.push(p.to_string());
    }
    if let Some(p) = args.get("file").and_then(|p| p.as_str()) {
        out.push(p.to_string());
    }
    if let Some(p) = args.get("target_file").and_then(|p| p.as_str()) {
        out.push(p.to_string());
    }
    if let Some(items) = args.get("paths").and_then(|v| v.as_array()) {
        for item in items {
            if let Some(p) = item.as_str() {
                out.push(p.to_string());
            }
        }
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
    out
}

/// The resource strings a saved rule is matched against: the bare tool name,
/// the command, and every path (raw and sandbox-absolute). Mirrors
/// `permissions.rs::rule_resources` so existing rules keep matching.
pub fn rule_resources(tool: &str, args: &Value, sandbox_root: &str) -> Vec<String> {
    let mut out = vec![tool.to_string()];
    if let Some(cmd) = args.get("command").and_then(|c| c.as_str()) {
        out.push(cmd.to_string());
    }
    for p in tool_paths(args) {
        out.push(p.clone());
        out.push(resolve_path(sandbox_root, &p));
    }
    out.dedup();
    out
}

/// Join a possibly-relative path onto the sandbox root.
pub fn resolve_path(sandbox_root: &str, path: &str) -> String {
    if looks_absolute(path) {
        path.to_string()
    } else {
        format!("{}/{}", sandbox_root.trim_end_matches(['/', '\\']), path)
    }
}

/// Absolute-path test that behaves the same on every host: a leading `/`, a
/// Windows drive prefix (`C:`) or a UNC prefix all count. Using
/// `Path::is_absolute` would make a Windows path look relative when the test
/// suite runs on Linux, which would silently disable the escape checks.
pub fn looks_absolute(path: &str) -> bool {
    if path.starts_with('/') || path.starts_with('\\') {
        return true;
    }
    let bytes = path.as_bytes();
    bytes.len() >= 3 && bytes[1] == b':' && (bytes[2] == b'/' || bytes[2] == b'\\')
}

// -- Schema validation --------------------------------------------------------

/// Validate a tool *name*.
pub fn validate_tool_name(name: &str) -> Result<(), DescriptorError> {
    if name.trim().is_empty() {
        return Err(DescriptorError::EmptyName);
    }
    if name.len() > MAX_TOOL_NAME_LEN {
        return Err(DescriptorError::NameTooLong(name.len()));
    }
    if name.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(DescriptorError::InvalidName {
            name: name.to_string(),
            problem: "name contains whitespace or control characters".to_string(),
        });
    }
    Ok(())
}

/// Validate the shape of a JSON Schema fragment: it must be an object, and if
/// it declares a `type` it must be the object type. Providers hand us
/// whatever the MCP server declared, so this is the boundary where a
/// non-object schema is refused rather than passed to a model.
pub fn validate_object_schema(schema: &Value) -> Result<(), DescriptorError> {
    let obj = schema
        .as_object()
        .ok_or_else(|| DescriptorError::InvalidSchema {
            problem: "schema is not a JSON object".to_string(),
        })?;
    if let Some(t) = obj.get("type") {
        let ok = match t {
            Value::String(s) => s == "object",
            Value::Array(items) => {
                items.len() == 1 && items.first().and_then(|v| v.as_str()) == Some("object")
            }
            _ => false,
        };
        if !ok {
            return Err(DescriptorError::InvalidSchema {
                problem: format!("tool arguments must be an object schema, got {}", t),
            });
        }
    }
    if let Some(props) = obj.get("properties") {
        if !props.is_object() {
            return Err(DescriptorError::InvalidSchema {
                problem: "'properties' is not an object".to_string(),
            });
        }
    }
    if let Some(required) = obj.get("required") {
        let arr = required
            .as_array()
            .ok_or_else(|| DescriptorError::InvalidSchema {
                problem: "'required' is not an array".to_string(),
            })?;
        for item in arr {
            if item.as_str().is_none() {
                return Err(DescriptorError::InvalidSchema {
                    problem: format!("'required' entry is not a string: {}", item),
                });
            }
        }
    }
    Ok(())
}

/// Validate `args` against `schema`.
///
/// Implements the subset of JSON Schema the router relies on: `type`,
/// `required`, `properties`, `additionalProperties: false`, `enum`,
/// `items`, `minimum`/`maximum`, `minLength`/`maxLength`, `minItems`/
/// `maxItems`, recursing into `properties` and `items`. Keywords outside that
/// set (`anyOf`, `$ref`, `pattern`, …) are ignored — a documented, bounded
/// position: the schema is authored by us or by a known MCP server, and the
/// executor re-validates the fields it actually reads, so an unenforced
/// keyword cannot widen what the tool touches.
pub fn validate_arguments(schema: &Value, args: &Value) -> Result<(), Vec<String>> {
    let mut errors = Vec::new();
    if !args.is_object() {
        errors.push(format!(
            "tool arguments must be a JSON object, got {}",
            json_type_name(args)
        ));
        return Err(errors);
    }
    let empty = Map::new();
    let sobj = schema.as_object().unwrap_or(&empty);
    check_value(sobj, args, "arguments", &mut errors);
    if errors.is_empty() {
        Ok(())
    } else {
        errors.truncate(8);
        Err(errors)
    }
}

/// Recursive part of [`validate_arguments`].
fn check_value(schema: &Map<String, Value>, value: &Value, path: &str, errors: &mut Vec<String>) {
    if let Some(expected) = schema.get("type") {
        let expected_types: Vec<&str> = match expected {
            Value::String(s) => vec![s.as_str()],
            Value::Array(items) => items.iter().filter_map(|v| v.as_str()).collect(),
            _ => Vec::new(),
        };
        if !expected_types.is_empty() && !expected_types.iter().any(|t| type_matches(t, value)) {
            errors.push(format!(
                "{}: expected type {} but got {}",
                path,
                expected_types.join("|"),
                json_type_name(value)
            ));
            return; // further checks would only produce noise
        }
    }
    if let Some(Value::Array(allowed)) = schema.get("enum") {
        if !allowed.iter().any(|a| a == value) {
            errors.push(format!(
                "{}: {} is not one of the permitted values",
                path,
                short(value)
            ));
        }
    }
    if let Value::Object(map) = value {
        let props = schema.get("properties").and_then(|p| p.as_object());
        if let Some(required) = schema.get("required").and_then(|r| r.as_array()) {
            for req in required.iter().filter_map(|r| r.as_str()) {
                if !map.contains_key(req) {
                    errors.push(format!("{}: missing required property '{}'", path, req));
                }
            }
        }
        let closed = matches!(schema.get("additionalProperties"), Some(Value::Bool(false)));
        for (key, child) in map {
            match props.and_then(|p| p.get(key)) {
                Some(child_schema) => {
                    if let Some(child_schema) = child_schema.as_object() {
                        check_value(child_schema, child, &format!("{}.{}", path, key), errors);
                    }
                }
                None if closed => errors.push(format!(
                    "{}: unknown property '{}' (schema does not allow extra properties)",
                    path, key
                )),
                None => {}
            }
        }
    } else if let Value::Array(items) = value {
        if let Some(item_schema) = schema.get("items").and_then(|i| i.as_object()) {
            for (idx, item) in items.iter().enumerate() {
                check_value(item_schema, item, &format!("{}[{}]", path, idx), errors);
            }
        }
        if let Some(max) = schema.get("maxItems").and_then(|v| v.as_u64()) {
            if items.len() as u64 > max {
                errors.push(format!(
                    "{}: has {} items, max is {}",
                    path,
                    items.len(),
                    max
                ));
            }
        }
        if let Some(min) = schema.get("minItems").and_then(|v| v.as_u64()) {
            if (items.len() as u64) < min {
                errors.push(format!(
                    "{}: has {} items, min is {}",
                    path,
                    items.len(),
                    min
                ));
            }
        }
    } else if let Value::String(s) = value {
        if let Some(max) = schema.get("maxLength").and_then(|v| v.as_u64()) {
            if s.chars().count() as u64 > max {
                errors.push(format!(
                    "{}: is {} characters, maxLength is {}",
                    path,
                    s.chars().count(),
                    max
                ));
            }
        }
        if let Some(min) = schema.get("minLength").and_then(|v| v.as_u64()) {
            if (s.chars().count() as u64) < min {
                errors.push(format!(
                    "{}: is {} characters, minLength is {}",
                    path,
                    s.chars().count(),
                    min
                ));
            }
        }
    }
    if let Some(n) = value.as_f64() {
        if let Some(min) = schema.get("minimum").and_then(|v| v.as_f64()) {
            if n < min {
                errors.push(format!("{}: {} is below minimum {}", path, n, min));
            }
        }
        if let Some(max) = schema.get("maximum").and_then(|v| v.as_f64()) {
            if n > max {
                errors.push(format!("{}: {} is above maximum {}", path, n, max));
            }
        }
    }
}

fn type_matches(expected: &str, value: &Value) -> bool {
    match expected {
        "object" => value.is_object(),
        "array" => value.is_array(),
        "string" => value.is_string(),
        "number" => value.is_number(),
        "integer" => value.is_i64() || value.is_u64(),
        "boolean" => value.is_boolean(),
        "null" => value.is_null(),
        // Unknown/omitted type keyword: do not invent a constraint.
        _ => true,
    }
}

fn json_type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

fn short(value: &Value) -> String {
    let s = value.to_string();
    if s.chars().count() <= 40 {
        s
    } else {
        let head: String = s.chars().take(37).collect();
        format!("{}…", head)
    }
}

/// A path scope must be project-relative and free of `..`.
pub fn validate_scope(scope: &str) -> Result<(), DescriptorError> {
    let trimmed = scope.trim();
    if trimmed.is_empty() {
        return Err(DescriptorError::BadScope {
            scope: scope.to_string(),
            problem: "scope is empty".to_string(),
        });
    }
    if looks_absolute(trimmed) {
        return Err(DescriptorError::BadScope {
            scope: scope.to_string(),
            problem: "scope must be relative to the sandbox root, not absolute".to_string(),
        });
    }
    if trimmed
        .split(['/', '\\'])
        .any(|seg| seg == ".." || seg.chars().all(|c| c == '.'))
    {
        return Err(DescriptorError::BadScope {
            scope: scope.to_string(),
            problem: "scope must not contain '..' segments".to_string(),
        });
    }
    Ok(())
}

// -- Errors -------------------------------------------------------------------

/// Why a descriptor was refused. Every variant is a registration-time
/// invariant, so they are all "this tool must not be registered".
#[derive(Debug, Clone, PartialEq)]
pub enum DescriptorError {
    EmptyName,
    NameTooLong(usize),
    InvalidName {
        name: String,
        problem: String,
    },
    EmptyDescription,
    DescriptionTooLong(usize),
    InvalidSchema {
        problem: String,
    },
    BadTimeout(u64),
    NoCapabilities(String),
    BadScope {
        scope: String,
        problem: String,
    },
    BadProviderSegment {
        kind: String,
        value: String,
        problem: String,
    },
    McpNameMismatch {
        name: String,
        expected_server: Option<String>,
        found_server: Option<String>,
    },
}

impl fmt::Display for DescriptorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DescriptorError::EmptyName => write!(f, "tool name is empty"),
            DescriptorError::NameTooLong(n) => write!(
                f,
                "tool name is {} characters, max is {}",
                n, MAX_TOOL_NAME_LEN
            ),
            DescriptorError::InvalidName { name, problem } => {
                write!(f, "invalid tool name '{}': {}", name, problem)
            }
            DescriptorError::EmptyDescription => write!(f, "tool description is empty"),
            DescriptorError::DescriptionTooLong(n) => write!(
                f,
                "tool description is {} characters, max is 4000",
                n
            ),
            DescriptorError::InvalidSchema { problem } => write!(f, "invalid JSON Schema: {}", problem),
            DescriptorError::BadTimeout(ms) => write!(
                f,
                "timeout_ms {} is outside the sane range {}..={}",
                ms, MIN_TIMEOUT_MS, MAX_TIMEOUT_MS
            ),
            DescriptorError::NoCapabilities(name) => write!(
                f,
                "tool '{}' declares no required capability; an empty set means \
                 'every agent gets this tool'",
                name
            ),
            DescriptorError::BadScope { scope, problem } => {
                write!(f, "invalid scope '{}': {}", scope, problem)
            }
            DescriptorError::BadProviderSegment {
                kind,
                value,
                problem,
            } => write!(f, "invalid {} '{}': {}", kind, value, problem),
            DescriptorError::McpNameMismatch {
                name,
                expected_server,
                found_server,
            } => write!(
                f,
                "MCP tool name '{}' does not match its provider (expected server {:?}, found {:?}); \
                 the name must be mcp__<server>__<tool>",
                name, expected_server, found_server
            ),
        }
    }
}

impl std::error::Error for DescriptorError {}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn native(name: &str) -> ToolDescriptor {
        ToolDescriptor::with_effect_defaults(
            name,
            format!("Test tool {}", name),
            json!({ "type": "object", "properties": {} }),
            ToolProvider::Native {
                module: "agent_tools".to_string(),
            },
            ToolEffect::Read,
        )
    }

    #[test]
    fn capability_strings_round_trip_and_are_append_only() {
        for cap in Capability::ALL {
            assert_eq!(Capability::parse_str(cap.as_str()), Some(cap));
            assert_eq!(cap.to_string(), cap.as_str());
        }
        assert_eq!(
            Capability::parse_str("  Read_Files "),
            Some(Capability::ReadFiles)
        );
        assert_eq!(Capability::parse_str("teleport"), None);
    }

    #[test]
    fn capability_order_is_stable_and_unique() {
        let mut sorted = Capability::ALL;
        sorted.sort();
        for pair in sorted.windows(2) {
            assert!(pair[0] < pair[1]);
        }
        let names: Vec<&str> = Capability::ALL.iter().map(|c| c.as_str()).collect();
        let unique: std::collections::BTreeSet<&&str> = names.iter().collect();
        assert_eq!(unique.len(), names.len());
    }

    #[test]
    fn provider_namespaces_are_dotted() {
        assert_eq!(
            ToolProvider::Native {
                module: "agent_tools".into()
            }
            .namespace("view_file"),
            "haru.view_file"
        );
        assert_eq!(
            ToolProvider::Mcp {
                server: "filesystem".into()
            }
            .namespace("read_file"),
            "mcp.filesystem.read_file"
        );
        assert_eq!(
            ToolProvider::Python {
                worker: "pdf".into()
            }
            .namespace("extract"),
            "python.pdf.extract"
        );
        assert_eq!(ToolProvider::Vanta.namespace("impact"), "vanta.impact");
    }

    #[test]
    fn mcp_server_with_double_underscore_is_rejected() {
        let provider = ToolProvider::Mcp {
            server: "my__server".into(),
        };
        let err = ToolProvider::validate_segment("MCP server", "my__server").unwrap_err();
        assert!(err.to_string().contains("reserved"), "{}", err);
        let mut d = native("mcp__my__server__do_thing");
        d.provider = provider;
        d.capabilities.insert(Capability::UseMcp);
        assert!(matches!(
            d.validate(),
            Err(DescriptorError::BadProviderSegment { .. })
        ));
    }

    #[test]
    fn mcp_name_must_match_its_provider_server() {
        let mut d = native("mcp__filesystem__read_file");
        d.provider = ToolProvider::Mcp {
            server: "filesystem".into(),
        };
        d.capabilities.insert(Capability::UseMcp);
        assert!(d.validate().is_ok(), "{:?}", d.validate());
        assert_eq!(d.local_name(), "read_file");

        // Same tool name, wrong server.
        let mut wrong = d.clone();
        wrong.provider = ToolProvider::Mcp {
            server: "filesystem2".into(),
        };
        assert!(matches!(
            wrong.validate(),
            Err(DescriptorError::McpNameMismatch { .. })
        ));

        // Not in wire form at all.
        let mut bare = d.clone();
        bare.name = "read_file".to_string();
        assert!(matches!(
            bare.validate(),
            Err(DescriptorError::McpNameMismatch { .. })
        ));

        // Tool half may contain '__' (split_once takes the first separator).
        let mut deep = d.clone();
        deep.name = "mcp__filesystem__dir__read".to_string();
        assert!(deep.validate().is_ok());
        assert_eq!(deep.local_name(), "dir__read");
    }

    #[test]
    fn validate_rejects_empty_name() {
        let mut d = native("view_file");
        d.name = "   ".to_string();
        assert_eq!(d.validate(), Err(DescriptorError::EmptyName));
    }

    #[test]
    fn validate_rejects_name_with_whitespace_and_overlong_names() {
        let mut d = native("view_file");
        d.name = "view file".to_string();
        assert!(matches!(
            d.validate(),
            Err(DescriptorError::InvalidName { .. })
        ));

        let mut long = native("view_file");
        long.name = "a".repeat(MAX_TOOL_NAME_LEN + 1);
        assert_eq!(long.validate(), Err(DescriptorError::NameTooLong(129)));
    }

    #[test]
    fn validate_rejects_empty_description() {
        let mut d = native("view_file");
        d.description = "  ".to_string();
        assert_eq!(d.validate(), Err(DescriptorError::EmptyDescription));
    }

    #[test]
    fn validate_rejects_bad_schemas() {
        let cases = vec![
            json!("not an object"),
            json!({ "type": "string" }),
            json!({ "type": ["object", "null"] }),
            json!({ "type": "object", "properties": [] }),
            json!({ "type": "object", "required": "path" }),
            json!({ "type": "object", "required": [1] }),
        ];
        for schema in cases {
            let mut d = native("view_file");
            d.parameters = schema.clone();
            assert!(
                matches!(d.validate(), Err(DescriptorError::InvalidSchema { .. })),
                "schema {} should be rejected",
                schema
            );
        }
        // "object" and ["object"] are the only acceptable type spellings.
        for schema in [json!({ "type": "object" }), json!({ "type": ["object"] })] {
            let mut d = native("view_file");
            d.parameters = schema.clone();
            assert!(d.validate().is_ok(), "schema {} should be accepted", schema);
        }
    }

    #[test]
    fn validate_rejects_bad_timeouts() {
        for timeout in [0, MAX_TIMEOUT_MS + 1] {
            let mut d = native("view_file");
            d.timeout_ms = timeout;
            assert_eq!(d.validate(), Err(DescriptorError::BadTimeout(timeout)));
        }
        for timeout in [1, DEFAULT_TIMEOUT_MS, MAX_TIMEOUT_MS] {
            let mut d = native("view_file");
            d.timeout_ms = timeout;
            assert!(d.validate().is_ok());
        }
    }

    #[test]
    fn validate_rejects_empty_capability_set() {
        let mut d = native("view_file");
        d.capabilities.clear();
        assert_eq!(
            d.validate(),
            Err(DescriptorError::NoCapabilities("view_file".into()))
        );
    }

    #[test]
    fn validate_rejects_bad_scopes() {
        for scope in ["", "  ", "/etc", "../outside", "src/../.."] {
            let mut d = native("view_file");
            d.scope = Some(scope.to_string());
            assert!(
                matches!(d.validate(), Err(DescriptorError::BadScope { .. })),
                "scope {:?} should be rejected",
                scope
            );
        }
        let mut d = native("view_file");
        d.scope = Some("src/auth".to_string());
        assert!(d.validate().is_ok());
    }

    #[test]
    fn is_mutation_follows_effect() {
        assert!(!native("view_file").is_mutation());
        let mut w = native("write_to_file");
        w.effect = ToolEffect::Write;
        assert!(w.is_mutation());
        for effect in [ToolEffect::Execute, ToolEffect::External, ToolEffect::Spawn] {
            assert!(effect.is_mutation());
        }
        assert!(!ToolEffect::Read.is_mutation());
    }

    #[test]
    fn claim_resource_only_applies_to_writes() {
        let mut w = native("write_to_file");
        w.effect = ToolEffect::Write;
        assert_eq!(
            w.claim_resource(&json!({ "path": "src/a.rs" })),
            Some("src/a.rs".to_string())
        );
        // No path in the arguments: fall back to the declared scope.
        w.scope = Some("src".to_string());
        assert_eq!(w.claim_resource(&json!({})), Some("src".to_string()));

        assert_eq!(
            native("view_file").claim_resource(&json!({ "path": "a" })),
            None
        );
    }

    #[test]
    fn tool_paths_covers_every_shape_the_harness_uses() {
        let args = json!({
            "path": "a.rs",
            "files": [{ "path": "b.rs" }],
            "patches": [{ "path": "c.rs" }, { "path": "d.rs" }]
        });
        let paths = tool_paths(&args);
        assert!(paths.contains(&"a.rs".to_string()));
        assert!(paths.contains(&"b.rs".to_string()));
        assert!(paths.contains(&"c.rs".to_string()));
        assert!(paths.contains(&"d.rs".to_string()));
        assert_eq!(tool_paths(&json!({})).len(), 0);
        assert_eq!(
            tool_paths(&json!({ "paths": ["x", "y"], "file": "z" })),
            vec!["z", "x", "y"]
        );
    }

    #[test]
    fn rule_resources_include_tool_command_and_paths() {
        let res = rule_resources("apply_patch", &json!({ "path": "src/a.rs" }), "/tmp/p");
        assert!(res.contains(&"apply_patch".to_string()));
        assert!(res.contains(&"src/a.rs".to_string()));
        assert!(res.contains(&"/tmp/p/src/a.rs".to_string()));

        let res = rule_resources("run_command", &json!({ "command": "ls -la" }), "/tmp/p");
        assert!(res.contains(&"ls -la".to_string()));
    }

    #[test]
    fn validate_arguments_checks_the_schema_subset() {
        let schema = json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["path"],
            "properties": {
                "path": { "type": "string", "minLength": 1 },
                "lines": { "type": "array", "items": { "type": "integer" }, "maxItems": 3 },
                "mode": { "type": "string", "enum": ["read", "write"] },
                "limit": { "type": "integer", "minimum": 1, "maximum": 10 }
            }
        });
        assert!(validate_arguments(&schema, &json!({ "path": "a" })).is_ok());
        assert!(validate_arguments(
            &schema,
            &json!({ "path": "a", "mode": "write", "limit": 5, "lines": [1, 2] })
        )
        .is_ok());

        // Missing required.
        assert!(validate_arguments(&schema, &json!({})).unwrap_err()[0].contains("required"));
        // Wrong type.
        assert!(
            validate_arguments(&schema, &json!({ "path": 3 })).unwrap_err()[0]
                .contains("expected type string")
        );
        // Extra property with additionalProperties: false.
        assert!(
            validate_arguments(&schema, &json!({ "path": "a", "nope": 1 })).unwrap_err()[0]
                .contains("unknown property")
        );
        // enum violation.
        assert!(
            validate_arguments(&schema, &json!({ "path": "a", "mode": "delete" })).unwrap_err()[0]
                .contains("permitted values")
        );
        // minLength.
        assert!(
            validate_arguments(&schema, &json!({ "path": "" })).unwrap_err()[0]
                .contains("minLength")
        );
        // range.
        assert!(
            validate_arguments(&schema, &json!({ "path": "a", "limit": 99 })).unwrap_err()[0]
                .contains("maximum")
        );
        // array item type + maxItems.
        assert!(
            validate_arguments(&schema, &json!({ "path": "a", "lines": ["x"] })).unwrap_err()[0]
                .contains("expected type integer")
        );
        assert!(
            validate_arguments(&schema, &json!({ "path": "a", "lines": [1, 2, 3, 4] }))
                .unwrap_err()[0]
                .contains("max is 3")
        );
        // Non-object arguments.
        assert!(validate_arguments(&schema, &json!("a")).unwrap_err()[0].contains("JSON object"));
    }

    #[test]
    fn looks_absolute_is_platform_independent() {
        assert!(looks_absolute("/etc/passwd"));
        assert!(looks_absolute("C:/Windows"));
        assert!(looks_absolute("C:\\Windows"));
        assert!(looks_absolute("\\\\server\\share"));
        assert!(!looks_absolute("src/a.rs"));
        assert!(!looks_absolute("./a.rs"));
        assert!(!looks_absolute("../a.rs"));
        // `C:relative` is drive-relative, not absolute.
        assert!(!looks_absolute("C:foo"));
    }

    #[test]
    fn default_risk_map() {
        assert_eq!(default_risk(ToolEffect::Read), RiskLevel::Safe);
        for effect in [
            ToolEffect::Write,
            ToolEffect::Execute,
            ToolEffect::External,
            ToolEffect::Spawn,
        ] {
            assert_eq!(default_risk(effect), RiskLevel::Confirm);
            assert!(!effect.required_capabilities().is_empty());
        }
    }

    #[test]
    fn risk_level_band_semantics() {
        assert!(!RiskLevel::Safe.needs_approval());
        assert!(RiskLevel::Confirm.needs_approval());
        assert!(RiskLevel::Elevated.needs_approval());
        assert!(RiskLevel::Blocked.needs_approval());
        assert!(RiskLevel::Safe < RiskLevel::Confirm);
        assert!(RiskLevel::Confirm < RiskLevel::Elevated);
        assert!(RiskLevel::Elevated < RiskLevel::Blocked);
        assert_eq!(
            RiskLevel::from_legacy_label("BLOCKED"),
            Some(RiskLevel::Blocked)
        );
        assert_eq!(RiskLevel::from_legacy_label("elevated"), None);
    }

    #[test]
    fn descriptor_errors_render_readably() {
        let rendered = format!(
            "{}",
            DescriptorError::McpNameMismatch {
                name: "mcp__a__b".into(),
                expected_server: Some("c".into()),
                found_server: None,
            }
        );
        assert!(rendered.contains("mcp__a__b"), "{}", rendered);
        assert!(rendered.contains("mcp__<server>__<tool>"), "{}", rendered);
    }
}
