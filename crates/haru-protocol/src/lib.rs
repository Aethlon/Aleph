//! Canonical ARK protocol types shared by the desktop app, the headless server
//! and the CLI.
//!
//! This crate is deliberately dependency-light (`serde` + `serde_json` only) and
//! free of Tauri, SQLite, providers and frontend state. It owns:
//!
//! * the canonical opaque IDs ([`ProjectId`], [`ThreadId`], [`SessionId`],
//!   [`RunId`], [`TurnId`], [`OperationId`], [`MailboxId`], [`CheckpointId`],
//!   [`AgentId`], [`TriggerId`]),
//! * the terminal-aware run lifecycle ([`RunStatus`], [`VantaOutcome`]),
//! * the headless-daemon agent/trigger contract ([`agents::AgentProfile`],
//!   [`agents::AgentSummary`], [`triggers::TriggerDefinition`],
//!   [`triggers::TriggerFireRequest`]/[`triggers::TriggerFireResult`]) — webhook
//!   secrets appear only as a hash/store reference, never raw,
//! * the typed event envelope ([`EventEnvelope`], [`EventScope`]) and the
//!   versioned ARK event namespace registry, including the `agent.*` daemon
//!   lifecycle and `trigger.*` payloads that carry explicit
//!   project/agent/trigger scope,
//! * the shared [`PermissionDecision`],
//! * the deterministic TypeScript emitter ([`contracts::typescript`]) used to
//!   generate `apps/desktop/src/packages/contracts/generated/index.ts`.
//!
//! Existing backend types are not duplicated: this crate introduces the
//! canonical definitions and later slices re-export or replace the legacy
//! copies (for example `apps/desktop/src-tauri/src/agent/permission_store.rs`).

pub mod agents;
pub mod contracts;
pub mod events;
pub mod ids;
pub mod permission;
pub mod status;
pub mod triggers;

pub use agents::{AgentProfile, AgentStatus, AgentSummary};
pub use contracts::typescript;
pub use events::{
    all_event_kinds, ns, AgentRegisteredPayload, AgentRetiredPayload, AgentStatusChangedPayload,
    AgentUpdatedPayload, CheckpointPayload, EventEnvelope, EventKind, EventKindError, EventScope,
    MailboxPayload, PermissionPayload, QualityFinding, QualityGatePayload, QualitySeverity,
    RecoveryOutcome, RecoveryPayload, RunLifecyclePayload, ScopeError, TriggerCreatedPayload,
    TriggerDisabledPayload, TriggerFiredPayload, TriggerSkippedPayload, TriggerUpdatedPayload,
    TurnLifecyclePayload, CONTRACT_VERSION, EVENT_REGISTRY_VERSION,
};
pub use ids::{
    AgentId, CheckpointId, IdError, MailboxId, OperationId, ProjectId, RunId, SessionId, ThreadId,
    TriggerId, TurnId, MAX_ID_LEN,
};
pub use permission::PermissionDecision;
pub use status::{RunStatus, VantaOutcome};
pub use triggers::{
    TriggerConcurrency, TriggerDefinition, TriggerDefinitionError, TriggerFireOutcome,
    TriggerFireRequest, TriggerFireResult, TriggerKind, TriggerSummary,
};
