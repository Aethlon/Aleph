//! Async SDK handle for embedding in Aleph Desktop / Tauri or other runtimes.
//!
//! `ConnectorHandle::connect` starts the connector on the Tokio runtime without
//! blocking the caller. Dropping the handle does not cancel the background task;
//! call `disconnect()` or `shutdown()` explicitly.

use tokio::sync::broadcast;
use tokio::task::JoinHandle;

use crate::config::ConnectorConfig;
use crate::connector::{Connector, ConnectorEvent, ConnectorStatus};
use crate::error::Result;
use crate::protocol::ServiceInfo;

pub struct ConnectorHandle {
    connector: Connector,
    task: Option<JoinHandle<()>>,
}

impl ConnectorHandle {
    /// Create and start a connector asynchronously.
    pub async fn connect(config: ConnectorConfig) -> Result<Self> {
        let connector = Connector::new(config)?;
        let runner = connector.clone();
        let task = tokio::spawn(async move {
            let _ = runner.run().await;
        });
        Ok(Self {
            connector,
            task: Some(task),
        })
    }

    /// Stop the current control connection and reconnect loop.
    pub async fn disconnect(&mut self) {
        self.connector.shutdown();
        if let Some(task) = self.task.take() {
            let _ = tokio::time::timeout(std::time::Duration::from_secs(5), task).await;
        }
    }

    /// Replace relay/device credentials. If connected, the connector stops and
    /// reconnects with the new credentials; registered services must be
    /// registered again with the relay for the new device.
    pub async fn update_credentials(&mut self, config: ConnectorConfig) -> Result<()> {
        self.disconnect().await;
        let connector = Connector::new(config)?;
        let runner = connector.clone();
        self.task = Some(tokio::spawn(async move {
            let _ = runner.run().await;
        }));
        self.connector = connector;
        Ok(())
    }

    /// Register an explicitly approved named local service.
    pub async fn register_service(
        &self,
        name: &str,
        local_port: u16,
        protocol: &str,
        visibility: &str,
    ) -> Result<ServiceInfo> {
        self.connector
            .register_service(name, local_port, protocol, visibility)
            .await
    }

    /// Register a named local service with local-only headers injected into
    /// forwarded HTTP/SSE/WebSocket requests. Headers are never sent to the
    /// relay, and any incoming client-supplied header with the same name
    /// (case-insensitive) is stripped before injection.
    pub async fn register_service_with_headers(
        &self,
        name: &str,
        local_port: u16,
        protocol: &str,
        visibility: &str,
        headers: &[(&str, &str)],
    ) -> Result<ServiceInfo> {
        self.connector
            .register_service_with_headers(name, local_port, protocol, visibility, headers)
            .await
    }

    pub async fn unregister_service(&self, name: &str) -> Result<()> {
        self.connector.unregister_service(name).await
    }

    pub fn connection_status(&self) -> ConnectorStatus {
        self.connector.connection_status()
    }

    pub fn subscribe_events(&self) -> broadcast::Receiver<ConnectorEvent> {
        self.connector.subscribe_events()
    }

    /// Graceful shutdown; equivalent to `disconnect` but named for embedders
    /// that manage an explicit lifecycle.
    pub async fn shutdown(&mut self) {
        self.disconnect().await;
    }

    /// Access the underlying connector for tunnel operations.
    pub fn connector(&self) -> &Connector {
        &self.connector
    }
}
