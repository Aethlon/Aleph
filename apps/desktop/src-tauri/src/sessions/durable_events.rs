use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionDurableEvent {
    pub seq_id: u64,
    pub session_id: String,
    pub event_type: String,
    pub payload_json: String,
    pub timestamp_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub next_cursor: Option<String>,
    pub prev_cursor: Option<String>,
}

pub struct DurableEventLog;

impl DurableEventLog {
    pub fn create_event(
        seq_id: u64,
        session_id: &str,
        event_type: &str,
        payload_json: &str,
    ) -> SessionDurableEvent {
        SessionDurableEvent {
            seq_id,
            session_id: session_id.to_string(),
            event_type: event_type.to_string(),
            payload_json: payload_json.to_string(),
            timestamp_ms: chrono::Utc::now().timestamp_millis() as u64,
        }
    }
}
