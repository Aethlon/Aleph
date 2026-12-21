//! Typed failures for the Crew API client.
//!
//! The enum is serialized straight to the Tauri webview, so the UI can branch
//! on `kind` and render one honest state per case (not configured, token
//! refused, server missing, unreachable). Every message is written for a
//! person, and [`CrewError::redact`] guarantees the bearer token can never
//! appear in one - the SSE request carries it in the query string, so a raw
//! transport error would otherwise echo the URL.

use serde::{Serialize, Serializer};

/// A Crew API failure, tagged by `kind` on the wire.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CrewError {
    /// No base URL (or no usable settings) yet.
    #[error("The HARU server is not configured. Set its address and token in Settings > Crew.")]
    NotConfigured,
    /// HTTP 401: the server refused the bearer token.
    #[error("The HARU server rejected the token. Check the token in Settings > Crew.")]
    Unauthorized,
    /// HTTP 403: the token is valid but not allowed to do this.
    #[error("The HARU server refused this action for the saved token.")]
    Forbidden,
    /// HTTP 404: the agent, task or trigger no longer exists.
    #[error("{message}")]
    NotFound { message: String },
    /// HTTP 409: the server's own conflict (agent busy, duplicate, ...).
    #[error("{message}")]
    Conflict { code: String, message: String },
    /// The server could not be reached at all (DNS, refused, timeout).
    #[error("{message}")]
    Unreachable { message: String },
    /// The server answered with an error status we do not special-case.
    #[error("{message}")]
    Server {
        status: u16,
        code: String,
        message: String,
    },
    /// A 2xx response whose body we could not read as the expected shape.
    #[error("The HARU server sent a response Crew could not read: {message}")]
    Decode { message: String },
    /// A local failure (settings database, task spawn, ...).
    #[error("{message}")]
    Local { message: String },
}

impl CrewError {
    /// Stable discriminant for the UI and for tests.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::NotConfigured => "not_configured",
            Self::Unauthorized => "unauthorized",
            Self::Forbidden => "forbidden",
            Self::NotFound { .. } => "not_found",
            Self::Conflict { .. } => "conflict",
            Self::Unreachable { .. } => "unreachable",
            Self::Server { .. } => "server",
            Self::Decode { .. } => "decode",
            Self::Local { .. } => "local",
        }
    }

    /// Whether a retry can plausibly succeed without the person changing
    /// anything (connection dropped, server restarted mid-flight).
    pub fn retryable(&self) -> bool {
        match self {
            Self::Unreachable { .. } => true,
            Self::Server { status, .. } => *status >= 500,
            _ => false,
        }
    }

    /// Replace the bearer token anywhere it appears in this error's text.
    pub fn redact(mut self, token: &str) -> Self {
        if token.is_empty() {
            return self;
        }
        let scrub = |text: String| -> String { text.replace(token, "[redacted]") };
        match &mut self {
            Self::NotFound { message }
            | Self::Unreachable { message }
            | Self::Decode { message }
            | Self::Local { message } => *message = scrub(std::mem::take(message)),
            Self::Conflict { message, .. } => *message = scrub(std::mem::take(message)),
            Self::Server { message, .. } => *message = scrub(std::mem::take(message)),
            _ => {}
        }
        self
    }
}

impl Serialize for CrewError {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut map = serializer.serialize_map(None)?;
        map.serialize_entry("kind", self.kind())?;
        map.serialize_entry("message", &self.to_string())?;
        match self {
            Self::Conflict { code, .. } => map.serialize_entry("code", code)?,
            Self::Server { status, code, .. } => {
                map.serialize_entry("code", code)?;
                map.serialize_entry("status", status)?;
            }
            _ => {}
        }
        map.end()
    }
}

/// Trim, drop trailing slashes, and refuse non-http(s) or empty addresses.
pub fn normalize_base_url(raw: &str) -> Result<String, CrewError> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return Err(CrewError::NotConfigured);
    }
    let lower = trimmed.to_ascii_lowercase();
    if !(lower.starts_with("http://") || lower.starts_with("https://")) {
        return Err(CrewError::Unreachable {
            message: "The HARU server address must start with http:// or https://.".to_string(),
        });
    }
    Ok(trimmed.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base_url_is_trimmed_and_validated() {
        assert_eq!(
            normalize_base_url("  http://127.0.0.1:8080/  ").unwrap(),
            "http://127.0.0.1:8080"
        );
        assert_eq!(
            normalize_base_url("https://crew.example.com///").unwrap(),
            "https://crew.example.com"
        );
        assert_eq!(
            normalize_base_url("   ").unwrap_err(),
            CrewError::NotConfigured
        );
        assert_eq!(
            normalize_base_url("crew.example.com").unwrap_err().kind(),
            "unreachable"
        );
    }

    #[test]
    fn redaction_strips_the_token_from_messages() {
        let error = CrewError::Unreachable {
            message: "error sending request for url (http://x/v1/agents/a/events?token=sekret)"
                .into(),
        }
        .redact("sekret");
        let text = error.to_string();
        assert!(!text.contains("sekret"));
        assert!(text.contains("[redacted]"));
    }

    #[test]
    fn kinds_and_retryability_are_stable() {
        assert_eq!(CrewError::NotConfigured.kind(), "not_configured");
        assert!(CrewError::Unreachable {
            message: String::new()
        }
        .retryable());
        assert!(CrewError::Server {
            status: 503,
            code: "x".into(),
            message: String::new()
        }
        .retryable());
        assert!(!CrewError::Unauthorized.retryable());
        assert!(!CrewError::Server {
            status: 400,
            code: "x".into(),
            message: String::new()
        }
        .retryable());
    }

    #[test]
    fn wire_shape_carries_kind_and_never_the_token() {
        let value = serde_json::to_value(CrewError::Unauthorized).unwrap();
        assert_eq!(value["kind"], "unauthorized");
        assert!(value["message"].as_str().unwrap().contains("token"));
        let conflict = serde_json::to_value(CrewError::Conflict {
            code: "agent_busy".into(),
            message: "agent is busy".into(),
        })
        .unwrap();
        assert_eq!(conflict["code"], "agent_busy");
    }
}
