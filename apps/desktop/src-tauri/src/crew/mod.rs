//! Crew: the desktop bridge to a HARU server's headless bots.
//!
//! Crew is its own window and its own surface. The webview ([`packages/crew`])
//! renders agents, tasks, triggers and the live event pane; this module owns
//! everything it may not:
//!
//! - [`settings`] - the server base URL (plain) and bearer token (encrypted with
//!   the app key). The token is never serialized to the webview.
//! - [`commands`] - typed `crew_*` Tauri commands over the shared
//!   [`haru_crew::CrewClient`] crate.
//! - [`stream`] - the SSE bridge that forwards server events as
//!   `haru:crew-event` / `haru:crew-stream-state`.
//!
//! There is no second HTTP stack and no Go/Node helper: the client is
//! `haru-crew` on the reqwest already in this crate.

pub mod commands;
pub mod settings;
pub mod stream;

pub use commands::*;
pub use settings::{CrewSettingsInfo, CREW_API_TOKEN_KEY, CREW_BASE_URL_KEY};
pub use stream::{
    CrewEventPayload, CrewStreamState, CrewStreams, EVENT_CREW_EVENT, EVENT_CREW_STREAM_STATE,
};
