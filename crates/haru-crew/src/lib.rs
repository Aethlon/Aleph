//! The Crew API client shared by HARU's desktop app (and any future surface).
//!
//! Crew manages the headless bots a HARU server runs: agent profiles, their
//! tasks, the triggers that fire them, and each agent's live event stream. The
//! server is `crates/haru-server`; this crate is the client half, so the wire
//! types, the SSE decoder and the error vocabulary live in one tested place
//! instead of inside a Tauri command file.
//!
//! The bearer token is held by [`CrewClient`] and never serialized: DTOs carry
//! no credentials, and error messages are redacted on the way out.
//!
//! Vocabulary that already exists in `haru-protocol` is reused rather than
//! re-declared - [`TriggerKind`], [`TriggerConcurrency`], [`TriggerFireOutcome`]
//! and `AgentStatus` are re-exported here and mapped from the server's strings
//! by the helpers on the wire types.

pub mod client;
pub mod error;
pub mod sse;
pub mod types;

pub use client::{CrewClient, CrewStreamItem};
pub use error::{normalize_base_url, CrewError};
pub use sse::{crew_event_from_frame, SseDecoder, SseFrame};
pub use types::{
    CrewAgent, CrewAgentDraft, CrewAgentPatch, CrewEvent, CrewFireResult, CrewSchedule,
    CrewServerStatus, CrewTask, CrewTaskAccepted, CrewTaskDraft, CrewTrigger, CrewTriggerDraft,
    CrewTriggerEnvelope, CrewTriggerPatch,
};

/// The canonical protocol vocabulary this client speaks, re-exported so a
/// caller does not have to depend on `haru-protocol` directly.
pub use haru_protocol::agents::AgentStatus;
pub use haru_protocol::triggers::{
    TriggerConcurrency, TriggerFireOutcome, TriggerKind, TriggerSummary,
};
