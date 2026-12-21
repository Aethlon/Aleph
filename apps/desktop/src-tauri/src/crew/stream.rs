//! The SSE bridge: one background stream per agent, forwarded to the crew
//! window as Tauri events.
//!
//! The webview never sees a socket or a token. It asks Rust to subscribe, and
//! receives:
//!
//! - `haru:crew-event` - `{ agent_id, event }` for every parsed server event.
//! - `haru:crew-stream-state` - `{ state: connecting|open|error|closed, agent_id, error? }`
//!   so the UI can render an honest connection line instead of guessing.
//!
//! Subscribing twice for one agent stops the older stream (last request wins);
//! unsubscribing flips its stop flag, which the stream checks between chunks
//! and during reconnect backoff.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use haru_crew::{CrewClient, CrewError, CrewEvent, CrewStreamItem};
use serde::Serialize;
use tauri::{AppHandle, Emitter};

/// Tauri event carrying one server event.
pub const EVENT_CREW_EVENT: &str = "haru:crew-event";
/// Tauri event carrying the stream's connection state.
pub const EVENT_CREW_STREAM_STATE: &str = "haru:crew-stream-state";

/// Connection state of one agent's event stream.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum CrewStreamState {
    Connecting { agent_id: String },
    Open { agent_id: String },
    Error { agent_id: String, error: CrewError },
    Closed { agent_id: String },
}

/// Payload of [`EVENT_CREW_EVENT`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CrewEventPayload {
    pub agent_id: String,
    pub event: CrewEvent,
}

/// The app-managed registry of live streams.
#[derive(Default)]
pub struct CrewStreams {
    active: Mutex<HashMap<String, Arc<AtomicBool>>>,
}

impl CrewStreams {
    /// Start (or replace) the stream for `agent_id`.
    pub fn start(&self, app: AppHandle, client: CrewClient, agent_id: String) {
        let stop = Arc::new(AtomicBool::new(false));
        let previous = {
            let mut active = self
                .active
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            active.insert(agent_id.clone(), stop.clone())
        };
        if let Some(previous) = previous {
            previous.store(true, Ordering::SeqCst);
        }

        tauri::async_runtime::spawn(async move {
            let emit_state = |state: CrewStreamState| {
                let _ = app.emit(EVENT_CREW_STREAM_STATE, state);
            };
            emit_state(CrewStreamState::Connecting {
                agent_id: agent_id.clone(),
            });
            let stream_agent = agent_id.clone();
            client
                .stream_agent_events(&stream_agent, &stop, |item| match item {
                    CrewStreamItem::Open => emit_state(CrewStreamState::Open {
                        agent_id: stream_agent.clone(),
                    }),
                    CrewStreamItem::Event(event) => {
                        let _ = app.emit(
                            EVENT_CREW_EVENT,
                            CrewEventPayload {
                                agent_id: stream_agent.clone(),
                                event,
                            },
                        );
                    }
                    CrewStreamItem::Error(error) => emit_state(CrewStreamState::Error {
                        agent_id: stream_agent.clone(),
                        error,
                    }),
                    CrewStreamItem::Closed => emit_state(CrewStreamState::Closed {
                        agent_id: stream_agent.clone(),
                    }),
                })
                .await;
        });
    }

    /// Stop the stream for `agent_id`; true when one was running.
    pub fn stop(&self, agent_id: &str) -> bool {
        let removed = self
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(agent_id);
        match removed {
            Some(stop) => {
                stop.store(true, Ordering::SeqCst);
                true
            }
            None => false,
        }
    }

    /// Agents with a registered stream, sorted - for diagnostics and tests.
    pub fn active_agents(&self) -> Vec<String> {
        let mut ids: Vec<String> = self
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .keys()
            .cloned()
            .collect();
        ids.sort();
        ids
    }

    /// Stop every stream (window teardown).
    pub fn stop_all(&self) {
        let mut active = self
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for (_, stop) in active.drain() {
            stop.store(true, Ordering::SeqCst);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_tracks_and_stops_streams() {
        let streams = CrewStreams::default();
        assert!(streams.active_agents().is_empty());
        assert!(!streams.stop("agent-1"));

        // A registry entry without a live task is enough to test the map's
        // contract (starting a stream needs a real AppHandle).
        let flag = Arc::new(AtomicBool::new(false));
        streams
            .active
            .lock()
            .unwrap()
            .insert("agent-1".to_string(), flag.clone());
        assert_eq!(streams.active_agents(), vec!["agent-1".to_string()]);
        assert!(streams.stop("agent-1"));
        assert!(flag.load(Ordering::SeqCst));
        assert!(streams.active_agents().is_empty());
    }

    #[test]
    fn state_payloads_are_tagged_and_serializable() {
        let value = serde_json::to_value(CrewStreamState::Error {
            agent_id: "a".into(),
            error: CrewError::Unauthorized,
        })
        .unwrap();
        assert_eq!(value["state"], "error");
        assert_eq!(value["agent_id"], "a");
        assert_eq!(value["error"]["kind"], "unauthorized");

        let payload = CrewEventPayload {
            agent_id: "a".into(),
            event: CrewEvent {
                kind: "status".into(),
                message: "running".into(),
                at_ms: 5,
                ..Default::default()
            },
        };
        let value = serde_json::to_value(payload).unwrap();
        assert_eq!(value["agent_id"], "a");
        assert_eq!(value["event"]["kind"], "status");
        assert_eq!(value["event"]["message"], "running");
    }
}
