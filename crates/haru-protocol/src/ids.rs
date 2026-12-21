//! Canonical opaque IDs.
//!
//! Every ID is a newtype over a non-empty string: it serializes exactly as the
//! string (serde-transparent on the wire), displays as the string, and rejects
//! empty, over-long or control-character values on construction/deserialization.
//! IDs never carry secrets; they are safe to log.

use std::fmt;
use std::str::FromStr;

use serde::{de, Deserialize, Deserializer, Serialize, Serializer};

/// Longest accepted ID, in bytes.
pub const MAX_ID_LEN: usize = 512;

/// Every canonical ID kind, for contract generation and tests.
pub const ID_KINDS: &[&str] = &[
    "ProjectId",
    "ThreadId",
    "SessionId",
    "RunId",
    "TurnId",
    "OperationId",
    "MailboxId",
    "CheckpointId",
    "AgentId",
    "TriggerId",
];

/// Why an ID string was rejected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IdError {
    Empty {
        kind: &'static str,
    },
    TooLong {
        kind: &'static str,
        len: usize,
        max: usize,
    },
    ControlCharacter {
        kind: &'static str,
        index: usize,
    },
}

impl fmt::Display for IdError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            IdError::Empty { kind } => write!(f, "{kind} must not be empty"),
            IdError::TooLong { kind, len, max } => {
                write!(f, "{kind} is {len} bytes, longer than the {max}-byte limit")
            }
            IdError::ControlCharacter { kind, index } => {
                write!(f, "{kind} contains a control character at byte {index}")
            }
        }
    }
}

impl std::error::Error for IdError {}

fn validate(kind: &'static str, value: &str) -> Result<(), IdError> {
    if value.is_empty() {
        return Err(IdError::Empty { kind });
    }
    if value.len() > MAX_ID_LEN {
        return Err(IdError::TooLong {
            kind,
            len: value.len(),
            max: MAX_ID_LEN,
        });
    }
    if let Some((index, _)) = value.char_indices().find(|(_, c)| c.is_control()) {
        return Err(IdError::ControlCharacter { kind, index });
    }
    Ok(())
}

macro_rules! id_type {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub struct $name(String);

        impl $name {
            /// The Rust type name, used in validation errors and contracts.
            pub const KIND: &'static str = stringify!($name);

            /// Validate and wrap an ID string.
            pub fn new(value: impl Into<String>) -> Result<Self, IdError> {
                let value = value.into();
                validate(Self::KIND, &value)?;
                Ok(Self(value))
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }

            pub fn into_inner(self) -> String {
                self.0
            }

            pub fn kind(&self) -> &'static str {
                Self::KIND
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.debug_tuple(Self::KIND).field(&self.0).finish()
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }

        impl AsRef<str> for $name {
            fn as_ref(&self) -> &str {
                &self.0
            }
        }

        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_str(&self.0)
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let raw = String::deserialize(deserializer)?;
                Self::new(raw).map_err(de::Error::custom)
            }
        }

        impl TryFrom<String> for $name {
            type Error = IdError;
            fn try_from(value: String) -> Result<Self, Self::Error> {
                Self::new(value)
            }
        }

        impl TryFrom<&str> for $name {
            type Error = IdError;
            fn try_from(value: &str) -> Result<Self, Self::Error> {
                Self::new(value)
            }
        }

        impl FromStr for $name {
            type Err = IdError;
            fn from_str(value: &str) -> Result<Self, Self::Err> {
                Self::new(value)
            }
        }

        impl From<$name> for String {
            fn from(value: $name) -> String {
                value.0
            }
        }
    };
}

id_type! {
    /// A workspace/project root.
    ProjectId
}
id_type! {
    /// A durable conversation thread: the unit the rail groups and the
    /// follow-up context reloads.
    ThreadId
}
id_type! {
    /// One model session. A thread may contain many sessions because a
    /// follow-up starts with fresh context.
    SessionId
}
id_type! {
    /// One kernel execution (primary, child or delegated).
    RunId
}
id_type! {
    /// One model/tool turn inside a run.
    TurnId
}
id_type! {
    /// A durable operation intent (file write, shell command) that recovery can
    /// reconcile.
    OperationId
}
id_type! {
    /// A logical agent mailbox.
    MailboxId
}
id_type! {
    /// A checkpoint reference (a pinned git tree, not a stash entry).
    CheckpointId
}
id_type! {
    /// A registered headless-daemon agent. Distinct from a run's `agent`
    /// label: this is the durable agent identity a trigger fires.
    AgentId
}
id_type! {
    /// A trigger bound to one agent in one project (webhook, schedule or
    /// manual).
    TriggerId
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round_trip<T>(id: T)
    where
        T: Serialize + for<'de> Deserialize<'de> + fmt::Display + Clone + PartialEq + fmt::Debug,
    {
        let json = serde_json::to_string(&id).expect("serialize");
        assert_eq!(json, "\"sample-id\"");
        let back: T = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back, id);
        assert_eq!(id.to_string(), "sample-id");
    }

    #[test]
    fn every_id_round_trips_as_a_transparent_string() {
        round_trip(ProjectId::new("sample-id").unwrap());
        round_trip(ThreadId::new("sample-id").unwrap());
        round_trip(SessionId::new("sample-id").unwrap());
        round_trip(RunId::new("sample-id").unwrap());
        round_trip(TurnId::new("sample-id").unwrap());
        round_trip(OperationId::new("sample-id").unwrap());
        round_trip(MailboxId::new("sample-id").unwrap());
        round_trip(CheckpointId::new("sample-id").unwrap());
        round_trip(AgentId::new("sample-id").unwrap());
        round_trip(TriggerId::new("sample-id").unwrap());
    }

    #[test]
    fn ids_reject_empty_values() {
        assert!(matches!(ProjectId::new(""), Err(IdError::Empty { .. })));
        assert!(matches!(RunId::new(""), Err(IdError::Empty { .. })));
        assert!(matches!(
            MailboxId::new(String::new()),
            Err(IdError::Empty { .. })
        ));
        assert!(matches!(AgentId::new(""), Err(IdError::Empty { .. })));
        assert!(matches!(TriggerId::new(""), Err(IdError::Empty { .. })));
        assert!(serde_json::from_str::<SessionId>("\"\"").is_err());
    }

    #[test]
    fn ids_reject_control_characters() {
        assert!(matches!(
            ThreadId::new("bad\nid"),
            Err(IdError::ControlCharacter { .. })
        ));
    }

    #[test]
    fn ids_reject_over_long_values() {
        let long = "x".repeat(MAX_ID_LEN + 1);
        assert!(matches!(RunId::new(long), Err(IdError::TooLong { .. })));
    }

    #[test]
    fn ids_accept_the_maximum_length() {
        let max = "x".repeat(MAX_ID_LEN);
        assert!(RunId::new(max).is_ok());
    }

    #[test]
    fn id_kinds_are_canonical() {
        assert_eq!(ProjectId::KIND, "ProjectId");
        assert_eq!(RunId::new("r").unwrap().kind(), "RunId");
        assert_eq!(AgentId::KIND, "AgentId");
        assert_eq!(TriggerId::new("t").unwrap().kind(), "TriggerId");
        assert_eq!(ID_KINDS.len(), 10);
    }
}
