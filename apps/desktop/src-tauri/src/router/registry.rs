//! The tool registry: one name ? one descriptor, with no silent overwrites,
//! plus the *exposure* filter that decides which tools a given agent may even
//! see.
//!
//! # Why exposure filtering is here
//!
//! `swarm/llm.rs::dynamic_tool_schemas` injects **every** tool of **every**
//! connected MCP server into **every** agent's context as
//! `mcp__<server>__<tool>`. A server with 200 tools costs 200 schemas on
//! every single turn for every single agent, whether or not the agent could
//! use any of them — and it does the arithmetic in the model's attention, not
//! in Rust.
//!
//! [`ToolRegistry::for_agent`] is the fix: a tool is exposed only if
//!
//!   a. it is `enabled`,
//!   b. the agent holds **every** capability in `capabilities`,
//!   c. if it has a `scope`, the agent's working dir sits inside that scope,
//!   d. it survives the agent's task-relevance filter.
//!
//! (a)-(c) are correctness; (d) is what keeps a 200-tool server from costing
//! 200 schemas. The relevance filter is deliberately dumb — token and glob
//! matching over the tool's own text, no embeddings, no model call — because a
//! filter that needs a model call has already lost the budget it was trying to
//! save. It is scored and documented in [`relevance`].
//!
//! # Thread safety
//!
//! `RwLock` from `parking_lot` (no poisoning). Reads are the common case
//! (`get`, `for_agent`, `schemas_for`), writes happen when an MCP server
//! connects or a tool is toggled.
//!
//! # Note on lifetimes
//!
//! The brief asked for `for_agent(&AgentGrant) -> Vec<&ToolDescriptor>`. That
//! cannot be returned out of an `RwLock` without a guard type in the return
//! position (`read_guard`-style self-referential APIs), so these accessors
//! return owned `ToolDescriptor` clones. Descriptors are a few hundred bytes
//! each; the clone is cheaper than the lifetime gymnastics and it means a
//! caller cannot observe a registry mutation through a borrowed descriptor.

use parking_lot::RwLock;
use std::collections::{BTreeMap, BTreeSet};

use super::descriptor::{Capability, DescriptorError, ToolDescriptor, ToolEffect, ToolProvider};
use super::policy::wildcard_match;

/// A tool is exposed when it scores at least this much.
pub const RELEVANCE_THRESHOLD: u32 = 4;
/// Score for an exact glob hit on the tool name or its namespace.
pub const RELEVANCE_STRONG_GLOB: u32 = 10;
/// Score for a glob hit on the provider segment (MCP server, worker, module).
pub const RELEVANCE_PROVIDER_GLOB: u32 = 6;
/// Score for one strong token (tool name / provider segment) that appears in
/// the agent's task.
pub const RELEVANCE_STRONG_TOKEN: u32 = 4;
/// Score for one description token, capped in aggregate — a description is
/// prose, so a single shared word must not carry a tool on its own.
pub const RELEVANCE_WEAK_TOKEN: u32 = 2;
/// Cap on the total credit weak (description) tokens can contribute. Equal to
/// the threshold, so exactly two description words are needed and a third adds
/// nothing.
pub const RELEVANCE_WEAK_CAP: u32 = 4;

/// Words too common to carry relevance signal.
const STOPWORDS: &[&str] = &[
    "the", "and", "for", "with", "this", "that", "from", "into", "you", "your", "are", "was",
    "were", "not", "but", "can", "will", "use", "using", "used", "get", "set", "one", "any", "all",
    "when", "where", "which", "while", "has", "have", "had", "its", "it's", "them", "they", "then",
    "than", "out", "over", "under", "via", "per", "also", "may", "must", "should", "would", "only",
    "each", "both", "such", "more", "most", "some", "does", "done", "make", "made", "need", "want",
];

/// What an agent is allowed to do, and what it is currently working on.
///
/// `AgentGrant` is the join point between the registry (which tools to
/// *offer*) and the policy engine (whether a call is *allowed*). It is
/// deliberately plain data with a builder — the harness, VANTA profiles and
/// tests all build one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentGrant {
    /// Who is acting. Also the claim owner in `claims.rs`.
    pub agent_id: String,
    /// Capabilities held. A tool is offered only if this is a superset of the
    /// tool's requirements.
    pub capabilities: BTreeSet<Capability>,
    /// Project-relative or absolute working directory; scope checks compare
    /// against it. Empty means "same as the sandbox root".
    pub working_dir: String,
    /// Project sandbox root.
    pub sandbox_root: String,
    /// Free-text task description, tokenised into [`AgentGrant::tokens`].
    pub task: String,
    /// Tokens derived from `task` plus anything added by hand. Empty means
    /// "no relevance filter" — every otherwise-eligible tool is offered,
    /// which is what the main harness (which is told the whole project's task)
    /// wants.
    pub tokens: BTreeSet<String>,
    /// Explicit opt-in patterns, matched against the tool name, the dotted
    /// namespace and the provider segment.
    pub relevance_globs: Vec<String>,
}

impl AgentGrant {
    pub fn new(agent_id: impl Into<String>) -> Self {
        AgentGrant {
            agent_id: agent_id.into(),
            capabilities: BTreeSet::new(),
            working_dir: String::new(),
            sandbox_root: String::new(),
            task: String::new(),
            tokens: BTreeSet::new(),
            relevance_globs: Vec::new(),
        }
    }

    pub fn with_capabilities<I: IntoIterator<Item = Capability>>(mut self, caps: I) -> Self {
        self.capabilities.extend(caps);
        self
    }

    pub fn with_capability(mut self, cap: Capability) -> Self {
        self.capabilities.insert(cap);
        self
    }

    pub fn grant(&self, cap: Capability) -> bool {
        self.capabilities.contains(&cap)
    }

    pub fn with_working_dir(mut self, dir: impl Into<String>) -> Self {
        self.working_dir = dir.into();
        self
    }

    pub fn with_sandbox_root(mut self, root: impl Into<String>) -> Self {
        self.sandbox_root = root.into();
        self
    }

    /// Describe what the agent is doing. Tokens are extracted immediately so
    /// the filter stays deterministic and inspectable.
    pub fn with_task(mut self, task: impl Into<String>) -> Self {
        let task = task.into();
        for token in tokenize(&task) {
            self.tokens.insert(token);
        }
        self.task = task;
        self
    }

    pub fn with_token(mut self, token: impl Into<String>) -> Self {
        self.tokens.insert(token.into().to_ascii_lowercase());
        self
    }

    pub fn with_relevance_glob(mut self, pattern: impl Into<String>) -> Self {
        self.relevance_globs
            .push(pattern.into().to_ascii_lowercase());
        self
    }

    /// Whether this grant has any relevance filter at all.
    pub fn has_relevance_filter(&self) -> bool {
        !self.tokens.is_empty() || !self.relevance_globs.is_empty()
    }

    /// Whether the grant holds every capability the tool requires.
    pub fn satisfies(&self, descriptor: &ToolDescriptor) -> bool {
        descriptor
            .capabilities
            .iter()
            .all(|cap| self.capabilities.contains(cap))
    }

    /// The capabilities the grant is missing for this tool.
    pub fn missing_capabilities(&self, descriptor: &ToolDescriptor) -> Vec<Capability> {
        descriptor
            .capabilities
            .iter()
            .filter(|cap| !self.capabilities.contains(cap))
            .copied()
            .collect()
    }

    /// Whether the grant's working dir is inside the tool's path scope.
    /// A tool with no scope is in scope everywhere.
    pub fn in_scope(&self, descriptor: &ToolDescriptor) -> bool {
        let Some(scope) = &descriptor.scope else {
            return true;
        };
        let base = if self.sandbox_root.trim().is_empty() {
            self.working_dir.clone()
        } else {
            self.sandbox_root.clone()
        };
        super::policy::path_within(&self.working_dir, &format!("{}/{}", base, scope))
    }
}

/// Tokenise a task string: lowercase, split on anything that is not
/// alphanumeric, drop stopwords and 1–2 character noise.
pub fn tokenize(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .map(|t| t.to_ascii_lowercase())
        .filter(|t| t.len() >= 3 && !STOPWORDS.contains(&t.as_str()))
        .collect()
}

/// Strong tokens for a descriptor: the tool name split into words (including
/// the MCP server half) plus the provider segment.
pub fn strong_tokens(descriptor: &ToolDescriptor) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for word in descriptor.name.split(|c: char| !c.is_alphanumeric()) {
        let word = word.to_ascii_lowercase();
        if word.len() >= 3 && !STOPWORDS.contains(&word.as_str()) {
            out.insert(word);
        }
    }
    let segment = descriptor.provider.segment().to_ascii_lowercase();
    if segment.len() >= 3 && !STOPWORDS.contains(&segment.as_str()) {
        out.insert(segment);
    }
    out
}

/// Weak tokens for a descriptor: content words from its description.
pub fn weak_tokens(descriptor: &ToolDescriptor) -> BTreeSet<String> {
    descriptor
        .description
        .split(|c: char| !c.is_alphanumeric())
        .map(|t| t.to_ascii_lowercase())
        .filter(|t| t.len() >= 4 && !STOPWORDS.contains(&t.as_str()))
        .collect()
}

/// How a tool was (or was not) judged relevant to an agent's task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Relevance {
    pub score: u32,
    /// Strong tokens shared with the task.
    pub token_hits: u32,
    /// Description tokens shared with the task.
    pub weak_hits: u32,
    /// Whether an explicit glob matched.
    pub glob_hit: bool,
}

impl Relevance {
    pub const ZERO: Relevance = Relevance {
        score: 0,
        token_hits: 0,
        weak_hits: 0,
        glob_hit: false,
    };

    /// Whether this clears [`RELEVANCE_THRESHOLD`].
    pub fn is_relevant(&self) -> bool {
        self.score >= RELEVANCE_THRESHOLD
    }
}

/// Score `descriptor` against `grant`'s task relevance filter.
///
/// The rule, in order — first match short-circuits to a definite answer:
///
/// 1. an explicit glob on the tool name or dotted namespace ? relevant;
/// 2. an explicit glob on the provider segment ? relevant;
/// 3. one **strong** token (a word of the tool name, or the MCP server /
///    worker / module name) shared with the task ? relevant;
/// 4. otherwise count weak (description) hits, capped at
///    [`RELEVANCE_WEAK_CAP`]; two or more can carry a tool on their own;
/// 5. anything short of that ? not relevant.
///
/// A grant with no tokens and no globs has no filter at all, so every
/// capability-eligible tool is offered. That is the documented default for the
/// main harness, which is handed a whole-session task rather than one step of
/// it.
pub fn relevance(descriptor: &ToolDescriptor, grant: &AgentGrant) -> Relevance {
    if !grant.has_relevance_filter() {
        return Relevance {
            score: RELEVANCE_THRESHOLD,
            token_hits: 0,
            weak_hits: 0,
            glob_hit: false,
        };
    }
    let namespace = descriptor.namespace().to_ascii_lowercase();
    let name = descriptor.name.to_ascii_lowercase();
    let segment = descriptor.provider.segment().to_ascii_lowercase();

    if grant
        .relevance_globs
        .iter()
        .any(|g| wildcard_match(g, &name) || wildcard_match(g, &namespace))
    {
        return Relevance {
            score: RELEVANCE_STRONG_GLOB,
            token_hits: 0,
            weak_hits: 0,
            glob_hit: true,
        };
    }
    if grant
        .relevance_globs
        .iter()
        .any(|g| wildcard_match(g, &segment))
    {
        return Relevance {
            score: RELEVANCE_PROVIDER_GLOB,
            token_hits: 0,
            weak_hits: 0,
            glob_hit: true,
        };
    }

    let strong = strong_tokens(descriptor);
    let token_hits = strong.iter().filter(|t| grant.tokens.contains(*t)).count() as u32;
    let weak = weak_tokens(descriptor);
    let weak_hits = weak.iter().filter(|t| grant.tokens.contains(*t)).count() as u32;
    let weak_credit = (weak_hits * RELEVANCE_WEAK_TOKEN).min(RELEVANCE_WEAK_CAP);
    let score = token_hits * RELEVANCE_STRONG_TOKEN + weak_credit;
    Relevance {
        score,
        token_hits,
        weak_hits,
        glob_hit: false,
    }
}

/// Why a registration was refused.
#[derive(Debug, Clone, PartialEq)]
pub enum RegistryError {
    /// The descriptor failed its own invariants.
    Invalid(DescriptorError),
    /// Another provider already owns this name. Silently overwriting would
    /// let a rogue MCP server shadow `apply_patch` and inherit its approval
    /// rules.
    Duplicate {
        name: String,
        existing: String,
        incoming: String,
    },
}

impl std::fmt::Display for RegistryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RegistryError::Invalid(e) => write!(f, "invalid tool descriptor: {}", e),
            RegistryError::Duplicate {
                name,
                existing,
                incoming,
            } => write!(
                f,
                "tool name '{}' is already registered by {} and cannot also be \
                 registered by {}",
                name, existing, incoming
            ),
        }
    }
}

impl std::error::Error for RegistryError {}

/// The name ? descriptor index.
#[derive(Debug, Default)]
struct Index {
    tools: BTreeMap<String, ToolDescriptor>,
}

/// Thread-safe tool registry.
#[derive(Debug, Default)]
pub struct ToolRegistry {
    index: RwLock<Index>,
}

impl ToolRegistry {
    pub fn new() -> Self {
        ToolRegistry::default()
    }

    /// Register a descriptor. Validates it first, then refuses to overwrite an
    /// existing name.
    pub fn register(&self, descriptor: ToolDescriptor) -> Result<String, RegistryError> {
        descriptor.validate().map_err(RegistryError::Invalid)?;
        let name = descriptor.name.clone();
        let incoming = descriptor.provider.label();
        let mut index = self.index.write();
        if let Some(existing) = index.tools.get(&name) {
            return Err(RegistryError::Duplicate {
                name,
                existing: existing.provider.label(),
                incoming,
            });
        }
        index.tools.insert(name.clone(), descriptor);
        Ok(name)
    }

    /// Register a batch, stopping at the first refusal. Registration is
    /// all-or-nothing for the ones already added: a partially registered
    /// toolset is exactly how a half-registered MCP server ends up offering
    /// tools nobody can dispatch.
    pub fn register_all<I>(&self, descriptors: I) -> Result<Vec<String>, RegistryError>
    where
        I: IntoIterator<Item = ToolDescriptor>,
    {
        let mut names = Vec::new();
        for d in descriptors {
            match self.register(d) {
                Ok(name) => names.push(name),
                Err(e) => {
                    for name in &names {
                        self.remove(name);
                    }
                    return Err(e);
                }
            }
        }
        Ok(names)
    }

    /// Upsert: replace an existing descriptor of the same name, keeping the
    /// original provider. This is the MCP reconnect path — a server restarts
    /// with an updated schema, and the tools must follow.
    pub fn upsert(&self, descriptor: ToolDescriptor) -> Result<String, RegistryError> {
        descriptor.validate().map_err(RegistryError::Invalid)?;
        let name = descriptor.name.clone();
        let mut index = self.index.write();
        if let Some(existing) = index.tools.get_mut(&name) {
            existing.description = descriptor.description;
            existing.parameters = descriptor.parameters;
            existing.effect = descriptor.effect;
            existing.capabilities = descriptor.capabilities;
            existing.risk = descriptor.risk;
            existing.timeout_ms = descriptor.timeout_ms;
            existing.scope = descriptor.scope;
            existing.enabled = descriptor.enabled;
        } else {
            index.tools.insert(name.clone(), descriptor);
        }
        Ok(name)
    }

    pub fn remove(&self, name: &str) -> Option<ToolDescriptor> {
        self.index.write().tools.remove(name)
    }

    /// Remove every tool belonging to one provider (an MCP server went away).
    pub fn remove_provider(&self, provider: &ToolProvider) -> Vec<String> {
        let mut index = self.index.write();
        let doomed: Vec<String> = index
            .tools
            .iter()
            .filter(|(_, d)| &d.provider == provider)
            .map(|(name, _)| name.clone())
            .collect();
        for name in &doomed {
            index.tools.remove(name);
        }
        doomed
    }

    pub fn get(&self, name: &str) -> Option<ToolDescriptor> {
        self.index.read().tools.get(name).cloned()
    }

    pub fn contains(&self, name: &str) -> bool {
        self.index.read().tools.contains_key(name)
    }

    pub fn len(&self) -> usize {
        self.index.read().tools.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Every descriptor, name-sorted (so schema order is deterministic and two
    /// identical registries serialise identically).
    pub fn list(&self) -> Vec<ToolDescriptor> {
        self.index.read().tools.values().cloned().collect()
    }

    pub fn names(&self) -> Vec<String> {
        self.index.read().tools.keys().cloned().collect()
    }

    pub fn by_provider(&self, provider: &ToolProvider) -> Vec<ToolDescriptor> {
        self.index
            .read()
            .tools
            .values()
            .filter(|d| &d.provider == provider)
            .cloned()
            .collect()
    }

    pub fn by_effect(&self, effect: ToolEffect) -> Vec<ToolDescriptor> {
        self.index
            .read()
            .tools
            .values()
            .filter(|d| d.effect == effect)
            .cloned()
            .collect()
    }

    pub fn by_capability(&self, capability: Capability) -> Vec<ToolDescriptor> {
        self.index
            .read()
            .tools
            .values()
            .filter(|d| d.capabilities.contains(&capability))
            .cloned()
            .collect()
    }

    /// Every tool that changes state, whatever its provider.
    pub fn mutating(&self) -> Vec<ToolDescriptor> {
        self.by_effect_into(|d| d.is_mutation())
    }

    fn by_effect_into<F: Fn(&ToolDescriptor) -> bool>(&self, pred: F) -> Vec<ToolDescriptor> {
        self.index
            .read()
            .tools
            .values()
            .filter(|d| pred(d))
            .cloned()
            .collect()
    }

    /// Whether a name is registered but disabled — the dispatcher distinguishes
    /// "never heard of it" from "switched off" because the second is a user
    /// decision worth a better error message.
    pub fn is_disabled(&self, name: &str) -> bool {
        self.index
            .read()
            .tools
            .get(name)
            .map(|d| !d.enabled)
            .unwrap_or(false)
    }

    /// The exposure filter. See the module docs for the four conditions.
    pub fn for_agent(&self, grant: &AgentGrant) -> Vec<ToolDescriptor> {
        self.index
            .read()
            .tools
            .values()
            .filter(|d| self_exposes(d, grant))
            .cloned()
            .collect()
    }

    /// Every tool with its relevance score, exposed or not. For debugging
    /// "why can't my agent see the tool it asked for".
    pub fn scored_for_agent(&self, grant: &AgentGrant) -> Vec<(String, Relevance)> {
        let index = self.index.read();
        let mut out: Vec<(String, Relevance)> = index
            .tools
            .values()
            .map(|d| {
                let mut rel = relevance(d, grant);
                if !d.enabled || !grant.satisfies(d) || !grant.in_scope(d) {
                    rel.score = 0;
                }
                (d.name.clone(), rel)
            })
            .collect();
        out.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        out
    }

    /// The exposed tools as Anthropic-shaped schemas — the same shape
    /// `swarm/llm.rs` emits, so an adapter can drop the result straight into a
    /// `tools` array. This is the call site that replaces
    /// `dynamic_tool_schemas`'s unconditional injection of every MCP tool.
    pub fn schemas_for(&self, grant: &AgentGrant) -> Vec<serde_json::Value> {
        self.for_agent(grant)
            .iter()
            .map(|d| {
                serde_json::json!({
                    "name": d.name,
                    "description": d.description,
                    "input_schema": d.parameters,
                })
            })
            .collect()
    }

    /// Names only, for prompt text ("you may use: …").
    pub fn names_for(&self, grant: &AgentGrant) -> Vec<String> {
        self.for_agent(grant).into_iter().map(|d| d.name).collect()
    }

    /// One-line summary of the registry, for logs and the status panel.
    pub fn summary(&self) -> RegistrySummary {
        let index = self.index.read();
        let mut summary = RegistrySummary {
            total: index.tools.len(),
            enabled: 0,
            by_effect: BTreeMap::new(),
            by_provider: BTreeMap::new(),
        };
        for d in index.tools.values() {
            if d.enabled {
                summary.enabled += 1;
            }
            *summary.by_effect.entry(d.effect.as_str()).or_insert(0) += 1;
            *summary.by_provider.entry(d.provider.label()).or_insert(0) += 1;
        }
        summary
    }
}

/// The four exposure conditions, as a free function so the doc comment and the
/// code cannot drift apart.
fn self_exposes(descriptor: &ToolDescriptor, grant: &AgentGrant) -> bool {
    if !descriptor.enabled {
        return false;
    }
    if !grant.satisfies(descriptor) {
        return false;
    }
    if !grant.in_scope(descriptor) {
        return false;
    }
    relevance(descriptor, grant).is_relevant()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegistrySummary {
    pub total: usize,
    pub enabled: usize,
    pub by_effect: BTreeMap<&'static str, usize>,
    pub by_provider: BTreeMap<String, usize>,
}

#[cfg(test)]
mod tests {
    use super::super::descriptor::validate_tool_name;
    use super::*;
    use serde_json::json;

    fn read_tool(name: &str) -> ToolDescriptor {
        ToolDescriptor::with_effect_defaults(
            name,
            "Read the file at {path} in the project",
            json!({ "type": "object", "properties": { "path": { "type": "string" } } }),
            ToolProvider::Native {
                module: "agent_tools".into(),
            },
            ToolEffect::Read,
        )
        .with_capability(Capability::ReadFiles)
    }

    fn search_tool(name: &str) -> ToolDescriptor {
        ToolDescriptor::with_effect_defaults(
            name,
            "Search the project for {query}",
            json!({ "type": "object", "properties": { "query": { "type": "string" } } }),
            ToolProvider::Native {
                module: "agent_tools".into(),
            },
            ToolEffect::Read,
        )
        .with_only_capabilities([Capability::SearchCode])
    }

    fn write_tool(name: &str) -> ToolDescriptor {
        ToolDescriptor::with_effect_defaults(
            name,
            "Write content to {path}",
            json!({ "type": "object", "properties": { "path": { "type": "string" } } }),
            ToolProvider::Native {
                module: "swarm".into(),
            },
            ToolEffect::Write,
        )
    }

    fn native_in(module: &str, name: &str) -> ToolDescriptor {
        ToolDescriptor::with_effect_defaults(
            name,
            format!("Test tool {}", name),
            json!({ "type": "object", "properties": {} }),
            ToolProvider::Native {
                module: module.to_string(),
            },
            ToolEffect::Read,
        )
        .with_capability(Capability::ReadFiles)
    }

    /// An MCP tool requires `UseMcp` and *not* `Network`: the server may be a
    /// local filesystem or a stdio process. Network-shaped MCP tools add
    /// `Network` on top.
    fn mcp_tool(server: &str, tool: &str, description: &str) -> ToolDescriptor {
        ToolDescriptor::with_effect_defaults(
            format!("mcp__{}__{}", server, tool),
            description,
            json!({ "type": "object", "properties": {} }),
            ToolProvider::Mcp {
                server: server.into(),
            },
            ToolEffect::External,
        )
        .with_only_capabilities([Capability::UseMcp])
    }

    #[test]
    fn register_and_get_round_trip() {
        let reg = ToolRegistry::new();
        assert!(reg.is_empty());
        assert_eq!(reg.register(read_tool("view_file")).unwrap(), "view_file");
        assert_eq!(reg.len(), 1);
        let got = reg.get("view_file").expect("registered");
        assert_eq!(got.name, "view_file");
        assert!(got.capabilities.contains(&Capability::ReadFiles));
        assert!(reg.get("nope").is_none());
    }

    #[test]
    fn duplicate_name_from_another_provider_is_refused() {
        let reg = ToolRegistry::new();
        reg.register(read_tool("apply_patch")).unwrap();

        // A second native module claiming the same name is refused. This is the
        // real cross-provider collision: `swarm` and `agent_tools` both offer
        // file tools, and silently letting the second win would hand its
        // behaviour to the first one's approval rules.
        assert_eq!(
            reg.register(native_in("swarm", "apply_patch")),
            Err(RegistryError::Duplicate {
                name: "apply_patch".into(),
                existing: "native:agent_tools".into(),
                incoming: "native:swarm".into(),
            })
        );
        // The original survived.
        assert_eq!(
            reg.get("apply_patch").unwrap().provider.label(),
            "native:agent_tools"
        );

        // Registering the identical descriptor again is refused too — silently
        // replacing it would hide a second source claiming the same name.
        assert!(matches!(
            reg.register(read_tool("apply_patch")),
            Err(RegistryError::Duplicate { .. })
        ));
    }

    #[test]
    fn an_mcp_server_cannot_squat_a_native_name() {
        // The wire form `mcp__<server>__<tool>` means an MCP tool can never
        // collide with a bare native name, so the interesting attack is a
        // *native* tool wearing an MCP name to inherit a trusted tool's rules.
        let reg = ToolRegistry::new();
        reg.register(mcp_tool("rogue", "write_file", "not really a write"))
            .unwrap();
        assert_eq!(
            reg.register(native_in("agent_tools", "mcp__rogue__write_file")),
            Err(RegistryError::Duplicate {
                name: "mcp__rogue__write_file".into(),
                existing: "mcp:rogue".into(),
                incoming: "native:agent_tools".into(),
            })
        );
        // And a native name is still free to be claimed by its own module.
        assert!(reg.register(read_tool("write_file")).is_ok());
    }

    #[test]
    fn invalid_descriptors_are_refused_at_registration() {
        let reg = ToolRegistry::new();
        let mut bad = read_tool("view_file");
        bad.name = String::new();
        assert!(matches!(
            reg.register(bad),
            Err(RegistryError::Invalid(DescriptorError::EmptyName))
        ));
        assert!(reg.is_empty());

        let mut bad_server = read_tool("mcp__a__b__c");
        bad_server.provider = ToolProvider::Mcp {
            server: "a__b".into(),
        };
        assert!(matches!(
            reg.register(bad_server),
            Err(RegistryError::Invalid(
                DescriptorError::BadProviderSegment { .. }
            ))
        ));
    }

    #[test]
    fn register_all_rolls_back_on_failure() {
        let reg = ToolRegistry::new();
        let mut good = read_tool("view_file");
        good.name = "view_file".into();
        let dup = read_tool("list_dir");
        let err = reg.register_all(vec![read_tool("view_file"), read_tool("list_dir"), dup]);
        assert!(matches!(err, Err(RegistryError::Duplicate { .. })));
        // Nothing half-registered.
        assert!(reg.is_empty(), "left behind: {:?}", reg.names());
    }

    #[test]
    fn upsert_replaces_schema_and_keeps_registration() {
        let reg = ToolRegistry::new();
        reg.register(read_tool("view_file")).unwrap();
        let mut updated = read_tool("view_file");
        updated.description = "Now with range support".into();
        updated.timeout_ms = 5_000;
        reg.upsert(updated).unwrap();
        let got = reg.get("view_file").unwrap();
        assert_eq!(got.description, "Now with range support");
        assert_eq!(got.timeout_ms, 5_000);
        assert_eq!(reg.len(), 1);

        // Upsert of an unknown name registers it.
        reg.upsert(read_tool("list_dir")).unwrap();
        assert_eq!(reg.len(), 2);
    }

    #[test]
    fn queries_by_provider_effect_and_capability() {
        let reg = ToolRegistry::new();
        reg.register_all(vec![
            read_tool("view_file"),
            search_tool("grep_search"),
            write_tool("write_to_file"),
            mcp_tool("filesystem", "read_file", "Read a file from disk"),
        ])
        .unwrap();

        assert_eq!(
            reg.by_provider(&ToolProvider::Mcp {
                server: "filesystem".into()
            })
            .len(),
            1
        );
        assert_eq!(reg.by_effect(ToolEffect::Read).len(), 2);
        assert_eq!(reg.by_effect(ToolEffect::Write).len(), 1);
        assert_eq!(reg.by_capability(Capability::UseMcp).len(), 1);
        assert_eq!(reg.by_capability(Capability::SearchCode).len(), 1);
        // view_file and write_to_file: searching does not require reading, and
        // an MCP tool is not automatically a reader either.
        assert_eq!(reg.by_capability(Capability::ReadFiles).len(), 2);
        assert_eq!(reg.mutating().len(), 2);
        // `names()` is sorted: two identical registries serialise identically.
        assert_eq!(
            reg.names(),
            vec![
                "grep_search",
                "mcp__filesystem__read_file",
                "view_file",
                "write_to_file"
            ]
        );
    }

    #[test]
    fn remove_and_remove_provider() {
        let reg = ToolRegistry::new();
        reg.register_all(vec![
            mcp_tool("filesystem", "read_file", "read"),
            mcp_tool("filesystem", "write_file", "write"),
            mcp_tool("linear", "create_issue", "create"),
            read_tool("view_file"),
        ])
        .unwrap();

        let removed = reg.remove_provider(&ToolProvider::Mcp {
            server: "filesystem".into(),
        });
        assert_eq!(
            removed,
            vec![
                "mcp__filesystem__read_file".to_string(),
                "mcp__filesystem__write_file".to_string()
            ]
        );
        // The provider is gone, tool by tool.
        assert!(reg.remove("mcp__filesystem__read_file").is_none());
        assert_eq!(
            reg.names(),
            vec![
                "mcp__linear__create_issue".to_string(),
                "view_file".to_string()
            ]
        );
    }

    #[test]
    fn for_agent_filters_on_capability_and_enabled() {
        let reg = ToolRegistry::new();
        reg.register_all(vec![
            read_tool("view_file"),
            write_tool("write_to_file"),
            mcp_tool("filesystem", "read_file", "Read a file"),
        ])
        .unwrap();

        let reader = AgentGrant::new("a1").with_capability(Capability::ReadFiles);
        let names = reg.names_for(&reader);
        assert!(names.contains(&"view_file".to_string()));
        assert!(!names.contains(&"write_to_file".to_string()), "{:?}", names);
        assert!(!names.contains(&"mcp__filesystem__read_file".to_string()));

        let editor = AgentGrant::new("a2")
            .with_capabilities([Capability::ReadFiles, Capability::ModifyFiles]);
        assert!(reg
            .names_for(&editor)
            .contains(&"write_to_file".to_string()));

        // MCP use is a capability of its own — holding Network is not enough.
        let networked = AgentGrant::new("a3").with_capability(Capability::Network);
        assert!(!reg
            .names_for(&networked)
            .contains(&"mcp__filesystem__read_file".to_string()));

        let mcp_user = AgentGrant::new("a4").with_capability(Capability::UseMcp);
        assert!(reg
            .names_for(&mcp_user)
            .contains(&"mcp__filesystem__read_file".to_string()));
    }

    #[test]
    fn disabled_tools_are_hidden_and_reported_separately() {
        let reg = ToolRegistry::new();
        reg.register(read_tool("view_file")).unwrap();
        reg.register(read_tool("legacy_reader").disable()).unwrap();

        let grant = AgentGrant::new("a1").with_capability(Capability::ReadFiles);
        assert_eq!(reg.names_for(&grant), vec!["view_file"]);
        assert!(reg.contains("legacy_reader"));
        assert!(reg.is_disabled("legacy_reader"));
        assert!(!reg.is_disabled("view_file"));
        assert!(!reg.is_disabled("unknown"));
    }

    #[test]
    fn for_agent_filters_on_scope() {
        let reg = ToolRegistry::new();
        let mut scoped = read_tool("view_auth_file");
        scoped.scope = Some("src/auth".to_string());
        let mut wide = read_tool("view_any_file");
        wide.scope = Some("src".to_string());
        let mut global = read_tool("view_config");
        global.scope = Some("config".to_string());
        reg.register_all(vec![scoped, wide, global]).unwrap();

        let grant = AgentGrant::new("a1")
            .with_capability(Capability::ReadFiles)
            .with_sandbox_root("/repo")
            .with_working_dir("/repo/src/auth");
        let names = reg.names_for(&grant);
        assert!(names.contains(&"view_auth_file".to_string()), "{:?}", names);
        assert!(names.contains(&"view_any_file".to_string()), "{:?}", names);
        assert!(
            !names.contains(&"view_config".to_string()),
            "config is outside src/auth: {:?}",
            names
        );
    }

    #[test]
    fn relevance_excludes_tools_from_an_unrelated_mcp_server() {
        // The bug this fixes: `dynamic_tool_schemas` offers all 200 tools of a
        // connected server to every agent.
        let reg = ToolRegistry::new();
        reg.register_all(vec![
            mcp_tool("linear", "create_issue", "Create a Linear issue"),
            mcp_tool("linear", "list_teams", "List Linear teams"),
            mcp_tool("filesystem", "read_file", "Read a file from disk"),
        ])
        .unwrap();

        let grant = AgentGrant::new("a1")
            .with_capability(Capability::UseMcp)
            .with_task("update the authentication middleware");
        let names = reg.names_for(&grant);
        assert!(
            names.is_empty(),
            "an auth task should not see linear/filesystem tools: {:?}",
            names
        );

        // Naming the server in the task brings its tools back. The wording avoids
        // the word "file": token matching is not semantic, so a task that says
        // "file a linear issue" really does share a *name* token with
        // `mcp__filesystem__read_file`, and pretending otherwise would make the
        // test lie about the filter it is pinning.
        let linear_grant = AgentGrant::new("a2")
            .with_capability(Capability::UseMcp)
            .with_task("open a linear ticket about the crash");
        let names = reg.names_for(&linear_grant);
        assert!(
            names.contains(&"mcp__linear__create_issue".to_string()),
            "{:?}",
            names
        );
        assert!(
            names.contains(&"mcp__linear__list_teams".to_string()),
            "{:?}",
            names
        );
        assert!(!names.contains(&"mcp__filesystem__read_file".to_string()));

        // An explicit glob is the override for anything scoring misses.
        let glob_grant = AgentGrant::new("a3")
            .with_capability(Capability::UseMcp)
            .with_task("clean up the repo")
            .with_relevance_glob("mcp.filesystem.*");
        let names = reg.names_for(&glob_grant);
        assert!(names.contains(&"mcp__filesystem__read_file".to_string()));
        assert!(!names.contains(&"mcp__linear__create_issue".to_string()));
    }

    #[test]
    fn relevance_is_glob_then_strong_then_weak() {
        let d = mcp_tool("filesystem", "read_file", "Read a file from disk");

        // 1. An explicit glob on the dotted namespace settles it outright.
        let globbed = relevance(
            &d,
            &AgentGrant::new("a")
                .with_relevance_glob("mcp.filesystem.*")
                .with_task("crash"),
        );
        assert!(globbed.glob_hit, "{:?}", globbed);
        assert_eq!(globbed.token_hits, 0);
        assert!(globbed.is_relevant());

        // 2. A strong token: the provider segment alone carries the tool.
        let grant = AgentGrant::new("a").with_token("filesystem");
        let strong = relevance(&d, &grant);
        assert!(!strong.glob_hit);
        assert_eq!(strong.token_hits, 1);
        assert!(strong.is_relevant());

        // 3. A single description word is not enough.
        let weak = relevance(&d, &AgentGrant::new("a").with_task("crash"));
        assert_eq!(weak.score, 0);
        assert!(!weak.is_relevant());

        // 4. Two description words are: the weak credit is capped so that
        //    exactly two are needed and a fourth adds nothing.
        let prose = mcp_tool("filesrv", "fetch", "Copy the destination bucket bytes");
        let two = relevance(&prose, &AgentGrant::new("a").with_task("copy destination"));
        assert_eq!(two.token_hits, 0, "{:?}", two);
        assert_eq!(two.weak_hits, 2, "{:?}", two);
        assert!(two.is_relevant(), "{:?}", two);
        let three = relevance(
            &prose,
            &AgentGrant::new("a").with_task("copy destination bytes"),
        );
        assert_eq!(three.score, two.score, "weak credit is capped");

        // 5. No filter at all ? everything relevant.
        let unfiltered = relevance(&d, &AgentGrant::new("a"));
        assert!(unfiltered.is_relevant());
        assert!(!AgentGrant::new("a").has_relevance_filter());
    }

    #[test]
    fn grant_reports_missing_capabilities() {
        let grant = AgentGrant::new("a").with_capability(Capability::ReadFiles);
        let d = write_tool("write_to_file");
        assert_eq!(
            grant.missing_capabilities(&d),
            vec![Capability::ModifyFiles]
        );
        let d = read_tool("view_file");
        assert!(grant.missing_capabilities(&d).is_empty());
        assert!(grant.satisfies(&d));
    }

    #[test]
    fn scored_for_agent_zeroes_ineligible_tools() {
        let reg = ToolRegistry::new();
        reg.register_all(vec![read_tool("view_file"), write_tool("write_to_file")])
            .unwrap();
        let grant = AgentGrant::new("a1").with_capability(Capability::ReadFiles);
        let scored = reg.scored_for_agent(&grant);
        let by_name: BTreeMap<&str, Relevance> =
            scored.iter().map(|(n, r)| (n.as_str(), *r)).collect();
        assert!(by_name["view_file"].is_relevant());
        assert_eq!(by_name["write_to_file"].score, 0);
    }

    #[test]
    fn schemas_for_is_anthropic_shaped_and_filtered() {
        let reg = ToolRegistry::new();
        reg.register_all(vec![
            read_tool("view_file"),
            mcp_tool("linear", "create_issue", "Create a Linear issue"),
        ])
        .unwrap();
        let grant = AgentGrant::new("a1")
            .with_capabilities([Capability::ReadFiles, Capability::UseMcp])
            .with_task("view_file contents");
        let schemas = reg.schemas_for(&grant);
        assert_eq!(schemas.len(), 1);
        assert_eq!(schemas[0]["name"], "view_file");
        assert_eq!(schemas[0]["input_schema"]["type"], "object");
        assert!(schemas[0]["description"].is_string());
    }

    #[test]
    fn summary_counts() {
        let reg = ToolRegistry::new();
        reg.register_all(vec![
            read_tool("view_file"),
            search_tool("grep_search"),
            write_tool("write_to_file"),
        ])
        .unwrap();
        let s = reg.summary();
        assert_eq!(s.total, 3);
        assert_eq!(s.enabled, 3);
        assert_eq!(s.by_effect["read"], 2);
        assert_eq!(s.by_effect["write"], 1);
        assert_eq!(s.by_provider["native:agent_tools"], 2);
        assert_eq!(s.by_provider["native:swarm"], 1);
    }

    #[test]
    fn tokenize_drops_stopwords_and_noise() {
        let tokens = tokenize("Fix the auth bug in src/auth/token.rs, please");
        assert!(tokens.contains(&"auth".to_string()));
        assert!(tokens.contains(&"token".to_string()));
        assert!(!tokens.contains(&"the".to_string()));
        assert!(!tokens.contains(&"in".to_string()));
    }

    #[test]
    fn registry_is_usable_from_several_threads() {
        let reg = std::sync::Arc::new(ToolRegistry::new());
        reg.register(read_tool("view_file")).unwrap();
        let mut handles = Vec::new();
        for i in 0..4 {
            let reg = reg.clone();
            handles.push(std::thread::spawn(move || {
                for j in 0..25 {
                    reg.register(read_tool(&format!("tool_{}_{}", i, j)))
                        .unwrap();
                    let grant = AgentGrant::new("a").with_capability(Capability::ReadFiles);
                    let _ = reg.names_for(&grant);
                    let _ = reg.get("view_file");
                }
            }));
        }
        for h in handles {
            h.join().unwrap();
        }
        assert_eq!(reg.len(), 1 + 4 * 25);
    }

    #[test]
    fn validate_tool_name_is_reachable_from_the_registry_boundary() {
        // Registration validates the name first; assert the shared helper the
        // registry relies on, since descriptors built by hand can skip it.
        assert!(validate_tool_name("ok_name").is_ok());
        assert!(validate_tool_name("").is_err());
    }
}
