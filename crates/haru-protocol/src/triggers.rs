//! Triggers that fire a registered daemon agent.
//!
//! A *trigger definition* is the durable binding (one agent, one project, one
//! kind); a *trigger summary* is the list-safe read model (fire counters, no
//! prompt text). Firing is request/response: [`TriggerFireRequest`] in,
//! [`TriggerFireResult`] out, with the `trigger.*` events in
//! [`crate::events`] as the durable record.
//!
//! Secrets never appear in any type here. A webhook trigger stores only
//! [`TriggerDefinition::webhook_secret_ref`] — an opaque reference to the
//! stored secret's hash or secret-store entry (for example `sha256:<hex>`);
//! the raw secret used to verify an inbound webhook never crosses this
//! protocol and is never serialized, listed or logged through it.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::ids::{AgentId, ProjectId, RunId, TriggerId};

/// What can fire a trigger.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TriggerKind {
    Webhook,
    Schedule,
    Manual,
}

impl TriggerKind {
    pub const ALL: &'static [TriggerKind] = &[
        TriggerKind::Webhook,
        TriggerKind::Schedule,
        TriggerKind::Manual,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            TriggerKind::Webhook => "webhook",
            TriggerKind::Schedule => "schedule",
            TriggerKind::Manual => "manual",
        }
    }
}

/// What happens when a trigger fires while its agent already has a run in
/// flight.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TriggerConcurrency {
    /// Drop the new fire (`trigger.skipped`); keep the running execution.
    Skip,
    /// Hold the fire until the agent is free, then start it.
    Queue,
}

impl TriggerConcurrency {
    pub const ALL: &'static [TriggerConcurrency] =
        &[TriggerConcurrency::Skip, TriggerConcurrency::Queue];
}

/// How one fire settled, as reported by [`TriggerFireResult::outcome`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TriggerFireOutcome {
    /// A run started immediately; [`TriggerFireResult::run`] carries it.
    Started,
    /// Accepted for later execution under `queue` concurrency; no run yet.
    Queued,
    /// Refused because a run was already in flight under `skip` concurrency.
    Skipped,
    /// Refused because the trigger (or its agent) is disabled.
    Disabled,
}

impl TriggerFireOutcome {
    pub const ALL: &'static [TriggerFireOutcome] = &[
        TriggerFireOutcome::Started,
        TriggerFireOutcome::Queued,
        TriggerFireOutcome::Skipped,
        TriggerFireOutcome::Disabled,
    ];
}

/// Why a [`TriggerDefinition`] is not well-formed for its kind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TriggerDefinitionError {
    /// A `schedule` trigger without a cron expression can never fire.
    MissingScheduleCron,
    /// `schedule_cron` is only meaningful on a `schedule` trigger.
    UnexpectedScheduleCron,
    /// `webhook_secret_ref` is only meaningful on a `webhook` trigger.
    UnexpectedWebhookSecretRef,
    /// A present `webhook_secret_ref` must not be empty.
    EmptyWebhookSecretRef,
}

impl fmt::Display for TriggerDefinitionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TriggerDefinitionError::MissingScheduleCron => {
                write!(f, "a schedule trigger requires schedule_cron")
            }
            TriggerDefinitionError::UnexpectedScheduleCron => {
                write!(f, "schedule_cron is only valid on a schedule trigger")
            }
            TriggerDefinitionError::UnexpectedWebhookSecretRef => {
                write!(f, "webhook_secret_ref is only valid on a webhook trigger")
            }
            TriggerDefinitionError::EmptyWebhookSecretRef => {
                write!(f, "webhook_secret_ref must not be empty when present")
            }
        }
    }
}

impl std::error::Error for TriggerDefinitionError {}

/// The durable binding of one trigger to one agent in one project.
///
/// Kind-specific fields are validated by [`TriggerDefinition::validate`]:
/// `schedule_cron` belongs to `schedule` triggers, `webhook_secret_ref` to
/// `webhook` triggers. `prompt` is the instruction sent to the agent when the
/// trigger fires unless a fire request overrides it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TriggerDefinition {
    pub trigger: TriggerId,
    pub project: ProjectId,
    pub agent: AgentId,
    pub name: String,
    pub kind: TriggerKind,
    pub enabled: bool,
    pub concurrency: TriggerConcurrency,
    /// Opaque reference to the webhook secret's stored hash / secret-store
    /// entry — never the secret itself. Absent on non-webhook triggers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub webhook_secret_ref: Option<String>,
    /// Cron expression for `schedule` triggers; absent otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule_cron: Option<String>,
    /// Default instruction delivered to the agent on each fire.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
}

impl TriggerDefinition {
    /// Enforce kind/field consistency. Serde does not call this, exactly like
    /// [`crate::events::EventScope::validate`]; registration endpoints must.
    pub fn validate(&self) -> Result<(), TriggerDefinitionError> {
        match self.kind {
            TriggerKind::Schedule => match self.schedule_cron.as_deref() {
                Some(cron) if !cron.trim().is_empty() => {}
                _ => return Err(TriggerDefinitionError::MissingScheduleCron),
            },
            _ if self.schedule_cron.is_some() => {
                return Err(TriggerDefinitionError::UnexpectedScheduleCron);
            }
            _ => {}
        }
        match self.webhook_secret_ref.as_deref() {
            Some(_reference) if self.kind != TriggerKind::Webhook => {
                return Err(TriggerDefinitionError::UnexpectedWebhookSecretRef);
            }
            Some(reference) if reference.trim().is_empty() => {
                return Err(TriggerDefinitionError::EmptyWebhookSecretRef);
            }
            _ => {}
        }
        Ok(())
    }
}

/// The list-safe read model for one trigger: routing plus fire counters.
///
/// Carries the webhook secret *reference* (a hash/store reference, safe to
/// display) but never a prompt and never a raw secret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TriggerSummary {
    pub trigger: TriggerId,
    pub project: ProjectId,
    pub agent: AgentId,
    pub name: String,
    pub kind: TriggerKind,
    pub enabled: bool,
    pub concurrency: TriggerConcurrency,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub webhook_secret_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule_cron: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_fired_at_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_fire_at_ms: Option<u64>,
    #[serde(default)]
    pub fire_count: u64,
    #[serde(default)]
    pub skipped_count: u64,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
}

/// One request to fire a trigger now (manual API call, webhook delivery once
/// verified, or a scheduler tick).
///
/// Scope is explicit: the request names the project, agent and trigger it
/// addresses so a misrouted fire is rejected instead of running the wrong
/// agent. `prompt` overrides the definition's prompt for this fire only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TriggerFireRequest {
    pub trigger: TriggerId,
    pub project: ProjectId,
    pub agent: AgentId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    /// Caller-supplied deduplication key (for example a webhook delivery id);
    /// a replayed key must not start a second run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idempotency_key: Option<String>,
    pub requested_at_ms: u64,
}

/// The settled result of one [`TriggerFireRequest`].
///
/// `run` is present exactly when `outcome` is `started`. A `queued` fire gets
/// its run when it is dequeued, announced by a `trigger.fired` event then;
/// `skipped` and `disabled` fires never start a run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TriggerFireResult {
    pub trigger: TriggerId,
    pub project: ProjectId,
    pub agent: AgentId,
    pub outcome: TriggerFireOutcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<RunId>,
    pub fired_at_ms: u64,
    /// Why a fire was queued, skipped or refused, when applicable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl TriggerFireResult {
    /// The run this fire started, if any.
    pub fn started_run(&self) -> Option<RunId> {
        match self.outcome {
            TriggerFireOutcome::Started => self.run.clone(),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn webhook_definition() -> TriggerDefinition {
        TriggerDefinition {
            trigger: TriggerId::new("trig-1").unwrap(),
            project: ProjectId::new("proj-1").unwrap(),
            agent: AgentId::new("agent-1").unwrap(),
            name: "Release webhook".into(),
            kind: TriggerKind::Webhook,
            enabled: true,
            concurrency: TriggerConcurrency::Skip,
            webhook_secret_ref: Some("sha256:9f86d081884c7d659a2feaa0c55ad015".into()),
            schedule_cron: None,
            prompt: Some("Cut a release".into()),
            created_at_ms: 1_700_000_000_000,
            updated_at_ms: 1_700_000_000_000,
        }
    }

    #[test]
    fn kind_concurrency_and_outcome_wire_names_are_snake_case() {
        assert_eq!(
            serde_json::to_string(&TriggerKind::Webhook).unwrap(),
            "\"webhook\""
        );
        assert_eq!(
            serde_json::to_string(&TriggerKind::Schedule).unwrap(),
            "\"schedule\""
        );
        assert_eq!(
            serde_json::from_str::<TriggerKind>("\"manual\"").unwrap(),
            TriggerKind::Manual
        );
        assert_eq!(TriggerKind::Manual.as_str(), "manual");
        assert_eq!(
            serde_json::to_string(&TriggerConcurrency::Queue).unwrap(),
            "\"queue\""
        );
        assert_eq!(
            serde_json::from_str::<TriggerConcurrency>("\"skip\"").unwrap(),
            TriggerConcurrency::Skip
        );
        assert_eq!(
            serde_json::to_string(&TriggerFireOutcome::Disabled).unwrap(),
            "\"disabled\""
        );
        assert_eq!(TriggerKind::ALL.len(), 3);
        assert_eq!(TriggerConcurrency::ALL.len(), 2);
        assert_eq!(TriggerFireOutcome::ALL.len(), 4);
        for kind in TriggerKind::ALL {
            assert_eq!(
                serde_json::from_str::<TriggerKind>(&format!("\"{}\"", kind.as_str())).unwrap(),
                *kind
            );
        }
    }

    #[test]
    fn definition_round_trips_and_carries_only_a_secret_reference() {
        let definition = webhook_definition();
        assert_eq!(definition.validate(), Ok(()));
        let json = serde_json::to_string(&definition).unwrap();
        assert_eq!(
            serde_json::from_str::<TriggerDefinition>(&json).unwrap(),
            definition
        );
        let value = serde_json::to_value(&definition).unwrap();
        assert_eq!(value["trigger"], "trig-1");
        assert_eq!(value["agent"], "agent-1");
        assert_eq!(value["project"], "proj-1");
        assert_eq!(value["kind"], "webhook");
        assert_eq!(value["concurrency"], "skip");
        // The hash reference is on the wire; there is no raw-secret field.
        assert!(value["webhook_secret_ref"]
            .as_str()
            .unwrap()
            .starts_with("sha256:"));
        assert!(value.get("webhook_secret").is_none());
        assert!(value.get("secret").is_none());
    }

    #[test]
    fn definition_validation_enforces_kind_field_consistency() {
        let mut schedule = webhook_definition();
        schedule.kind = TriggerKind::Schedule;
        schedule.webhook_secret_ref = None;
        assert_eq!(
            schedule.validate(),
            Err(TriggerDefinitionError::MissingScheduleCron)
        );
        schedule.schedule_cron = Some("0 9 * * 1".into());
        assert_eq!(schedule.validate(), Ok(()));

        let mut manual = webhook_definition();
        manual.kind = TriggerKind::Manual;
        manual.webhook_secret_ref = None;
        manual.schedule_cron = Some("0 9 * * 1".into());
        assert_eq!(
            manual.validate(),
            Err(TriggerDefinitionError::UnexpectedScheduleCron)
        );

        let mut manual = webhook_definition();
        manual.kind = TriggerKind::Manual;
        assert_eq!(
            manual.validate(),
            Err(TriggerDefinitionError::UnexpectedWebhookSecretRef)
        );

        let mut empty_ref = webhook_definition();
        empty_ref.webhook_secret_ref = Some("   ".into());
        assert_eq!(
            empty_ref.validate(),
            Err(TriggerDefinitionError::EmptyWebhookSecretRef)
        );
    }

    #[test]
    fn summary_round_trips_without_prompt_or_raw_secret() {
        let summary = TriggerSummary {
            trigger: TriggerId::new("trig-2").unwrap(),
            project: ProjectId::new("proj-1").unwrap(),
            agent: AgentId::new("agent-1").unwrap(),
            name: "Weekday digest".into(),
            kind: TriggerKind::Schedule,
            enabled: true,
            concurrency: TriggerConcurrency::Queue,
            webhook_secret_ref: None,
            schedule_cron: Some("0 9 * * 1-5".into()),
            last_fired_at_ms: Some(1_700_000_000_000),
            next_fire_at_ms: Some(1_700_008_640_000),
            fire_count: 42,
            skipped_count: 3,
            created_at_ms: 1_699_000_000_000,
            updated_at_ms: 1_700_000_000_000,
        };
        let json = serde_json::to_string(&summary).unwrap();
        assert_eq!(
            serde_json::from_str::<TriggerSummary>(&json).unwrap(),
            summary
        );
        let value = serde_json::to_value(&summary).unwrap();
        assert!(value.get("prompt").is_none(), "summaries omit prompt text");
        assert!(value.get("webhook_secret").is_none());
        assert_eq!(value["fire_count"], 42);
        assert_eq!(value["skipped_count"], 3);
    }

    #[test]
    fn fire_request_and_result_round_trip() {
        let request = TriggerFireRequest {
            trigger: TriggerId::new("trig-1").unwrap(),
            project: ProjectId::new("proj-1").unwrap(),
            agent: AgentId::new("agent-1").unwrap(),
            prompt: Some("Cut release 1.2".into()),
            idempotency_key: Some("delivery-123".into()),
            requested_at_ms: 1_700_000_000_000,
        };
        let json = serde_json::to_string(&request).unwrap();
        assert_eq!(
            serde_json::from_str::<TriggerFireRequest>(&json).unwrap(),
            request
        );

        let started = TriggerFireResult {
            trigger: TriggerId::new("trig-1").unwrap(),
            project: ProjectId::new("proj-1").unwrap(),
            agent: AgentId::new("agent-1").unwrap(),
            outcome: TriggerFireOutcome::Started,
            run: Some(RunId::new("run-7").unwrap()),
            fired_at_ms: 1_700_000_000_500,
            reason: None,
        };
        let json = serde_json::to_string(&started).unwrap();
        let back: TriggerFireResult = serde_json::from_str(&json).unwrap();
        assert_eq!(back, started);
        assert_eq!(back.started_run(), Some(RunId::new("run-7").unwrap()));

        let skipped = TriggerFireResult {
            outcome: TriggerFireOutcome::Skipped,
            run: None,
            reason: Some("agent busy; concurrency=skip".into()),
            ..started.clone()
        };
        let json = serde_json::to_string(&skipped).unwrap();
        let back: TriggerFireResult = serde_json::from_str(&json).unwrap();
        assert_eq!(back, skipped);
        assert_eq!(back.started_run(), None);
        let value = serde_json::to_value(&back).unwrap();
        assert_eq!(value["outcome"], "skipped");
        assert!(value.get("run").is_none());
    }
}
