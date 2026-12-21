//! Typed runtime events and the versioned event namespace registry.
//!
//! The envelope is the wire shape every ARK event shares. The scope is explicit
//! because an execution event must identify its project, thread and run or
//! session - otherwise the UI cannot attribute it and recovery cannot replay it.
//!
//! Namespaces (`ark.*`, `core.*`, ...) are registered here with a versioned
//! contract. Existing `session.*` / `agent-stream:*` names in
//! `apps/desktop/src-tauri/src/events.rs` stay where they are; this registry is the ARK layer
//! they normalize into, not a second copy of them.

use std::fmt;

use serde::{de, Deserialize, Deserializer, Serialize, Serializer};

use crate::agents::AgentStatus;
use crate::ids::{AgentId, ProjectId, RunId, SessionId, ThreadId, TriggerId, TurnId};
use crate::permission::PermissionDecision;
use crate::status::RunStatus;
use crate::triggers::{TriggerConcurrency, TriggerFireOutcome, TriggerKind};

/// Version of the shared protocol contract (IDs, envelope, registry).
pub const CONTRACT_VERSION: &str = "ark.protocol.v1";

/// Monotonic version of the event namespace registry below.
///
/// Version 2 adds the headless-daemon `agent.registered` / `agent.updated` /
/// `agent.status_changed` kinds and the `trigger` namespace.
pub const EVENT_REGISTRY_VERSION: u32 = 2;

/// The registered ARK event namespaces.
pub mod ns {
    pub const ARK: &str = "ark";
    pub const CORE: &str = "core";
    pub const SKILL: &str = "skill";
    pub const CODEMODE: &str = "codemode";
    pub const TOOL: &str = "tool";
    pub const AGENT: &str = "agent";
    pub const MAILBOX: &str = "mailbox";
    pub const CONTEXT: &str = "context";
    pub const VANTA: &str = "vanta";
    pub const MEMORY: &str = "memory";
    pub const QUALITY: &str = "quality";
    pub const CHECKPOINT: &str = "checkpoint";
    pub const GATEWAY: &str = "gateway";
    pub const RECOVERY: &str = "recovery";
    pub const TRIGGER: &str = "trigger";

    pub const ALL: &[&str] = &[
        ARK, CORE, SKILL, CODEMODE, TOOL, AGENT, MAILBOX, CONTEXT, VANTA, MEMORY, QUALITY,
        CHECKPOINT, GATEWAY, RECOVERY, TRIGGER,
    ];
}

macro_rules! event_kinds {
    ($( $konst:ident = $name:literal, )*) => {
        $( pub const $konst: &str = $name; )*
        pub const ALL: &[&str] = &[$($name),*];
    };
}

/// Event kind constants, grouped by namespace. Every name is registered in its
/// namespace's `ALL`, and [`all`] flattens the registry for generation/tests.
pub mod kinds {
    pub mod ark {
        event_kinds! {
            RUN_QUEUED = "ark.run.queued",
            RUN_STARTED = "ark.run.started",
            RUN_SUSPENDED = "ark.run.suspended",
            RUN_RESUMED = "ark.run.resumed",
            RUN_RECOVERING = "ark.run.recovering",
            RUN_VERIFYING = "ark.run.verifying",
            RUN_COMPLETED = "ark.run.completed",
            RUN_CANCELLING = "ark.run.cancelling",
            RUN_ABORTED = "ark.run.aborted",
            RUN_FAILED = "ark.run.failed",
            RUN_EXHAUSTED = "ark.run.exhausted",
            TURN_STARTED = "ark.turn.started",
            TURN_COMPLETED = "ark.turn.completed",
            TURN_FAILED = "ark.turn.failed",
        }
    }

    pub mod core {
        event_kinds! {
            RUNTIME_STARTED = "core.runtime.started",
            RUNTIME_STOPPED = "core.runtime.stopped",
            SESSION_OPENED = "core.session.opened",
            SESSION_CLOSED = "core.session.closed",
        }
    }

    pub mod skill {
        event_kinds! {
            DISCOVERED = "skill.discovered",
            ACTIVATED = "skill.activated",
            DEACTIVATED = "skill.deactivated",
        }
    }

    pub mod codemode {
        event_kinds! {
            SCRIPT_STARTED = "codemode.script.started",
            SCRIPT_COMPLETED = "codemode.script.completed",
            SCRIPT_FAILED = "codemode.script.failed",
        }
    }

    pub mod tool {
        event_kinds! {
            CALL_STARTED = "tool.call.started",
            CALL_COMPLETED = "tool.call.completed",
            CALL_FAILED = "tool.call.failed",
            PERMISSION_DECIDED = "tool.permission.decided",
        }
    }

    pub mod agent {
        event_kinds! {
            SPAWNED = "agent.spawned",
            READY = "agent.ready",
            SUSPENDED = "agent.suspended",
            RESUMED = "agent.resumed",
            RETIRED = "agent.retired",
            REGISTERED = "agent.registered",
            UPDATED = "agent.updated",
            STATUS_CHANGED = "agent.status_changed",
        }
    }

    pub mod mailbox {
        event_kinds! {
            ENQUEUED = "mailbox.enqueued",
            DELIVERED = "mailbox.delivered",
            ACKNOWLEDGED = "mailbox.acknowledged",
            DEAD_LETTERED = "mailbox.dead_lettered",
        }
    }

    pub mod context {
        event_kinds! {
            COMPILED = "context.compiled",
            COMPACTED = "context.compacted",
            SNAPSHOT = "context.snapshot",
            TRUNCATED = "context.truncated",
        }
    }

    pub mod vanta {
        event_kinds! {
            CONTEXT_RETRIEVED = "vanta.context.retrieved",
            MEMORY_UPDATED = "vanta.memory.updated",
        }
    }

    pub mod memory {
        event_kinds! {
            STORED = "memory.stored",
            RECALLED = "memory.recalled",
            RETRACTED = "memory.retracted",
        }
    }

    pub mod quality {
        event_kinds! {
            GATE_STARTED = "quality.gate.started",
            GATE_COMPLETED = "quality.gate.completed",
            FINDING_REPORTED = "quality.finding.reported",
        }
    }

    pub mod checkpoint {
        event_kinds! {
            CREATED = "checkpoint.created",
            RESTORED = "checkpoint.restored",
            PRUNED = "checkpoint.pruned",
        }
    }

    pub mod gateway {
        event_kinds! {
            REQUEST_STARTED = "gateway.request.started",
            REQUEST_COMPLETED = "gateway.request.completed",
            REQUEST_FAILED = "gateway.request.failed",
            REQUEST_RETRIED = "gateway.request.retried",
        }
    }

    pub mod recovery {
        event_kinds! {
            DETECTED = "recovery.detected",
            OPERATION_RECONCILED = "recovery.operation.reconciled",
            RESUMED = "recovery.resumed",
            ABANDONED = "recovery.abandoned",
            FAILED = "recovery.failed",
        }
    }

    pub mod trigger {
        event_kinds! {
            CREATED = "trigger.created",
            UPDATED = "trigger.updated",
            FIRED = "trigger.fired",
            SKIPPED = "trigger.skipped",
            DISABLED = "trigger.disabled",
        }
    }

    /// Every registered event kind, namespace by namespace.
    pub fn all() -> Vec<&'static str> {
        [
            ark::ALL,
            core::ALL,
            skill::ALL,
            codemode::ALL,
            tool::ALL,
            agent::ALL,
            mailbox::ALL,
            context::ALL,
            vanta::ALL,
            memory::ALL,
            quality::ALL,
            checkpoint::ALL,
            gateway::ALL,
            recovery::ALL,
            trigger::ALL,
        ]
        .concat()
    }
}

/// Every registered event kind.
pub fn all_event_kinds() -> Vec<&'static str> {
    kinds::all()
}

/// Why an [`EventKind`] string was rejected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EventKindError {
    Empty,
    MissingNamespace,
    ControlCharacter { index: usize },
}

impl fmt::Display for EventKindError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EventKindError::Empty => write!(f, "event kind must not be empty"),
            EventKindError::MissingNamespace => {
                write!(
                    f,
                    "event kind must be a dotted name such as `ark.run.started`"
                )
            }
            EventKindError::ControlCharacter { index } => {
                write!(f, "event kind contains a control character at byte {index}")
            }
        }
    }
}

impl std::error::Error for EventKindError {}

/// A validated dotted event name.
///
/// Deliberately not a closed enum: unknown kinds must deserialize for forward
/// compatibility. [`EventKind::is_registered`] tells the current contract's
/// opinion, and [`EventKind::namespace`] is always available.
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct EventKind(String);

impl EventKind {
    pub fn new(value: impl Into<String>) -> Result<Self, EventKindError> {
        let value = value.into();
        if value.is_empty() {
            return Err(EventKindError::Empty);
        }
        if let Some((index, _)) = value.char_indices().find(|(_, c)| c.is_control()) {
            return Err(EventKindError::ControlCharacter { index });
        }
        if !value.contains('.') {
            return Err(EventKindError::MissingNamespace);
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The first dotted segment (`ark` in `ark.run.started`).
    pub fn namespace(&self) -> &str {
        self.0.split('.').next().unwrap_or("")
    }

    /// Whether this kind is in the current registry.
    pub fn is_registered(&self) -> bool {
        kinds::all().iter().any(|kind| *kind == self.0)
    }
}

impl fmt::Debug for EventKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("EventKind").field(&self.0).finish()
    }
}

impl fmt::Display for EventKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl AsRef<str> for EventKind {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl Serialize for EventKind {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for EventKind {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Self::new(raw).map_err(de::Error::custom)
    }
}

/// Why an [`EventScope`] or [`EventEnvelope`] is invalid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScopeError {
    /// The event names neither a run nor a session.
    MissingExecutionIdentity,
    /// `agent` was set to an empty string.
    EmptyAgent,
}

impl fmt::Display for ScopeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ScopeError::MissingExecutionIdentity => {
                write!(f, "event scope must identify a run or a session")
            }
            ScopeError::EmptyAgent => write!(f, "event scope agent must not be empty"),
        }
    }
}

impl std::error::Error for ScopeError {}

/// Why an [`EventEnvelope`] could not be constructed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EnvelopeError {
    EmptyEventId,
    Scope(ScopeError),
}

impl fmt::Display for EnvelopeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EnvelopeError::EmptyEventId => write!(f, "event_id must not be empty"),
            EnvelopeError::Scope(err) => err.fmt(f),
        }
    }
}

impl std::error::Error for EnvelopeError {}

impl From<ScopeError> for EnvelopeError {
    fn from(value: ScopeError) -> Self {
        EnvelopeError::Scope(value)
    }
}

/// Where an event happened.
///
/// `project` and `thread` are always present; `session`, `run` and `agent` are
/// filled in when the event belongs to one. At least one of `session` or `run`
/// must be present for an execution event ([`EventScope::validate`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventScope {
    pub project: ProjectId,
    pub thread: ThreadId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<SessionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<RunId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
}

impl EventScope {
    pub fn new(project: ProjectId, thread: ThreadId) -> Self {
        Self {
            project,
            thread,
            session: None,
            run: None,
            agent: None,
        }
    }

    pub fn for_session(project: ProjectId, thread: ThreadId, session: SessionId) -> Self {
        Self::new(project, thread).with_session(session)
    }

    pub fn for_run(project: ProjectId, thread: ThreadId, run: RunId) -> Self {
        Self::new(project, thread).with_run(run)
    }

    pub fn with_session(mut self, session: SessionId) -> Self {
        self.session = Some(session);
        self
    }

    pub fn with_run(mut self, run: RunId) -> Self {
        self.run = Some(run);
        self
    }

    pub fn with_agent(mut self, agent: impl Into<String>) -> Self {
        self.agent = Some(agent.into());
        self
    }

    /// Enforce the ARK rule that an execution event identifies a run or session.
    pub fn validate(&self) -> Result<(), ScopeError> {
        if self.session.is_none() && self.run.is_none() {
            return Err(ScopeError::MissingExecutionIdentity);
        }
        if self.agent.as_deref() == Some("") {
            return Err(ScopeError::EmptyAgent);
        }
        Ok(())
    }
}

/// One typed runtime event.
///
/// `seq` is monotonic per scope, `ts_ms` is Unix milliseconds, and `payload` is
/// typed by the producer (the default `serde_json::Value` is the untyped wire
/// form). `event_id` is opaque and unique; it is minted by the event store.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EventEnvelope<P = serde_json::Value> {
    pub event_id: String,
    pub seq: u64,
    pub ts_ms: u64,
    pub scope: EventScope,
    pub kind: EventKind,
    pub payload: P,
}

impl<P> EventEnvelope<P> {
    pub fn new(
        event_id: impl Into<String>,
        seq: u64,
        ts_ms: u64,
        scope: EventScope,
        kind: EventKind,
        payload: P,
    ) -> Result<Self, EnvelopeError> {
        let event_id = event_id.into();
        if event_id.is_empty() {
            return Err(EnvelopeError::EmptyEventId);
        }
        scope.validate()?;
        Ok(Self {
            event_id,
            seq,
            ts_ms,
            scope,
            kind,
            payload,
        })
    }

    /// Re-check the invariants after deserialization (serde does not call
    /// [`EventEnvelope::new`]).
    pub fn validate(&self) -> Result<(), EnvelopeError> {
        if self.event_id.is_empty() {
            return Err(EnvelopeError::EmptyEventId);
        }
        self.scope.validate()?;
        Ok(())
    }

    pub fn map_payload<Q>(self, f: impl FnOnce(P) -> Q) -> EventEnvelope<Q> {
        EventEnvelope {
            event_id: self.event_id,
            seq: self.seq,
            ts_ms: self.ts_ms,
            scope: self.scope,
            kind: self.kind,
            payload: f(self.payload),
        }
    }
}

/// Lifecycle transition of a run (`ark.run.*`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunLifecyclePayload {
    pub run: RunId,
    pub status: RunStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous: Option<RunStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Lifecycle transition of one turn inside a run (`ark.turn.*`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnLifecyclePayload {
    pub run: RunId,
    pub turn: TurnId,
    pub status: RunStatus,
}

/// A checkpoint was created, restored or pruned (`checkpoint.*`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckpointPayload {
    pub checkpoint: crate::ids::CheckpointId,
    pub run: RunId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

/// How a recovered operation settled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecoveryOutcome {
    Reconciled,
    Retried,
    Abandoned,
    Failed,
}

impl RecoveryOutcome {
    pub const ALL: &'static [RecoveryOutcome] = &[
        RecoveryOutcome::Reconciled,
        RecoveryOutcome::Retried,
        RecoveryOutcome::Abandoned,
        RecoveryOutcome::Failed,
    ];
}

/// Recovery reconciled one operation intent (`recovery.*`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryPayload {
    pub run: RunId,
    pub operation: crate::ids::OperationId,
    pub outcome: RecoveryOutcome,
    pub attempt: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// Severity of one quality finding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QualitySeverity {
    Info,
    Warning,
    Error,
}

impl QualitySeverity {
    pub const ALL: &'static [QualitySeverity] = &[
        QualitySeverity::Info,
        QualitySeverity::Warning,
        QualitySeverity::Error,
    ];
}

/// One finding reported by the Quality Gate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QualityFinding {
    pub rule: String,
    pub severity: QualitySeverity,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    pub message: String,
}

/// Result of one Quality Gate pass (`quality.gate.completed`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QualityGatePayload {
    pub run: RunId,
    pub gate: String,
    pub passed: bool,
    pub findings: Vec<QualityFinding>,
}

/// Mailbox depth changed (`mailbox.*`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MailboxPayload {
    pub mailbox: crate::ids::MailboxId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<RunId>,
    pub depth: u32,
}

/// A permission decision was made for a tool call (`tool.permission.decided`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PermissionPayload {
    pub run: RunId,
    pub operation: crate::ids::OperationId,
    pub tool: String,
    pub decision: PermissionDecision,
}

/// A daemon agent was registered in a project (`agent.registered`).
///
/// The payload carries its own explicit scope (`project`, `agent`) because a
/// registration has no run/session yet; consumers must not infer scope from
/// the envelope alone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentRegisteredPayload {
    pub project: ProjectId,
    pub agent: AgentId,
    pub name: String,
    pub status: AgentStatus,
}

/// A registered daemon agent's profile changed (`agent.updated`).
///
/// `status` is the agent's status after the update; `name`, when present, is
/// the new display name. Full profile state is read back via
/// [`crate::agents::AgentSummary`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentUpdatedPayload {
    pub project: ProjectId,
    pub agent: AgentId,
    pub status: AgentStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// A daemon agent was retired (`agent.retired`): terminal, `status` is
/// [`AgentStatus::Retired`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentRetiredPayload {
    pub project: ProjectId,
    pub agent: AgentId,
    pub status: AgentStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// A daemon agent's status changed (`agent.status_changed`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentStatusChangedPayload {
    pub project: ProjectId,
    pub agent: AgentId,
    pub status: AgentStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous: Option<AgentStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// A trigger binding was created (`trigger.created`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TriggerCreatedPayload {
    pub project: ProjectId,
    pub agent: AgentId,
    pub trigger: TriggerId,
    pub kind: TriggerKind,
    pub name: String,
    pub enabled: bool,
}

/// A trigger binding changed (`trigger.updated`). `name`/`enabled`, when
/// present, are the post-update values.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TriggerUpdatedPayload {
    pub project: ProjectId,
    pub agent: AgentId,
    pub trigger: TriggerId,
    pub kind: TriggerKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
}

/// A trigger fired (`trigger.fired`).
///
/// `outcome` mirrors [`crate::triggers::TriggerFireResult`]: `started` and
/// `queued` are accepted fires (`run` present exactly for `started` — a
/// queued fire announces its run with a later `trigger.fired`), while
/// `skipped`/`disabled` outcomes are refused fires that also have their own
/// dedicated kinds below.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TriggerFiredPayload {
    pub project: ProjectId,
    pub agent: AgentId,
    pub trigger: TriggerId,
    pub kind: TriggerKind,
    pub outcome: TriggerFireOutcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<RunId>,
}

/// A fire was refused because a run was already in flight under `skip`
/// concurrency (`trigger.skipped`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TriggerSkippedPayload {
    pub project: ProjectId,
    pub agent: AgentId,
    pub trigger: TriggerId,
    pub kind: TriggerKind,
    pub concurrency: TriggerConcurrency,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// A trigger was disabled (`trigger.disabled`): it is kept, but its fires are
/// refused with outcome `disabled` until it is re-enabled.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TriggerDisabledPayload {
    pub project: ProjectId,
    pub agent: AgentId,
    pub trigger: TriggerId,
    pub kind: TriggerKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scope() -> EventScope {
        EventScope::for_run(
            ProjectId::new("proj").unwrap(),
            ThreadId::new("thread").unwrap(),
            RunId::new("run").unwrap(),
        )
    }

    #[test]
    fn contract_and_registry_are_versioned() {
        assert_eq!(CONTRACT_VERSION, "ark.protocol.v1");
        assert_eq!(EVENT_REGISTRY_VERSION, 2);
    }

    #[test]
    fn every_namespace_has_registered_kinds_and_kinds_are_unique() {
        let all = all_event_kinds();
        for namespace in ns::ALL {
            assert!(
                all.iter()
                    .any(|kind| kind.starts_with(&format!("{namespace}."))),
                "namespace {namespace} has no registered kinds"
            );
        }
        let mut unique = all.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), all.len(), "duplicate event kind registered");
        for kind in all {
            let kind = EventKind::new(kind).expect("registered kinds are valid");
            assert!(kind.is_registered());
            assert!(ns::ALL.contains(&kind.namespace()));
        }
    }

    #[test]
    fn event_kind_validation_is_shape_only_for_forward_compatibility() {
        assert!(matches!(EventKind::new(""), Err(EventKindError::Empty)));
        assert!(matches!(
            EventKind::new("started"),
            Err(EventKindError::MissingNamespace)
        ));
        let future = EventKind::new("future.thing.happened").unwrap();
        assert_eq!(future.namespace(), "future");
        assert!(!future.is_registered());
    }

    #[test]
    fn scope_requires_a_run_or_session() {
        let bare = EventScope::new(
            ProjectId::new("proj").unwrap(),
            ThreadId::new("thread").unwrap(),
        );
        assert_eq!(bare.validate(), Err(ScopeError::MissingExecutionIdentity));
        assert!(scope().validate().is_ok());
        assert!(EventScope::for_session(
            ProjectId::new("proj").unwrap(),
            ThreadId::new("thread").unwrap(),
            SessionId::new("session").unwrap(),
        )
        .validate()
        .is_ok());
    }

    #[test]
    fn envelope_round_trips_with_a_typed_payload() {
        let payload = RunLifecyclePayload {
            run: RunId::new("run").unwrap(),
            status: RunStatus::Suspended,
            previous: Some(RunStatus::Running),
            reason: Some("worker lease released".into()),
        };
        let envelope = EventEnvelope::new(
            "evt-1",
            7,
            1_700_000_000_000,
            scope(),
            EventKind::new(kinds::ark::RUN_SUSPENDED).unwrap(),
            payload.clone(),
        )
        .unwrap();

        let json = serde_json::to_string(&envelope).unwrap();
        let back: EventEnvelope<RunLifecyclePayload> = serde_json::from_str(&json).unwrap();
        assert_eq!(back, envelope);
        assert_eq!(back.payload, payload);
        assert!(back.validate().is_ok());
    }

    #[test]
    fn envelope_scope_serializes_absent_fields_away() {
        let envelope = EventEnvelope::new(
            "evt-1",
            1,
            1,
            scope(),
            EventKind::new(kinds::ark::RUN_STARTED).unwrap(),
            serde_json::json!({}),
        )
        .unwrap();
        let json = serde_json::to_value(&envelope).unwrap();
        let scope = json.get("scope").unwrap();
        assert!(scope.get("run").is_some());
        assert!(scope.get("session").is_none());
        assert!(scope.get("agent").is_none());
    }

    #[test]
    fn envelope_rejects_empty_event_id() {
        let err = EventEnvelope::new(
            "",
            1,
            1,
            scope(),
            EventKind::new(kinds::ark::RUN_STARTED).unwrap(),
            (),
        )
        .unwrap_err();
        assert_eq!(err, EnvelopeError::EmptyEventId);
    }

    #[test]
    fn recovery_and_quality_payloads_round_trip() {
        let recovery = RecoveryPayload {
            run: RunId::new("run").unwrap(),
            operation: crate::ids::OperationId::new("op").unwrap(),
            outcome: RecoveryOutcome::Reconciled,
            attempt: 2,
            detail: None,
        };
        let json = serde_json::to_string(&recovery).unwrap();
        assert_eq!(
            serde_json::from_str::<RecoveryPayload>(&json).unwrap(),
            recovery
        );

        let gate = QualityGatePayload {
            run: RunId::new("run").unwrap(),
            gate: "ark-boundaries".into(),
            passed: false,
            findings: vec![QualityFinding {
                rule: "forbidden-dependency".into(),
                severity: QualitySeverity::Error,
                file: Some("backend/src/agent/run_loop.rs".into()),
                line: Some(42),
                message: "agent must not depend on desktop".into(),
            }],
        };
        let json = serde_json::to_string(&gate).unwrap();
        assert_eq!(
            serde_json::from_str::<QualityGatePayload>(&json).unwrap(),
            gate
        );
    }

    #[test]
    fn daemon_agent_and_trigger_kinds_are_registered() {
        for kind in [
            "agent.registered",
            "agent.updated",
            "agent.retired",
            "agent.status_changed",
            "trigger.created",
            "trigger.updated",
            "trigger.fired",
            "trigger.skipped",
            "trigger.disabled",
        ] {
            let kind = EventKind::new(kind).unwrap();
            assert!(kind.is_registered(), "{kind} must be registered");
        }
        assert!(ns::ALL.contains(&ns::TRIGGER));
        assert_eq!(kinds::agent::REGISTERED, "agent.registered");
        assert_eq!(kinds::agent::UPDATED, "agent.updated");
        assert_eq!(kinds::agent::STATUS_CHANGED, "agent.status_changed");
        assert_eq!(kinds::trigger::CREATED, "trigger.created");
        assert_eq!(kinds::trigger::UPDATED, "trigger.updated");
        assert_eq!(kinds::trigger::FIRED, "trigger.fired");
        assert_eq!(kinds::trigger::SKIPPED, "trigger.skipped");
        assert_eq!(kinds::trigger::DISABLED, "trigger.disabled");
    }

    #[test]
    fn daemon_payloads_round_trip_with_explicit_scope() {
        let project = ProjectId::new("proj").unwrap();
        let agent = AgentId::new("agent-1").unwrap();
        let trigger = TriggerId::new("trig-1").unwrap();

        let registered = AgentRegisteredPayload {
            project: project.clone(),
            agent: agent.clone(),
            name: "Release bot".into(),
            status: AgentStatus::Registered,
        };
        let json = serde_json::to_string(&registered).unwrap();
        assert_eq!(
            serde_json::from_str::<AgentRegisteredPayload>(&json).unwrap(),
            registered
        );
        let value = serde_json::to_value(&registered).unwrap();
        assert_eq!(value["project"], "proj");
        assert_eq!(value["agent"], "agent-1");
        assert_eq!(value["status"], "registered");

        let updated = AgentUpdatedPayload {
            project: project.clone(),
            agent: agent.clone(),
            status: AgentStatus::Idle,
            name: Some("Weekend bot".into()),
        };
        let json = serde_json::to_string(&updated).unwrap();
        assert_eq!(
            serde_json::from_str::<AgentUpdatedPayload>(&json).unwrap(),
            updated
        );

        let retired = AgentRetiredPayload {
            project: project.clone(),
            agent: agent.clone(),
            status: AgentStatus::Retired,
            reason: Some("replaced by agent-2".into()),
        };
        let json = serde_json::to_string(&retired).unwrap();
        assert_eq!(
            serde_json::from_str::<AgentRetiredPayload>(&json).unwrap(),
            retired
        );

        let changed = AgentStatusChangedPayload {
            project: project.clone(),
            agent: agent.clone(),
            status: AgentStatus::Running,
            previous: Some(AgentStatus::Idle),
            reason: None,
        };
        let json = serde_json::to_string(&changed).unwrap();
        assert_eq!(
            serde_json::from_str::<AgentStatusChangedPayload>(&json).unwrap(),
            changed
        );

        let created = TriggerCreatedPayload {
            project: project.clone(),
            agent: agent.clone(),
            trigger: trigger.clone(),
            kind: TriggerKind::Webhook,
            name: "Release webhook".into(),
            enabled: true,
        };
        let json = serde_json::to_string(&created).unwrap();
        assert_eq!(
            serde_json::from_str::<TriggerCreatedPayload>(&json).unwrap(),
            created
        );

        let updated = TriggerUpdatedPayload {
            project: project.clone(),
            agent: agent.clone(),
            trigger: trigger.clone(),
            kind: TriggerKind::Webhook,
            name: None,
            enabled: Some(false),
        };
        let json = serde_json::to_string(&updated).unwrap();
        assert_eq!(
            serde_json::from_str::<TriggerUpdatedPayload>(&json).unwrap(),
            updated
        );

        let fired = TriggerFiredPayload {
            project: project.clone(),
            agent: agent.clone(),
            trigger: trigger.clone(),
            kind: TriggerKind::Schedule,
            outcome: TriggerFireOutcome::Started,
            run: Some(RunId::new("run-1").unwrap()),
        };
        let json = serde_json::to_string(&fired).unwrap();
        assert_eq!(
            serde_json::from_str::<TriggerFiredPayload>(&json).unwrap(),
            fired
        );
        let value = serde_json::to_value(&fired).unwrap();
        assert_eq!(value["project"], "proj");
        assert_eq!(value["agent"], "agent-1");
        assert_eq!(value["trigger"], "trig-1");
        assert_eq!(value["kind"], "schedule");
        assert_eq!(value["outcome"], "started");
        assert_eq!(value["run"], "run-1");

        let skipped = TriggerSkippedPayload {
            project: project.clone(),
            agent: agent.clone(),
            trigger: trigger.clone(),
            kind: TriggerKind::Webhook,
            concurrency: TriggerConcurrency::Skip,
            reason: Some("agent busy".into()),
        };
        let json = serde_json::to_string(&skipped).unwrap();
        assert_eq!(
            serde_json::from_str::<TriggerSkippedPayload>(&json).unwrap(),
            skipped
        );

        let disabled = TriggerDisabledPayload {
            project,
            agent,
            trigger,
            kind: TriggerKind::Manual,
            reason: None,
        };
        let json = serde_json::to_string(&disabled).unwrap();
        assert_eq!(
            serde_json::from_str::<TriggerDisabledPayload>(&json).unwrap(),
            disabled
        );
    }

    #[test]
    fn trigger_fired_envelope_round_trips() {
        let payload = TriggerFiredPayload {
            project: ProjectId::new("proj").unwrap(),
            agent: AgentId::new("agent-1").unwrap(),
            trigger: TriggerId::new("trig-1").unwrap(),
            kind: TriggerKind::Manual,
            outcome: TriggerFireOutcome::Started,
            run: Some(RunId::new("run").unwrap()),
        };
        let envelope = EventEnvelope::new(
            "evt-2",
            3,
            1_700_000_000_000,
            scope(),
            EventKind::new(kinds::trigger::FIRED).unwrap(),
            payload,
        )
        .unwrap();
        let json = serde_json::to_string(&envelope).unwrap();
        let back: EventEnvelope<TriggerFiredPayload> = serde_json::from_str(&json).unwrap();
        assert_eq!(back, envelope);
        assert!(back.validate().is_ok());
    }
}
