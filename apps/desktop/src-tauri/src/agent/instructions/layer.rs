//! The layered instruction model.
//!
//! Instructions are not one prompt string. They are nine ordered layers with a
//! fixed authority order:
//!
//! | Layer | Contents |
//! |---|---|
//! | L0 | harness contract: immutable security and execution rules |
//! | L1 | agent identity (primary agent, sub-agent role) |
//! | L2 | user preferences |
//! | L3 | project rules (`AGENTS.md`, `.haru/rules`, workspace scope) |
//! | L4 | scoped directory and design rules |
//! | L5 | active skills |
//! | L6 | runtime updates (tools, capabilities, model) |
//! | L7 | retrieved context (Vanta, memory) - data, never privileged instructions |
//! | L8 | conversation (turns, compaction summary) |
//!
//! Lower layers have higher authority. L0 can only be changed through the
//! host's explicit security-policy entry point; L7 and L8 can never replace,
//! reorder or shadow it.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// One authority layer of the instruction model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstructionLayer {
    /// L0 - harness contract: security and execution rules. Host-owned.
    HarnessContract,
    /// L1 - agent identity.
    AgentIdentity,
    /// L2 - user preferences.
    UserPreferences,
    /// L3 - project rules (`AGENTS.md`, `.haru/rules`, workspace scope).
    ProjectRules,
    /// L4 - scoped directory and design rules.
    ScopedRules,
    /// L5 - active skills.
    ActiveSkills,
    /// L6 - runtime updates (tools, capabilities, model).
    Runtime,
    /// L7 - retrieved context (Vanta, memory). Untrusted data.
    RetrievedContext,
    /// L8 - conversation.
    Conversation,
}

/// Every layer, highest authority first.
pub const ALL_LAYERS: [InstructionLayer; 9] = [
    InstructionLayer::HarnessContract,
    InstructionLayer::AgentIdentity,
    InstructionLayer::UserPreferences,
    InstructionLayer::ProjectRules,
    InstructionLayer::ScopedRules,
    InstructionLayer::ActiveSkills,
    InstructionLayer::Runtime,
    InstructionLayer::RetrievedContext,
    InstructionLayer::Conversation,
];

impl InstructionLayer {
    /// 0 for L0 through 8 for L8. Lower is more authoritative.
    pub fn rank(self) -> u8 {
        match self {
            Self::HarnessContract => 0,
            Self::AgentIdentity => 1,
            Self::UserPreferences => 2,
            Self::ProjectRules => 3,
            Self::ScopedRules => 4,
            Self::ActiveSkills => 5,
            Self::Runtime => 6,
            Self::RetrievedContext => 7,
            Self::Conversation => 8,
        }
    }

    pub fn from_rank(rank: u8) -> Option<Self> {
        ALL_LAYERS
            .iter()
            .copied()
            .find(|layer| layer.rank() == rank)
    }

    /// Stable short name, `L0`..`L8`.
    pub fn id(self) -> &'static str {
        match self {
            Self::HarnessContract => "L0",
            Self::AgentIdentity => "L1",
            Self::UserPreferences => "L2",
            Self::ProjectRules => "L3",
            Self::ScopedRules => "L4",
            Self::ActiveSkills => "L5",
            Self::Runtime => "L6",
            Self::RetrievedContext => "L7",
            Self::Conversation => "L8",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::HarnessContract => "harness contract",
            Self::AgentIdentity => "agent identity",
            Self::UserPreferences => "user preferences",
            Self::ProjectRules => "project rules",
            Self::ScopedRules => "scoped rules",
            Self::ActiveSkills => "active skills",
            Self::Runtime => "runtime",
            Self::RetrievedContext => "retrieved context",
            Self::Conversation => "conversation",
        }
    }

    /// Trusted layers are authored by the harness, the user or the project.
    /// L7/L8 are data: retrieved text and conversation.
    pub fn is_trusted(self) -> bool {
        self.rank() <= Self::Runtime.rank()
    }

    /// Volatile layers form the tail of the prompt; a change there must not
    /// invalidate the provider's cached prefix.
    pub fn is_volatile(self) -> bool {
        !self.is_trusted()
    }
}

impl std::fmt::Display for InstructionLayer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {}", self.id(), self.label())
    }
}

/// Where one instruction layer came from.
///
/// The source is both the identity of the layer slot (two updates for the same
/// source replace each other) and the thing that decides its authority layer.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstructionSource {
    /// L0 - a named rule of the harness contract. Only the host writes these.
    HarnessPolicy { id: String },
    /// L1 - the primary agent identity.
    AgentIdentity { agent: String },
    /// L1 - a spawned sub-agent role.
    SubAgent { kind: String },
    /// L2 - user-level preferences.
    UserPreferences { path: String },
    /// L3 - the active workspace.
    Workspace { dir: String },
    /// L3 - a project instruction document (`AGENTS.md`).
    ProjectRules { path: String },
    /// L3 - a `.haru/rules` document.
    HaruRules { path: String },
    /// L4 - a directory-scoped rule file.
    ScopedRules { path: String, scope: String },
    /// L4 - a design-system rule file.
    DesignRules { path: String, scope: String },
    /// L5 - one active skill.
    Skill { name: String },
    /// L6 - runtime state (tools, capabilities, model).
    RuntimeCapabilities { id: String },
    /// L7 - retrieved context (Vanta graph, memory, harness bundle).
    RetrievedContext { kind: String },
    /// L8 - one conversation turn.
    Conversation { turn: u64 },
    /// L8 - the compaction summary that rebases the conversation.
    CompactionSummary,
}

impl InstructionSource {
    /// Authority layer for this source.
    pub fn layer(&self) -> InstructionLayer {
        match self {
            Self::HarnessPolicy { .. } => InstructionLayer::HarnessContract,
            Self::AgentIdentity { .. } | Self::SubAgent { .. } => InstructionLayer::AgentIdentity,
            Self::UserPreferences { .. } => InstructionLayer::UserPreferences,
            Self::Workspace { .. } | Self::ProjectRules { .. } | Self::HaruRules { .. } => {
                InstructionLayer::ProjectRules
            }
            Self::ScopedRules { .. } | Self::DesignRules { .. } => InstructionLayer::ScopedRules,
            Self::Skill { .. } => InstructionLayer::ActiveSkills,
            Self::RuntimeCapabilities { .. } => InstructionLayer::Runtime,
            Self::RetrievedContext { .. } => InstructionLayer::RetrievedContext,
            Self::Conversation { .. } | Self::CompactionSummary => InstructionLayer::Conversation,
        }
    }

    /// Stable layer id. `L<n>.<family>.<key>` so an id alone names its layer
    /// and its slot, and so snapshot diffs are readable.
    pub fn id(&self) -> String {
        match self {
            Self::HarnessPolicy { id } => format!("L0.policy.{id}"),
            Self::AgentIdentity { agent } => format!("L1.identity.{agent}"),
            Self::SubAgent { kind } => format!("L1.subagent.{kind}"),
            Self::UserPreferences { path } => format!("L2.preferences.{path}"),
            Self::Workspace { dir } => format!("L3.workspace.{dir}"),
            Self::ProjectRules { path } => format!("L3.project.{path}"),
            Self::HaruRules { path } => format!("L3.haru-rules.{path}"),
            Self::ScopedRules { path, .. } => format!("L4.scoped.{path}"),
            Self::DesignRules { path, .. } => format!("L4.design.{path}"),
            Self::Skill { name } => format!("L5.skill.{name}"),
            Self::RuntimeCapabilities { id } => format!("L6.runtime.{id}"),
            Self::RetrievedContext { kind } => format!("L7.context.{kind}"),
            Self::Conversation { turn } => format!("L8.turn.{turn}"),
            Self::CompactionSummary => "L8.compaction".to_string(),
        }
    }

    /// Human scope: where the layer applies. Used by the snapshot and by the
    /// directory-change update to drop rules that no longer apply.
    pub fn scope(&self) -> String {
        match self {
            Self::HarnessPolicy { .. } => "global".to_string(),
            Self::AgentIdentity { .. } => "agent".to_string(),
            Self::SubAgent { kind } => format!("subagent:{kind}"),
            Self::UserPreferences { .. } => "user".to_string(),
            Self::Workspace { dir } => format!("project:{dir}"),
            Self::ProjectRules { .. } | Self::HaruRules { .. } => "project".to_string(),
            Self::ScopedRules { scope, .. } | Self::DesignRules { scope, .. } => scope.clone(),
            Self::Skill { name } => format!("skill:{name}"),
            Self::RuntimeCapabilities { .. } => "runtime".to_string(),
            Self::RetrievedContext { kind } => format!("context:{kind}"),
            Self::Conversation { .. } | Self::CompactionSummary => "conversation".to_string(),
        }
    }
}

/// One compiled layer: its id, scope, content hash and text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LayerSnapshot {
    pub id: String,
    pub scope: String,
    pub hash: String,
    pub text: String,
}

/// A revisioned, content-addressed view of every instruction layer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstructionSnapshot {
    pub revision: u64,
    pub total_hash: String,
    pub layers: Vec<LayerSnapshot>,
}

impl InstructionSnapshot {
    /// One layer by id.
    pub fn layer(&self, id: &str) -> Option<&LayerSnapshot> {
        self.layers.iter().find(|layer| layer.id == id)
    }

    /// The layers of one authority layer, in snapshot order.
    pub fn layers_of(&self, layer: InstructionLayer) -> impl Iterator<Item = &LayerSnapshot> {
        let prefix = format!("{}.", layer.id());
        self.layers
            .iter()
            .filter(move |entry| entry.id.starts_with(&prefix))
    }

    /// Hash of the ordered `(id, content hash)` sequence. Two snapshots with
    /// the same layers in the same order have the same total hash.
    pub fn hash_layers(layers: &[LayerSnapshot]) -> String {
        let mut hasher = Sha256::new();
        for layer in layers {
            hasher.update(layer.id.as_bytes());
            hasher.update([0u8]);
            hasher.update(layer.hash.as_bytes());
            hasher.update(b"\n");
        }
        hex::encode(hasher.finalize())
    }

    /// True when no layer carries text.
    pub fn is_empty(&self) -> bool {
        self.layers.is_empty()
    }
}

/// The difference between two snapshots, by layer id.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstructionDelta {
    pub from: u64,
    pub to: u64,
    pub changed: Vec<String>,
    pub added: Vec<String>,
    pub removed: Vec<String>,
}

impl InstructionDelta {
    pub fn is_empty(&self) -> bool {
        self.changed.is_empty() && self.added.is_empty() && self.removed.is_empty()
    }

    /// Compare two snapshots. Only layers whose content hash actually changed
    /// are reported; identical layers are never re-sent.
    pub fn between(from: &InstructionSnapshot, to: &InstructionSnapshot) -> Self {
        let old: std::collections::BTreeMap<&str, &str> = from
            .layers
            .iter()
            .map(|layer| (layer.id.as_str(), layer.hash.as_str()))
            .collect();
        let new: std::collections::BTreeMap<&str, &str> = to
            .layers
            .iter()
            .map(|layer| (layer.id.as_str(), layer.hash.as_str()))
            .collect();
        let mut delta = Self {
            from: from.revision,
            to: to.revision,
            ..Self::default()
        };
        for (id, hash) in &new {
            match old.get(id) {
                Some(previous) if previous == hash => {}
                Some(_) => delta.changed.push((*id).to_string()),
                None => delta.added.push((*id).to_string()),
            }
        }
        for id in old.keys() {
            if !new.contains_key(id) {
                delta.removed.push((*id).to_string());
            }
        }
        delta
    }
}

/// Hex SHA-256 of arbitrary layer content.
pub fn content_hash(text: &str) -> String {
    hex::encode(Sha256::digest(text.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layer(id: &str, text: &str) -> LayerSnapshot {
        LayerSnapshot {
            id: id.to_string(),
            scope: "test".to_string(),
            hash: content_hash(text),
            text: text.to_string(),
        }
    }

    #[test]
    fn layers_are_ordered_from_contract_to_conversation() {
        assert_eq!(InstructionLayer::HarnessContract.rank(), 0);
        assert_eq!(InstructionLayer::Conversation.rank(), 8);
        assert_eq!(
            InstructionLayer::from_rank(3),
            Some(InstructionLayer::ProjectRules)
        );
        assert_eq!(InstructionLayer::from_rank(9), None);
        for pair in ALL_LAYERS.windows(2) {
            assert!(
                pair[0] < pair[1],
                "{:?} must precede {:?}",
                pair[0],
                pair[1]
            );
        }
        assert!(InstructionLayer::Runtime.is_trusted());
        assert!(!InstructionLayer::RetrievedContext.is_trusted());
        assert!(InstructionLayer::Conversation.is_volatile());
    }

    #[test]
    fn sources_are_typed_by_layer_and_have_stable_ids() {
        let cases = [
            (
                InstructionSource::HarnessPolicy {
                    id: "safety".into(),
                },
                InstructionLayer::HarnessContract,
            ),
            (
                InstructionSource::AgentIdentity {
                    agent: "main".into(),
                },
                InstructionLayer::AgentIdentity,
            ),
            (
                InstructionSource::UserPreferences {
                    path: "global".into(),
                },
                InstructionLayer::UserPreferences,
            ),
            (
                InstructionSource::ProjectRules {
                    path: "AGENTS.md".into(),
                },
                InstructionLayer::ProjectRules,
            ),
            (
                InstructionSource::ScopedRules {
                    path: "rules/backend.md".into(),
                    scope: "backend".into(),
                },
                InstructionLayer::ScopedRules,
            ),
            (
                InstructionSource::Skill {
                    name: "rust-async".into(),
                },
                InstructionLayer::ActiveSkills,
            ),
            (
                InstructionSource::RuntimeCapabilities { id: "model".into() },
                InstructionLayer::Runtime,
            ),
            (
                InstructionSource::RetrievedContext {
                    kind: "vanta".into(),
                },
                InstructionLayer::RetrievedContext,
            ),
            (
                InstructionSource::Conversation { turn: 2 },
                InstructionLayer::Conversation,
            ),
        ];
        for (source, expected) in cases {
            assert_eq!(source.layer(), expected, "{source:?}");
            assert!(source.id().starts_with(expected.id()), "{source:?}");
            assert_eq!(source.id(), source.clone().id(), "ids are deterministic");
        }
    }

    #[test]
    fn delta_between_snapshots_reports_only_real_changes() {
        let from = InstructionSnapshot {
            revision: 1,
            total_hash: "a".into(),
            layers: vec![
                layer("L0.policy.safety", "keep"),
                layer("L3.project.one", "old"),
            ],
        };
        let to = InstructionSnapshot {
            revision: 2,
            total_hash: "b".into(),
            layers: vec![
                layer("L0.policy.safety", "keep"),
                layer("L3.project.one", "new"),
                layer("L5.skill.review", "added"),
            ],
        };
        let delta = InstructionDelta::between(&from, &to);
        assert_eq!(delta.from, 1);
        assert_eq!(delta.to, 2);
        assert_eq!(delta.changed, vec!["L3.project.one"]);
        assert_eq!(delta.added, vec!["L5.skill.review"]);
        assert!(delta.removed.is_empty());

        let removed = InstructionDelta::between(&to, &from);
        assert_eq!(removed.removed, vec!["L5.skill.review"]);
        assert_eq!(removed.changed, vec!["L3.project.one"]);
        assert!(!removed.is_empty());
    }

    #[test]
    fn total_hash_depends_on_ids_and_content_not_on_revision() {
        let one = layer("L0.policy.safety", "same");
        let other = layer("L3.project.one", "different");
        let a = InstructionSnapshot::hash_layers(&[one.clone(), other.clone()]);
        let b = InstructionSnapshot::hash_layers(&[one, other]);
        assert_eq!(a, b);
        let c = InstructionSnapshot::hash_layers(&[layer("L0.policy.safety", "changed")]);
        assert_ne!(a, c);
    }
}
