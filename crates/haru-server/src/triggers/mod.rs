//! Durable triggers for headless agents.
//!
//! A trigger (`webhook` | `schedule` | `manual`) fires a rendered prompt as
//! a task for an agent through the existing task path. Definitions persist
//! in `<data_dir>/triggers.json` ([`store::TriggerStore`]); the firing
//! engine is [`service::TriggerService`]; the HTTP surface is
//! [`http::router`].
//!
//! ## Registration (parent wiring, intentionally not done here)
//!
//! This module is inert until `main.rs` declares it and merges the router
//! and spawns the scheduler. The exact hunk:
//!
//! ```ignore
//! // main.rs, with the other `mod` declarations:
//! mod triggers;
//!
//! // main.rs startup, replacing `let app = build_router(state);`:
//! let trigger_service = std::sync::Arc::new(
//!     triggers::TriggerService::new(
//!         std::sync::Arc::new(triggers::TriggerStore::new(&data_dir)),
//!         std::sync::Arc::new(triggers::AgentStoreResolver::new(state.agents.clone())),
//!         std::sync::Arc::new(triggers::AppTaskCreator::new(state.clone())),
//!     )
//!     .with_allowed_dirs(state.config.prod.allowed_dirs.clone()),
//! );
//! triggers::spawn_scheduler(trigger_service.clone(), state.shutting_down.clone());
//! let app = build_router(state.clone()).merge(triggers::http::router(
//!     trigger_service,
//!     triggers::auth_from_config(state.config.clone()),
//! ));
//! ```
//!
//! ## Semantics in one paragraph
//!
//! Webhook fires are HMAC-authenticated with durable replay protection
//! (see [`security`]); schedule fires win a persisted single-winner claim
//! per slot and catch up exactly once after downtime; manual fires serve
//! UI/tests. `skip` drops a fire while the agent is busy, `queue` holds
//! it (bounded, persisted) until the agent frees up. Disabled triggers
//! and disabled/deleted agents never create tasks. Prompt templating is
//! bounded substitution only (`{{agent_name}}`, `{{payload.field}}`,
//! `{{timestamp}}`, …) — no shell or expression execution.

pub mod definition;
pub mod http;
pub mod security;
pub mod service;
pub mod store;
pub mod template;

pub use definition::{
    Concurrency, CreateTrigger, ScheduleSpec, TriggerDefinition, TriggerError, TriggerKind,
    UpdateTrigger,
};
pub use http::{
    auth_from_config, router as http_router, AgentStoreResolver, AppTaskCreator, AuthChecker,
};
pub use service::{
    spawn_scheduler, AgentResolver, FireOutcome, NewTask, ResolvedAgent, RosterAgentResolver,
    TaskCreator, TriggerService, WebhookRequest,
};
pub use store::TriggerStore;
