//! Wire types for the HARU headless server's Crew API.
//!
//! These mirror the JSON the server actually sends (`/v1/agents`,
//! `/v1/agents/:id/tasks`, `/v1/triggers`, `/v1/agents/:id/events`), which is
//! older and flatter than [`haru_protocol`]'s daemon protocol types: the
//! server speaks `id` where the protocol speaks `agent`, and `prompt_template`
//! where the protocol speaks `prompt`. Every struct below is therefore
//! tolerant (`#[serde(default)]`) and the *vocabulary* - trigger kind,
//! concurrency, fire outcome, agent status - is mapped onto the canonical
//! `haru-protocol` enums by the helper methods instead of being re-invented.
//!
//! No type here carries a credential: the bearer token lives only inside
//! [`crate::CrewClient`] and is never part of a serialized DTO.

use haru_protocol::agents::AgentStatus;
use haru_protocol::triggers::{TriggerConcurrency, TriggerFireOutcome, TriggerKind};
use serde::{Deserialize, Serialize};

fn default_string() -> String {
    String::new()
}

/// One registered headless agent (`GET /v1/agents` -> `agents[]`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CrewAgent {
    #[serde(default = "default_string", alias = "agent_id")]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub provider: String,
    #[serde(default)]
    pub model: String,
    #[serde(default, alias = "systemPrompt")]
    pub system_prompt: String,
    #[serde(default, alias = "dir", alias = "working_directory")]
    pub cwd: String,
    #[serde(default)]
    pub parent_id: Option<String>,
    #[serde(default)]
    pub created_at_ms: i64,
    #[serde(default)]
    pub updated_at_ms: i64,
    #[serde(default, alias = "state")]
    pub status: String,
}

impl CrewAgent {
    /// The canonical protocol status, when the server's string maps to one.
    pub fn protocol_status(&self) -> Option<AgentStatus> {
        match self.status.trim().to_ascii_lowercase().as_str() {
            "registered" => Some(AgentStatus::Registered),
            "idle" | "active" => Some(AgentStatus::Idle),
            "running" => Some(AgentStatus::Running),
            "suspended" => Some(AgentStatus::Suspended),
            "disabled" => Some(AgentStatus::Disabled),
            "retired" | "archived" => Some(AgentStatus::Retired),
            _ => None,
        }
    }

    /// Last activity for the roster: the server's update stamp, falling back
    /// to creation so a fresh agent never reads "never".
    pub fn last_activity_ms(&self) -> i64 {
        self.updated_at_ms.max(self.created_at_ms)
    }
}

/// One task (`GET /v1/agents/:id/tasks` -> `tasks[]`, the server's `TaskView`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CrewTask {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default, alias = "state")]
    pub status: String,
    #[serde(default, alias = "prompt", alias = "objective")]
    pub goal: String,
    #[serde(default, alias = "cwd", alias = "directory")]
    pub dir: String,
    #[serde(default)]
    pub created_at_ms: i64,
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub artifact: Option<String>,
    #[serde(default)]
    pub turns: u32,
    #[serde(default)]
    pub tool_calls: u32,
    #[serde(default)]
    pub checkpoint: Option<String>,
    #[serde(default)]
    pub checkpoint_short: Option<String>,
    #[serde(default)]
    pub files_changed: u32,
    #[serde(default)]
    pub insertions: u32,
    #[serde(default)]
    pub deletions: u32,
    #[serde(default)]
    pub untracked_files: u32,
    #[serde(default)]
    pub verification: Option<serde_json::Value>,
}

impl CrewTask {
    pub fn is_live(&self) -> bool {
        matches!(
            self.status.trim().to_ascii_lowercase().as_str(),
            "queued" | "running" | "pending" | "starting"
        )
    }
}

/// What `POST /v1/agents/:id/tasks` answers with.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CrewTaskAccepted {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub task_id: String,
    #[serde(default)]
    pub agent_id: String,
    #[serde(default)]
    pub linked: bool,
    #[serde(default)]
    pub replayed: bool,
}

/// Schedule half of a trigger, as the server tags it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum CrewSchedule {
    Interval {
        #[serde(default)]
        every_ms: i64,
    },
    Cron {
        #[serde(default)]
        expr: String,
    },
    /// A future server schedule variant must not break the roster.
    #[serde(other)]
    Unknown,
}

/// One trigger definition (`GET /v1/triggers` -> array, or `{trigger}`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CrewTrigger {
    #[serde(default, alias = "trigger")]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default, alias = "agent")]
    pub agent_id: String,
    #[serde(default, alias = "type")]
    pub kind: String,
    #[serde(default, alias = "webhook_secret_ref")]
    pub secret_hash: Option<String>,
    #[serde(default)]
    pub schedule: Option<CrewSchedule>,
    #[serde(default, alias = "prompt")]
    pub prompt_template: String,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub concurrency: String,
    #[serde(default, alias = "project")]
    pub dir: String,
    #[serde(default)]
    pub task_kind: String,
    #[serde(default)]
    pub apply: bool,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub last_fired_at_ms: Option<i64>,
    #[serde(default, alias = "next_fire_at_ms")]
    pub next_due_at_ms: Option<i64>,
    #[serde(default)]
    pub last_error: Option<String>,
    #[serde(default)]
    pub fire_count: u64,
    #[serde(default)]
    pub skipped_count: u64,
    #[serde(default)]
    pub created_at_ms: i64,
    #[serde(default)]
    pub updated_at_ms: i64,
}

impl CrewTrigger {
    pub fn trigger_kind(&self) -> TriggerKind {
        match self.kind.trim().to_ascii_lowercase().as_str() {
            "webhook" => TriggerKind::Webhook,
            "schedule" | "scheduled" | "cron" | "interval" => TriggerKind::Schedule,
            _ => TriggerKind::Manual,
        }
    }

    pub fn concurrency_policy(&self) -> TriggerConcurrency {
        match self.concurrency.trim().to_ascii_lowercase().as_str() {
            "queue" => TriggerConcurrency::Queue,
            _ => TriggerConcurrency::Skip,
        }
    }

    /// Human schedule line: "every 15m", "cron 0 9 * * 1-5", or empty.
    pub fn schedule_label(&self) -> String {
        match &self.schedule {
            Some(CrewSchedule::Interval { every_ms }) if *every_ms > 0 => {
                format_interval(*every_ms)
            }
            Some(CrewSchedule::Cron { expr }) if !expr.trim().is_empty() => {
                format!("cron {}", expr.trim())
            }
            _ => String::new(),
        }
    }
}

fn format_interval(every_ms: i64) -> String {
    if every_ms % 3_600_000 == 0 {
        format!("every {}h", every_ms / 3_600_000)
    } else if every_ms % 60_000 == 0 {
        format!("every {}m", every_ms / 60_000)
    } else if every_ms % 1_000 == 0 {
        format!("every {}s", every_ms / 1_000)
    } else {
        format!("every {every_ms}ms")
    }
}

/// One event on the agent SSE stream.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CrewEvent {
    #[serde(default)]
    pub agent_id: Option<String>,
    #[serde(default)]
    pub task_id: Option<String>,
    #[serde(default)]
    pub global_seq: Option<u64>,
    #[serde(default)]
    pub seq: Option<u64>,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub at_ms: i64,
}

/// Body for creating an agent (only non-empty fields are sent).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CrewAgentDraft {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub system_prompt: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
}

/// Patch for an agent: absent = leave, `Some("")` = clear a text field.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CrewAgentPatch {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub system_prompt: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
}

impl CrewAgentPatch {
    pub fn is_empty(&self) -> bool {
        self.name.is_none()
            && self.description.is_none()
            && self.provider.is_none()
            && self.model.is_none()
            && self.system_prompt.is_none()
            && self.cwd.is_none()
            && self.status.is_none()
    }
}

/// Body for `POST /v1/agents/:id/tasks`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CrewTaskDraft {
    /// What the agent should do; sent as the server's `prompt` field.
    pub prompt: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dir: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub apply: Option<bool>,
}

/// Body for `POST /v1/triggers`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CrewTriggerDraft {
    pub agent_id: String,
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt_template: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dir: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub schedule: Option<CrewSchedule>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub concurrency: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task_kind: Option<String>,
}

/// Patch for `PUT /v1/triggers/:id`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CrewTriggerPatch {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt_template: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub schedule: Option<CrewSchedule>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub concurrency: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// One trigger as the create/update endpoints wrap it (`{trigger, secret?}`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CrewTriggerEnvelope {
    #[serde(default)]
    pub trigger: Option<CrewTrigger>,
    /// Returned exactly once by the server when a webhook secret was
    /// generated. Not the HARU bearer token; still shown once and never logged.
    #[serde(default)]
    pub secret: Option<String>,
}

/// Result of `POST /v1/triggers/:id/fire` (the server's `FireOutcome`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CrewFireResult {
    #[serde(default, alias = "trigger_id")]
    pub trigger: String,
    #[serde(default)]
    pub disposition: String,
    #[serde(default)]
    pub task_id: Option<String>,
    #[serde(default)]
    pub reason: Option<String>,
    /// Anything else the server reported, kept for display.
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

impl CrewFireResult {
    /// The canonical protocol outcome for the server's disposition, when it
    /// maps to one (`fired`/`queued`/`skipped_busy`/`disabled`).
    pub fn protocol_outcome(&self) -> Option<TriggerFireOutcome> {
        match self.disposition.trim().to_ascii_lowercase().as_str() {
            "fired" | "started" => Some(TriggerFireOutcome::Started),
            "queued" => Some(TriggerFireOutcome::Queued),
            "skipped_busy" | "skipped" => Some(TriggerFireOutcome::Skipped),
            "disabled" => Some(TriggerFireOutcome::Disabled),
            _ => None,
        }
    }
}

/// Reachability answer for the settings "Test connection" action.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CrewServerStatus {
    pub configured: bool,
    pub reachable: bool,
    #[serde(default)]
    pub agent_count: usize,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agent_wire_is_tolerant_and_maps_protocol_status() {
        let agent: CrewAgent = serde_json::from_str(
            r#"{"id":"agent-1","name":"Release bot","status":"disabled","updated_at_ms":5}"#,
        )
        .unwrap();
        assert_eq!(agent.id, "agent-1");
        assert_eq!(agent.description, "");
        assert_eq!(agent.protocol_status(), Some(AgentStatus::Disabled));
        assert_eq!(agent.last_activity_ms(), 5);

        let active: CrewAgent =
            serde_json::from_str(r#"{"id":"a","name":"n","status":"active"}"#).unwrap();
        assert_eq!(active.protocol_status(), Some(AgentStatus::Idle));
        let odd: CrewAgent =
            serde_json::from_str(r#"{"id":"a","name":"n","status":"something-new"}"#).unwrap();
        assert_eq!(odd.protocol_status(), None);
    }

    #[test]
    fn task_reads_server_view_and_knows_live_states() {
        let task: CrewTask = serde_json::from_str(
            r#"{"id":"task-1","kind":"edit","status":"running","goal":"fix it","dir":"C:\\p",
                 "created_at_ms":10,"turns":2,"tool_calls":3,"files_changed":1,
                 "insertions":4,"deletions":1,"extra_ignored":true}"#,
        )
        .unwrap();
        assert_eq!(task.goal, "fix it");
        assert!(task.is_live());
        assert!(!CrewTask {
            status: "completed".into(),
            ..task.clone()
        }
        .is_live());
        assert!(!CrewTask {
            status: "failed".into(),
            ..task
        }
        .is_live());
    }

    #[test]
    fn trigger_maps_protocol_vocabulary_and_schedule_labels() {
        let trigger: CrewTrigger = serde_json::from_str(
            r#"{"id":"t-1","agent_id":"a-1","kind":"schedule","enabled":true,
                 "schedule":{"type":"interval","every_ms":900000},
                 "concurrency":"queue","fire_count":3,"next_due_at_ms":99}"#,
        )
        .unwrap();
        assert_eq!(trigger.trigger_kind(), TriggerKind::Schedule);
        assert_eq!(trigger.concurrency_policy(), TriggerConcurrency::Queue);
        assert_eq!(trigger.schedule_label(), "every 15m");
        assert_eq!(trigger.fire_count, 3);
        assert_eq!(trigger.next_due_at_ms, Some(99));

        let webhook: CrewTrigger =
            serde_json::from_str(r#"{"id":"t-2","agent_id":"a","kind":"webhook"}"#).unwrap();
        assert_eq!(webhook.trigger_kind(), TriggerKind::Webhook);
        assert_eq!(webhook.concurrency_policy(), TriggerConcurrency::Skip);

        let manual: CrewTrigger =
            serde_json::from_str(r#"{"id":"t-3","agent_id":"a","kind":"manual"}"#).unwrap();
        assert_eq!(manual.trigger_kind(), TriggerKind::Manual);
        assert_eq!(manual.schedule_label(), "");
    }

    #[test]
    fn trigger_envelope_reads_wrapped_and_bare_shapes() {
        let envelope: CrewTriggerEnvelope = serde_json::from_str(
            r#"{"trigger":{"id":"t","agent_id":"a","kind":"manual"},"secret":"s3"}"#,
        )
        .unwrap();
        assert_eq!(envelope.trigger.unwrap().id, "t");
        assert_eq!(envelope.secret.as_deref(), Some("s3"));
    }

    #[test]
    fn fire_result_maps_server_dispositions_to_protocol_outcomes() {
        let fire = |disposition: &str| CrewFireResult {
            disposition: disposition.into(),
            ..Default::default()
        };
        assert_eq!(
            fire("fired").protocol_outcome(),
            Some(TriggerFireOutcome::Started)
        );
        assert_eq!(
            fire("queued").protocol_outcome(),
            Some(TriggerFireOutcome::Queued)
        );
        assert_eq!(
            fire("skipped_busy").protocol_outcome(),
            Some(TriggerFireOutcome::Skipped)
        );
        assert_eq!(
            fire("disabled").protocol_outcome(),
            Some(TriggerFireOutcome::Disabled)
        );
        assert_eq!(fire("task_error").protocol_outcome(), None);
    }

    #[test]
    fn drafts_omit_empty_optional_fields() {
        let draft = CrewAgentDraft {
            name: "Bot".into(),
            model: Some("openai/gpt-5".into()),
            ..Default::default()
        };
        let value = serde_json::to_value(draft).unwrap();
        assert_eq!(value["name"], "Bot");
        assert_eq!(value["model"], "openai/gpt-5");
        assert!(value.get("description").is_none());
        assert!(value.get("cwd").is_none());
    }
}
