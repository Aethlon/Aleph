//! # Aethlon Connect connector
//!
//! A reusable Rust library for connecting explicitly approved localhost
//! services to an Aethlon Connect relay over an outbound, TLS-protected
//! WebSocket. The `aethlon-connect` binary is a thin CLI and daemon wrapper
//! around this library; Aleph and Aethlon OS can embed [`Connector`] directly.
//!
//! ```no_run
//! use aethlon_connect::{Connector, ConnectorConfig};
//!
//! # async fn demo() -> aethlon_connect::Result<()> {
//! let config = ConnectorConfig::new(
//!     "https://relay.aethlon.xyz",
//!     "dev_0123456789abcdef",
//!     "acd_device_credential",
//! )?;
//! let connector = Connector::new(config)?;
//! // Call `connector.run()` in a task, then register approved ports:
//! // let tunnel = connector.expose(3000, None).await?;
//! # Ok(())
//! # }
//! ```
//!
//! Security notes:
//! * TLS certificate verification is always enabled (rustls + native roots).
//! * Forwarding destinations are loopback only (`127.0.0.1:<registered port>`).
//! * Credentials and stream tickets are never logged.
//! * All per-request tasks are bounded by a concurrency semaphore and
//!   cancellation tokens; data channels are bounded.

pub mod auth;
pub mod cli;
pub mod config;
pub mod connector;
pub mod error;
pub mod forwarding;
pub mod protocol;
pub mod reconnect;
pub mod sdk;
pub mod transport;

pub use config::{ConnectorConfig, Credentials};
pub use connector::{Connector, ConnectorEvent, ConnectorStatus};
pub use error::{Error, Result};
pub use protocol::TunnelInfo;
pub use sdk::ConnectorHandle;
