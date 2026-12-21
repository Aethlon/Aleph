//! Registered headless-daemon agents.
//!
//! An *agent profile* is the durable definition of one agent the daemon can
//! run for one project; an *agent summary* is the read model (profile fields
//! plus live status). Neither carries credentials: `model` is an opaque
//! provider/model identifier such as `anthropic/claude-sonnet-4-5`, never a
//! key. Trigger bindings live in [`crate::triggers`]; the `agent.*` lifecycle
//! event payloads live in [`crate::events`].

use serde::{Deserialize, Serialize};

use crate::ids::{AgentId, ProjectId, RunId};

/// Lifecycle state of one registered daemon agent.
///
/// `Registered` is the state right after registration, before the agent has
/// been activated; `Disabled` is an operator pause (the agent is kept but
/// triggers refuse to fire); `Retired` is terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentStatus {
    Registered,
    Idle,
    Running,
    Suspended,
    Disabled,
    Retired,
}

impl AgentStatus {
    pub const ALL: &'static [AgentStatus] = &[
        AgentStatus::Registered,
        AgentStatus::Idle,
        AgentStatus::Running,
        AgentStatus::Suspended,
        AgentStatus::Disabled,
        AgentStatus::Retired,
    ];

    /// A settled state: the agent will not run again without re-registering.
    pub fn is_terminal(self) -> bool {
        matches!(self, AgentStatus::Retired)
    }

    /// Actively executing a run.
    pub fn is_live(self) -> bool {
        matches!(self, AgentStatus::Running)
    }

    /// Whether a trigger may fire this agent. `Disabled` and `Retired` refuse;
    /// every other state accepts (concurrency decides skip vs queue while a
    /// run is in flight).
    pub fn accepts_triggers(self) -> bool {
        !matches!(self, AgentStatus::Disabled | AgentStatus::Retired)
    }
}

/// The durable definition of one daemon agent within one project.
///
/// This is the desired state a registration/update writes; live state is
/// [`AgentSummary`]. Optional fields are omitted on the wire when absent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentProfile {
    pub agent: AgentId,
    pub project: ProjectId,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Opaque provider/model identifier. Never a credential.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Working directory the agent runs in, when the daemon pins one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    /// Desired enablement. A disabled agent keeps its profile but refuses
    /// trigger fires.
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
}

/// The read model for one registered agent: identity plus live status.
///
/// Safe to list/log: it carries no prompt text and no credentials.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentSummary {
    pub agent: AgentId,
    pub project: ProjectId,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    pub status: AgentStatus,
    pub enabled: bool,
    /// The run currently executing, when `status` is `running`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_run: Option<RunId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_seen_at_ms: Option<u64>,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile() -> AgentProfile {
        AgentProfile {
            agent: AgentId::new("agent-1").unwrap(),
            project: ProjectId::new("proj-1").unwrap(),
            name: "Release bot".into(),
            role: Some("maintainer".into()),
            description: Some("Cuts releases on demand".into()),
            model: Some("anthropic/claude-sonnet-4-5".into()),
            cwd: Some("apps/desktop".into()),
            enabled: true,
            tags: vec!["release".into(), "ci".into()],
        }
    }

    #[test]
    fn status_wire_names_are_snake_case() {
        assert_eq!(
            serde_json::to_string(&AgentStatus::Registered).unwrap(),
            "\"registered\""
        );
        assert_eq!(
            serde_json::to_string(&AgentStatus::Retired).unwrap(),
            "\"retired\""
        );
        assert_eq!(
            serde_json::from_str::<AgentStatus>("\"status_changed\"").is_err(),
            true
        );
        assert_eq!(
            serde_json::from_str::<AgentStatus>("\"idle\"").unwrap(),
            AgentStatus::Idle
        );
    }

    #[test]
    fn terminal_live_and_trigger_acceptance_are_coherent() {
        for status in AgentStatus::ALL {
            assert!(
                !(status.is_terminal() && status.is_live()),
                "{status:?} cannot be both terminal and live"
            );
        }
        assert!(AgentStatus::Retired.is_terminal());
        assert!(AgentStatus::Running.is_live());
        assert!(AgentStatus::Idle.accepts_triggers());
        assert!(!AgentStatus::Disabled.accepts_triggers());
        assert!(!AgentStatus::Retired.accepts_triggers());
        assert_eq!(AgentStatus::ALL.len(), 6);
    }

    #[test]
    fn profile_and_summary_round_trip() {
        let profile = profile();
        let json = serde_json::to_string(&profile).unwrap();
        assert_eq!(
            serde_json::from_str::<AgentProfile>(&json).unwrap(),
            profile
        );

        let summary = AgentSummary {
            agent: AgentId::new("agent-1").unwrap(),
            project: ProjectId::new("proj-1").unwrap(),
            name: "Release bot".into(),
            role: Some("maintainer".into()),
            status: AgentStatus::Running,
            enabled: true,
            current_run: Some(RunId::new("run-9").unwrap()),
            last_seen_at_ms: Some(1_700_000_100_000),
            created_at_ms: 1_700_000_000_000,
            updated_at_ms: 1_700_000_100_000,
        };
        let json = serde_json::to_string(&summary).unwrap();
        assert_eq!(
            serde_json::from_str::<AgentSummary>(&json).unwrap(),
            summary
        );
        let value = serde_json::to_value(&summary).unwrap();
        assert_eq!(value["agent"], "agent-1");
        assert_eq!(value["project"], "proj-1");
        assert_eq!(value["status"], "running");
        assert_eq!(value["current_run"], "run-9");
    }

    #[test]
    fn absent_optionals_are_omitted_and_default_on_read() {
        let summary = AgentSummary {
            agent: AgentId::new("agent-2").unwrap(),
            project: ProjectId::new("proj-1").unwrap(),
            name: "Idle bot".into(),
            role: None,
            status: AgentStatus::Registered,
            enabled: false,
            current_run: None,
            last_seen_at_ms: None,
            created_at_ms: 1,
            updated_at_ms: 2,
        };
        let value = serde_json::to_value(&summary).unwrap();
        assert!(value.get("role").is_none());
        assert!(value.get("current_run").is_none());
        assert!(value.get("last_seen_at_ms").is_none());
        let back: AgentSummary = serde_json::from_value(value).unwrap();
        assert_eq!(back, summary);
    }
}
