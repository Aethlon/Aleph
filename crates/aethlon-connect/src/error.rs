//! Error types for the connector library and CLI.

use std::fmt;

/// Result alias used throughout the connector.
pub type Result<T> = std::result::Result<T, Error>;

/// Connector errors never embed credentials, tickets or authorization headers.
#[derive(Debug, Clone)]
pub enum Error {
    Config(String),
    Protocol(String),
    Unauthorized(String),
    Relay {
        status: u16,
        code: String,
        message: String,
    },
    Http(String),
    WebSocket(String),
    Timeout(String),
    Io(String),
    Json(String),
    NotRunning,
    Other(String),
}

impl Error {
    pub fn is_unauthorized(&self) -> bool {
        match self {
            Error::Unauthorized(_) => true,
            Error::Relay { status, .. } => *status == 401 || *status == 403,
            _ => false,
        }
    }

    pub fn relay_status(&self) -> Option<u16> {
        match self {
            Error::Relay { status, .. } => Some(*status),
            _ => None,
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Config(m) => write!(f, "configuration error: {m}"),
            Error::Protocol(m) => write!(f, "protocol error: {m}"),
            Error::Unauthorized(m) => write!(f, "unauthorized: {m}"),
            Error::Relay {
                status,
                code,
                message,
            } => {
                if code.is_empty() {
                    write!(f, "relay returned HTTP {status}: {message}")
                } else {
                    write!(f, "relay returned HTTP {status} ({code}): {message}")
                }
            }
            Error::Http(m) => write!(f, "HTTP error: {m}"),
            Error::WebSocket(m) => write!(f, "WebSocket error: {m}"),
            Error::Timeout(m) => write!(f, "timed out: {m}"),
            Error::Io(m) => write!(f, "I/O error: {m}"),
            Error::Json(m) => write!(f, "JSON error: {m}"),
            Error::NotRunning => write!(
                f,
                "connector daemon is not running; start it with `aethlon-connect run`"
            ),
            Error::Other(m) => write!(f, "{m}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e.to_string())
    }
}

impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Self {
        Error::Json(e.to_string())
    }
}

impl From<url::ParseError> for Error {
    fn from(e: url::ParseError) -> Self {
        Error::Config(format!("invalid URL: {e}"))
    }
}
