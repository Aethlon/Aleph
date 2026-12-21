//! High-level reusable connector handle: connection lifecycle, tunnel state
//! and REST operations. Aleph or Aethlon OS can embed this type directly.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures_util::{SinkExt, StreamExt};
use rustls::ClientConfig;
use serde::Serialize;
use tokio::sync::{Semaphore, broadcast, mpsc};
use tokio_tungstenite::tungstenite::Message;
use tokio_util::sync::CancellationToken;

use crate::config::{ConnectorConfig, DEFAULT_HEARTBEAT_MS, LocalState, load_state, save_state};
use crate::error::{Error, Result};
use crate::forwarding::{self, RequestContext};
use crate::protocol::{
    ClientControl, HeaderPair, PROTOCOL_VERSION, ServerControl, ServiceInfo, TunnelInfo,
};
use crate::reconnect;
use crate::transport::http::request_json;
use crate::transport::tls::build_tls_config;
use crate::transport::ws::connect_relay_ws;

/// Connector lifecycle event delivered to SDK subscribers.
#[derive(Clone, Debug, Serialize)]
pub struct ConnectorEvent {
    pub kind: String,
    pub timestamp: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tunnel_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub service: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// Snapshot returned by the IPC `status` command.
#[derive(Clone, Debug, Serialize, serde::Deserialize)]
pub struct ConnectorStatus {
    pub connected: bool,
    pub status: String,
    pub relay_url: String,
    pub device_id: String,
    pub connector_version: String,
    pub pid: u32,
    pub connected_at: Option<String>,
    pub last_error: Option<String>,
    pub tunnels: usize,
    pub active_streams: usize,
    pub reconnect_attempt: u32,
    pub heartbeat_interval_ms: u64,
}

struct StateInner {
    connected: bool,
    status: String,
    connected_at: Option<SystemTime>,
    last_error: Option<String>,
    tunnels: HashMap<String, TunnelInfo>,
    services: HashMap<String, ServiceInfo>,
    /// Local-only headers injected on forwarded requests, keyed by the local
    /// port of the registered service. Never sent to the relay.
    service_headers: HashMap<u16, Vec<HeaderPair>>,
    active_streams: usize,
    reconnect_attempt: u32,
    heartbeat_interval_ms: u64,
}

struct SharedState {
    inner: Mutex<StateInner>,
    state_file: Option<std::path::PathBuf>,
}

impl SharedState {
    fn new(config: &ConnectorConfig) -> Self {
        let mut tunnels = HashMap::new();
        if let Some(path) = &config.state_file {
            let local = load_state(path);
            for t in local.tunnels.into_iter() {
                tunnels.insert(t.id.clone(), t);
            }
        }
        Self {
            inner: Mutex::new(StateInner {
                connected: false,
                status: "starting".into(),
                connected_at: None,
                last_error: None,
                tunnels,
                services: HashMap::new(),
                service_headers: HashMap::new(),
                active_streams: 0,
                reconnect_attempt: 0,
                heartbeat_interval_ms: DEFAULT_HEARTBEAT_MS,
            }),
            state_file: config.state_file.clone(),
        }
    }

    fn persist(&self, inner: &StateInner) {
        if let Some(path) = &self.state_file {
            let mut tunnels: Vec<TunnelInfo> = inner.tunnels.values().cloned().collect();
            tunnels.sort_by(|a, b| a.id.cmp(&b.id));
            if let Err(err) = save_state(path, &LocalState { tunnels }) {
                tracing::warn!(error = %err, "could not persist local tunnel state");
            }
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, StateInner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }
}

struct ActiveRequest {
    tunnel_id: String,
    token: CancellationToken,
}

struct Inner {
    config: ConnectorConfig,
    tls: Arc<ClientConfig>,
    state: SharedState,
    shutdown: CancellationToken,
    active: Mutex<HashMap<String, ActiveRequest>>,
    semaphore: Arc<Semaphore>,
    events: broadcast::Sender<ConnectorEvent>,
}

/// Cloneable, thread-safe connector handle.
#[derive(Clone)]
pub struct Connector {
    inner: Arc<Inner>,
}

impl Connector {
    /// Create a connector from runtime configuration. No network I/O occurs
    /// until [`Connector::run`] or a REST method is called.
    pub fn new(config: ConnectorConfig) -> Result<Self> {
        let tls = build_tls_config()?;
        let state = SharedState::new(&config);
        let semaphore = Arc::new(Semaphore::new(config.max_concurrent_streams.max(1)));
        let (events, _) = broadcast::channel(64);
        Ok(Self {
            inner: Arc::new(Inner {
                config,
                tls,
                state,
                shutdown: CancellationToken::new(),
                active: Mutex::new(HashMap::new()),
                semaphore,
                events,
            }),
        })
    }

    /// Subscribe to connector lifecycle events (connected, disconnected,
    /// tunnel/service changes). Slow subscribers may lag; they receive a Lagged
    /// error rather than blocking the connector.
    pub fn subscribe_events(&self) -> broadcast::Receiver<ConnectorEvent> {
        self.inner.events.subscribe()
    }

    fn emit_event(
        &self,
        kind: &str,
        tunnel_id: Option<String>,
        service: Option<String>,
        message: Option<String>,
    ) {
        let _ = self.inner.events.send(ConnectorEvent {
            kind: kind.to_string(),
            timestamp: rfc3339(SystemTime::now()),
            tunnel_id,
            service,
            message,
        });
    }

    /// Alias for embedders that expect a `connection_status()` method.
    pub fn connection_status(&self) -> ConnectorStatus {
        self.status()
    }

    /// Register an explicitly approved named local service with the relay.
    pub async fn register_service(
        &self,
        name: &str,
        local_port: u16,
        protocol: &str,
        visibility: &str,
    ) -> Result<ServiceInfo> {
        self.register_service_with_headers(name, local_port, protocol, visibility, &[])
            .await
    }

    /// Register a named local service with local-only headers that are injected
    /// into forwarded HTTP/SSE/WebSocket requests to the service. The headers
    /// are stored locally and are never sent to the relay.
    pub async fn register_service_with_headers(
        &self,
        name: &str,
        local_port: u16,
        protocol: &str,
        visibility: &str,
        headers: &[(&str, &str)],
    ) -> Result<ServiceInfo> {
        if local_port == 0 {
            return Err(Error::Config(
                "local port must be between 1 and 65535".into(),
            ));
        }
        let injected = validate_injected_headers(headers)?;
        let url = self.inner.config.http_url("/api/v1/services")?;
        let body = serde_json::json!({
            "name": name,
            "local_port": local_port,
            "protocol": protocol,
            "visibility": visibility,
        });
        let response = request_json(
            &self.inner.tls,
            "POST",
            &url,
            Some(&self.inner.config.credential),
            Some(&body),
            self.inner.config.connect_timeout,
        )
        .await?;
        let svc: ServiceInfo = response.json()?;
        {
            let mut st = self.inner.state.lock();
            // If this service name was previously registered on another port,
            // drop that port's injected headers so they cannot linger.
            let stale_port = st.services.get(&svc.name).and_then(|previous| {
                if previous.local_port != svc.local_port
                    && !st
                        .services
                        .iter()
                        .any(|(n, s)| n != &svc.name && s.local_port == previous.local_port)
                {
                    Some(previous.local_port)
                } else {
                    None
                }
            });
            if let Some(port) = stale_port {
                st.service_headers.remove(&port);
            }
            st.services.insert(svc.name.clone(), svc.clone());
            if injected.is_empty() {
                st.service_headers.remove(&svc.local_port);
            } else {
                st.service_headers.insert(svc.local_port, injected);
            }
        }
        self.emit_event("service.registered", None, Some(svc.name.clone()), None);
        Ok(svc)
    }

    /// Local-only injected headers for a registered service port.
    pub(crate) fn injected_headers_for_port(&self, local_port: u16) -> Vec<HeaderPair> {
        self.inner
            .state
            .lock()
            .service_headers
            .get(&local_port)
            .cloned()
            .unwrap_or_default()
    }

    /// Remove a named service registration.
    pub async fn unregister_service(&self, name: &str) -> Result<()> {
        validate_service_name(name)?;
        let url = self
            .inner
            .config
            .http_url(&format!("/api/v1/services/{name}"))?;
        request_json(
            &self.inner.tls,
            "DELETE",
            &url,
            Some(&self.inner.config.credential),
            None,
            self.inner.config.connect_timeout,
        )
        .await?;
        {
            let mut st = self.inner.state.lock();
            let removed_port = st.services.remove(name).map(|removed| removed.local_port);
            if let Some(port) = removed_port {
                if !st.services.values().any(|s| s.local_port == port) {
                    st.service_headers.remove(&port);
                }
            }
        }
        self.emit_event("service.unregistered", None, Some(name.to_string()), None);
        Ok(())
    }

    pub fn list_services(&self) -> Vec<ServiceInfo> {
        let st = self.inner.state.lock();
        let mut out: Vec<ServiceInfo> = st.services.values().cloned().collect();
        out.sort_by(|a, b| a.name.cmp(&b.name));
        out
    }

    /// Best-effort presence report used while reconnecting (never determines
    /// online status; an authenticated control WebSocket does).
    async fn report_presence(&self, state: &str) {
        if let Ok(url) = self.inner.config.http_url("/api/v1/presence") {
            let body = serde_json::json!({"state": state});
            let _ = request_json(
                &self.inner.tls,
                "POST",
                &url,
                Some(&self.inner.config.credential),
                Some(&body),
                Duration::from_secs(3),
            )
            .await;
        }
    }

    pub fn config(&self) -> &ConnectorConfig {
        &self.inner.config
    }

    pub(crate) fn tls(&self) -> &Arc<ClientConfig> {
        &self.inner.tls
    }

    /// Request graceful shutdown. All tasks observe this token.
    pub fn shutdown(&self) {
        self.inner.shutdown.cancel();
        self.cancel_all_active();
    }

    pub fn is_shutdown(&self) -> bool {
        self.inner.shutdown.is_cancelled()
    }

    /// Resolves when shutdown has been requested.
    pub async fn wait_shutdown(&self) {
        self.inner.shutdown.cancelled().await;
    }

    /// Current connection state.
    pub fn status(&self) -> ConnectorStatus {
        let st = self.inner.state.lock();
        ConnectorStatus {
            connected: st.connected,
            status: st.status.clone(),
            relay_url: self.inner.config.relay_url.clone(),
            device_id: self.inner.config.device_id.clone(),
            connector_version: self.inner.config.connector_version.clone(),
            pid: std::process::id(),
            connected_at: st.connected_at.map(rfc3339),
            last_error: st.last_error.clone(),
            tunnels: st.tunnels.len(),
            active_streams: st.active_streams,
            reconnect_attempt: st.reconnect_attempt,
            heartbeat_interval_ms: st.heartbeat_interval_ms,
        }
    }

    /// Tunnel list with live offline state applied when disconnected.
    pub fn list_tunnels(&self) -> Vec<TunnelInfo> {
        let st = self.inner.state.lock();
        let mut out: Vec<TunnelInfo> = st
            .tunnels
            .values()
            .cloned()
            .map(|mut t| {
                if !st.connected && t.state != "revoked" {
                    t.state = "offline".into();
                }
                t
            })
            .collect();
        out.sort_by(|a, b| a.created_at.cmp(&b.created_at).then(a.id.cmp(&b.id)));
        out
    }

    pub fn tunnel(&self, tunnel_id: &str) -> Option<TunnelInfo> {
        self.list_tunnels().into_iter().find(|t| t.id == tunnel_id)
    }

    fn tunnel_port(&self, tunnel_id: &str) -> Option<u16> {
        self.inner
            .state
            .lock()
            .tunnels
            .get(tunnel_id)
            .map(|t| t.local_port)
    }

    fn register_active(&self, request_id: &str, tunnel_id: &str) -> CancellationToken {
        let token = self.inner.shutdown.child_token();
        let mut active = self.inner.active.lock().unwrap_or_else(|e| e.into_inner());
        active.insert(
            request_id.to_string(),
            ActiveRequest {
                tunnel_id: tunnel_id.to_string(),
                token: token.clone(),
            },
        );
        token
    }

    fn unregister_active(&self, request_id: &str) {
        let mut active = self.inner.active.lock().unwrap_or_else(|e| e.into_inner());
        active.remove(request_id);
    }

    fn cancel_request(&self, request_id: &str) {
        let active = self.inner.active.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(req) = active.get(request_id) {
            req.token.cancel();
        }
    }

    fn cancel_tunnel(&self, tunnel_id: &str) {
        let active = self.inner.active.lock().unwrap_or_else(|e| e.into_inner());
        for req in active.values() {
            if req.tunnel_id == tunnel_id {
                req.token.cancel();
            }
        }
    }

    fn cancel_all_active(&self) {
        let active = self.inner.active.lock().unwrap_or_else(|e| e.into_inner());
        for req in active.values() {
            req.token.cancel();
        }
    }

    fn stream_started(&self) {
        let mut st = self.inner.state.lock();
        st.active_streams = st.active_streams.saturating_add(1);
    }

    fn stream_finished(&self) {
        let mut st = self.inner.state.lock();
        st.active_streams = st.active_streams.saturating_sub(1);
    }

    /// Register an explicitly approved loopback port with the relay. This is
    /// idempotent for the same port.
    pub async fn expose(&self, local_port: u16, name: Option<String>) -> Result<TunnelInfo> {
        if local_port == 0 {
            return Err(Error::Config(
                "local port must be between 1 and 65535".into(),
            ));
        }
        let url = self.inner.config.http_url("/api/v1/tunnels")?;
        let body = serde_json::json!({
            "local_port": local_port,
            "name": name.unwrap_or_default(),
            "access": "private",
        });
        let response = request_json(
            &self.inner.tls,
            "POST",
            &url,
            Some(&self.inner.config.credential),
            Some(&body),
            self.inner.config.connect_timeout,
        )
        .await?;
        let tunnel: TunnelInfo = response.json()?;
        self.upsert_tunnel(tunnel.clone());
        Ok(tunnel)
    }

    /// Close a tunnel through the relay. The tunnel is removed locally once the
    /// relay confirms it is revoked.
    pub async fn close_tunnel(&self, tunnel_id: &str) -> Result<TunnelInfo> {
        validate_tunnel_id(tunnel_id)?;
        let url = self
            .inner
            .config
            .http_url(&format!("/api/v1/tunnels/{tunnel_id}/close"))?;
        let response = request_json(
            &self.inner.tls,
            "POST",
            &url,
            Some(&self.inner.config.credential),
            None,
            self.inner.config.connect_timeout,
        )
        .await?;
        let tunnel: TunnelInfo = response.json()?;
        self.remove_tunnel(tunnel_id);
        self.cancel_tunnel(tunnel_id);
        Ok(tunnel)
    }

    /// Fetch the authoritative active tunnel list from the relay.
    pub async fn refresh_tunnels(&self) -> Result<Vec<TunnelInfo>> {
        let url = self.inner.config.http_url("/api/v1/tunnels")?;
        let response = request_json(
            &self.inner.tls,
            "GET",
            &url,
            Some(&self.inner.config.credential),
            None,
            self.inner.config.connect_timeout,
        )
        .await?;
        #[derive(serde::Deserialize)]
        struct List {
            #[serde(default)]
            tunnels: Vec<TunnelInfo>,
        }
        let list: List = response.json()?;
        self.replace_tunnels(list.tunnels);
        Ok(self.list_tunnels())
    }

    fn upsert_tunnel(&self, tunnel: TunnelInfo) {
        let mut st = self.inner.state.lock();
        st.tunnels.insert(tunnel.id.clone(), tunnel);
        self.inner.state.persist(&st);
    }

    fn remove_tunnel(&self, tunnel_id: &str) {
        let mut st = self.inner.state.lock();
        st.tunnels.remove(tunnel_id);
        self.inner.state.persist(&st);
    }

    fn replace_tunnels(&self, tunnels: Vec<TunnelInfo>) {
        let mut st = self.inner.state.lock();
        st.tunnels = tunnels.into_iter().map(|t| (t.id.clone(), t)).collect();
        self.inner.state.persist(&st);
    }

    fn set_connecting(&self, attempt: u32) {
        let mut st = self.inner.state.lock();
        st.connected = false;
        st.status = "connecting".into();
        st.reconnect_attempt = attempt;
        st.active_streams = 0;
    }

    fn set_connected(
        &self,
        tunnels: Vec<TunnelInfo>,
        services: Vec<ServiceInfo>,
        heartbeat_ms: u64,
    ) {
        {
            let mut st = self.inner.state.lock();
            st.connected = true;
            st.status = "connected".into();
            st.connected_at = Some(SystemTime::now());
            st.last_error = None;
            st.reconnect_attempt = 0;
            st.heartbeat_interval_ms = heartbeat_ms;
            st.tunnels = tunnels.into_iter().map(|t| (t.id.clone(), t)).collect();
            st.services = services.into_iter().map(|s| (s.name.clone(), s)).collect();
            self.inner.state.persist(&st);
        }
        self.emit_event("device.connected", None, None, None);
    }

    fn set_disconnected(&self, status: &str, error: Option<String>, attempt: u32) {
        let mut st = self.inner.state.lock();
        st.connected = false;
        st.status = status.into();
        st.last_error = error;
        st.reconnect_attempt = attempt;
        st.active_streams = 0;
    }

    fn set_last_error(&self, error: String) {
        let mut st = self.inner.state.lock();
        st.last_error = Some(error);
    }

    /// Run the connector forever: connect, serve requests, reconnect with
    /// bounded exponential backoff, and return after graceful shutdown.
    pub async fn run(&self) -> Result<()> {
        let mut attempt: u32 = 0;
        loop {
            if self.inner.shutdown.is_cancelled() {
                break;
            }
            self.set_connecting(attempt);
            tracing::info!(relay = %self.inner.config.relay_url, attempt, "connecting to relay");
            let (last_error, auth_failure) = match self.connect_once().await {
                Ok(()) => {
                    if self.inner.shutdown.is_cancelled() {
                        break;
                    }
                    tracing::info!("control connection closed by relay");
                    (None, false)
                }
                Err(err) => {
                    if self.inner.shutdown.is_cancelled() {
                        break;
                    }
                    tracing::warn!(error = %err, "control connection failed");
                    let auth_failure = err.is_unauthorized();
                    (Some(err.to_string()), auth_failure)
                }
            };
            self.cancel_all_active();
            if self.inner.shutdown.is_cancelled() {
                break;
            }
            attempt = attempt.saturating_add(1);
            let status = if auth_failure {
                "authentication_failed"
            } else {
                "reconnecting"
            };
            self.set_disconnected(status, last_error, attempt);
            self.emit_event(
                if auth_failure {
                    "device.authentication_failed"
                } else {
                    "device.reconnecting"
                },
                None,
                None,
                None,
            );
            let presence_self = self.clone();
            tokio::spawn(async move {
                presence_self.report_presence("reconnecting").await;
            });
            let delay = reconnect::backoff_delay(attempt, auth_failure);
            tracing::info!(
                attempt,
                delay_ms = delay.as_millis() as u64,
                "waiting before reconnect"
            );
            tokio_sleep_or_shutdown(delay, &self.inner.shutdown).await;
        }
        self.set_disconnected("stopped", None, attempt);
        self.emit_event("device.disconnected", None, None, Some("stopped".into()));
        tracing::info!("connector stopped");
        Ok(())
    }

    async fn connect_once(&self) -> Result<()> {
        let url = self.inner.config.ws_url("/v1/connect")?;
        let ws = connect_relay_ws(
            &self.inner.tls,
            &url,
            &self.inner.config.credential,
            self.inner.config.connect_timeout,
            self.inner.config.max_message_size.min(64 * 1024),
        )
        .await?;
        let conn_cancel = self.inner.shutdown.child_token();
        let (mut write, mut read) = ws.split();

        // Registration: send hello immediately after the WebSocket upgrade.
        let hello = ClientControl::Hello {
            protocol: PROTOCOL_VERSION,
            connector_version: self.inner.config.connector_version.clone(),
            device_name: crate::auth::default_device_name(),
            os: std::env::consts::OS.to_string(),
            arch: std::env::consts::ARCH.to_string(),
        };
        let hello_text = serde_json::to_string(&hello)?;
        tokio::time::timeout(
            self.inner.config.connect_timeout,
            write.send(Message::text(hello_text)),
        )
        .await
        .map_err(|_| Error::Timeout("sending control hello".into()))?
        .map_err(|e| Error::WebSocket(format!("send hello: {e}")))?;

        let (ctrl_tx, mut ctrl_rx) = mpsc::channel::<ClientControl>(32);
        let writer_cancel = conn_cancel.clone();
        let mut writer = tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = writer_cancel.cancelled() => {
                        let _ = write.close().await;
                        return;
                    }
                    msg = ctrl_rx.recv() => {
                        let Some(msg) = msg else {
                            let _ = write.close().await;
                            return;
                        };
                        let text = match serde_json::to_string(&msg) {
                            Ok(t) => t,
                            Err(_) => continue,
                        };
                        if let Err(err) = write.send(Message::text(text)).await {
                            tracing::debug!(error = %err, "control writer failed");
                            writer_cancel.cancel();
                            return;
                        }
                    }
                }
            }
        });

        let mut heartbeat = self.inner.config.heartbeat_interval;
        let mut hello_received = false;
        let loop_result: Result<()> = loop {
            let wait = if hello_received {
                (heartbeat * 3).max(Duration::from_secs(30))
            } else {
                self.inner.config.connect_timeout
            };
            let next = tokio::select! {
                _ = conn_cancel.cancelled() => {
                    break if self.inner.shutdown.is_cancelled() {
                        Ok(())
                    } else {
                        Err(Error::WebSocket("control writer closed".into()))
                    };
                }
                next = tokio::time::timeout(wait, read.next()) => next,
            };
            let message = match next {
                Err(_) => break Err(Error::Timeout("control heartbeat missed".into())),
                Ok(None) => break Err(Error::WebSocket("relay closed control connection".into())),
                Ok(Some(Err(err))) => {
                    break Err(Error::WebSocket(format!("control read failed: {err}")));
                }
                Ok(Some(Ok(message))) => message,
            };
            match message {
                Message::Text(text) => {
                    let parsed: ServerControl = serde_json::from_str(&text)
                        .map_err(|e| Error::Protocol(format!("malformed control message: {e}")))?;
                    match parsed {
                        ServerControl::Hello {
                            protocol,
                            device_id,
                            heartbeat_interval_ms,
                            probe,
                            tunnels,
                            services,
                            ..
                        } => {
                            if protocol != PROTOCOL_VERSION {
                                let _ = ctrl_tx
                                    .send(ClientControl::Error {
                                        code: "protocol_mismatch".into(),
                                        message: "relay protocol version is not supported".into(),
                                    })
                                    .await;
                                break Err(Error::Protocol(format!(
                                    "relay uses protocol {protocol}, connector requires {PROTOCOL_VERSION}"
                                )));
                            }
                            if device_id != self.inner.config.device_id {
                                break Err(Error::Protocol(
                                    "relay hello device_id does not match credentials".into(),
                                ));
                            }
                            if probe {
                                break Ok(());
                            }
                            hello_received = true;
                            let hb = Duration::from_millis(heartbeat_interval_ms.max(1_000));
                            heartbeat = hb;
                            tracing::info!(
                                device_id = %device_id,
                                tunnels = tunnels.len(),
                                heartbeat_ms = heartbeat_interval_ms,
                                "connected to relay"
                            );
                            self.set_connected(tunnels, services, heartbeat_interval_ms);
                        }
                        ServerControl::Ping { ts } => {
                            if ctrl_tx.send(ClientControl::Pong { ts }).await.is_err() {
                                break Err(Error::WebSocket("control writer stopped".into()));
                            }
                        }
                        ServerControl::Request {
                            request_id,
                            tunnel_id,
                            ticket,
                            mode,
                            method,
                            path,
                            scheme,
                            remote_addr,
                            headers,
                        } => {
                            if !hello_received {
                                continue;
                            }
                            if request_id.is_empty()
                                || request_id.len() > 128
                                || tunnel_id.is_empty()
                                || tunnel_id.len() > 128
                            {
                                tracing::warn!("ignoring request with invalid identifiers");
                                continue;
                            }
                            let Some(local_port) = self.tunnel_port(&tunnel_id) else {
                                let _ = ctrl_tx
                                    .send(ClientControl::RequestRejected {
                                        request_id,
                                        status: 502,
                                        code: "tunnel_not_registered".into(),
                                        message: "The tunnel is not registered on this connector."
                                            .into(),
                                    })
                                    .await;
                                continue;
                            };
                            let permit = match self.inner.semaphore.clone().try_acquire_owned() {
                                Ok(p) => p,
                                Err(_) => {
                                    let _ = ctrl_tx
                                        .send(ClientControl::RequestRejected {
                                            request_id,
                                            status: 503,
                                            code: "connector_busy".into(),
                                            message:
                                                "The connector has too many concurrent streams."
                                                    .into(),
                                        })
                                        .await;
                                    continue;
                                }
                            };
                            let ctx = RequestContext {
                                request_id: request_id.clone(),
                                tunnel_id: tunnel_id.clone(),
                                ticket,
                                mode,
                                method: method.unwrap_or_else(|| "GET".into()),
                                path: path.unwrap_or_else(|| "/".into()),
                                scheme: scheme.unwrap_or_default(),
                                remote_addr: remote_addr.unwrap_or_default(),
                                headers,
                                local_port,
                            };
                            let cancel = self.register_active(&request_id, &tunnel_id);
                            let connector = self.clone();
                            let ctrl = ctrl_tx.clone();
                            self.stream_started();
                            tokio::spawn(async move {
                                let _permit = permit;
                                let result = forwarding::handle_request(
                                    connector.clone(),
                                    ctx,
                                    ctrl,
                                    cancel,
                                )
                                .await;
                                connector.stream_finished();
                                connector.unregister_active(&request_id);
                                if let Err(err) = result {
                                    tracing::warn!(request_id = %request_id, error = %err, "forwarded request failed");
                                }
                            });
                        }
                        ServerControl::Cancel { request_id } => {
                            self.cancel_request(&request_id);
                        }
                        ServerControl::TunnelClosed { tunnel_id, reason } => {
                            tracing::info!(tunnel_id = %tunnel_id, reason = reason.as_deref().unwrap_or("closed"), "tunnel closed by relay");
                            self.remove_tunnel(&tunnel_id);
                            self.cancel_tunnel(&tunnel_id);
                            self.emit_event("tunnel.closed", Some(tunnel_id), None, reason);
                        }
                        ServerControl::TunnelCreated {
                            tunnel_id,
                            service,
                            local_port,
                            url,
                        } => {
                            let tunnel = TunnelInfo {
                                id: tunnel_id.clone(),
                                device_id: self.inner.config.device_id.clone(),
                                name: service.clone(),
                                service: service.clone(),
                                local_port,
                                local_destination: format!("127.0.0.1:{local_port}"),
                                access: "private".into(),
                                visibility: "private".into(),
                                url: url.clone(),
                                endpoint: url,
                                host_endpoint: String::new(),
                                state: "online".into(),
                                created_at: rfc3339(SystemTime::now()),
                                ..Default::default()
                            };
                            self.upsert_tunnel(tunnel);
                            self.emit_event("tunnel.created", Some(tunnel_id), Some(service), None);
                        }
                        ServerControl::ServiceRequest {
                            request_id,
                            service,
                            visibility,
                        } => {
                            let svc = self.inner.state.lock().services.get(&service).cloned();
                            let msg = match svc {
                                Some(svc)
                                    if svc.local_port > 0
                                        && (visibility.is_empty() || visibility == "private") =>
                                {
                                    ClientControl::ServiceAck {
                                        request_id,
                                        service: svc.name.clone(),
                                        local_port: svc.local_port,
                                        protocol: if svc.protocol.is_empty() {
                                            "http".into()
                                        } else {
                                            svc.protocol.clone()
                                        },
                                    }
                                }
                                Some(_) => ClientControl::ServiceReject {
                                    request_id,
                                    code: "SERVICE_REJECTED".into(),
                                    message: "Service visibility or policy is not approved.".into(),
                                },
                                None => ClientControl::ServiceReject {
                                    request_id,
                                    code: "SERVICE_NOT_REGISTERED".into(),
                                    message: "Service is not registered on this connector.".into(),
                                },
                            };
                            if ctrl_tx.send(msg).await.is_err() {
                                break Err(Error::WebSocket("control writer stopped".into()));
                            }
                        }
                        ServerControl::Error { code, message } => {
                            tracing::warn!(code = %code, "relay reported an error");
                            self.set_last_error(format!("relay error ({code}): {message}"));
                        }
                    }
                }
                Message::Ping(payload) => {
                    // tungstenite normally queues the pong automatically on the
                    // next write/read; sending an explicit pong is harmless and
                    // keeps the control link responsive while idle.
                    let _ = ctrl_tx.send(ClientControl::Pong { ts: 0 }).await;
                    let _ = payload;
                }
                Message::Pong(_) => {}
                Message::Close(_) => {
                    break Err(Error::WebSocket("relay closed control connection".into()));
                }
                Message::Binary(_) => {
                    break Err(Error::Protocol(
                        "relay sent an unexpected binary control message".into(),
                    ));
                }
                Message::Frame(_) => {}
            }
        };

        conn_cancel.cancel();
        if tokio::time::timeout(Duration::from_secs(1), &mut writer)
            .await
            .is_err()
        {
            writer.abort();
        }
        drop(ctrl_tx);
        loop_result
    }
}

async fn tokio_sleep_or_shutdown(delay: Duration, shutdown: &CancellationToken) {
    tokio::select! {
        _ = shutdown.cancelled() => {}
        _ = tokio::time::sleep(delay) => {}
    }
}

fn validate_tunnel_id(id: &str) -> Result<()> {
    let b = id.as_bytes();
    let base32 = |c: &u8| c.is_ascii_lowercase() || (b'2'..=b'7').contains(c);
    let legacy =
        b.len() == 9 && b[4] == b'-' && b[..4].iter().all(base32) && b[5..].iter().all(base32);
    let current = b.len() == 29 && id.starts_with("tun") && b[3..].iter().all(base32);
    if legacy || current {
        Ok(())
    } else {
        Err(Error::Config("tunnel identifier is invalid".into()))
    }
}

/// Validate locally injected headers and normalize them into owned pairs.
/// Rejects invalid names/values and framing/handshake headers that the
/// forwarding layer manages itself. Duplicate names (case-insensitive) keep
/// the last supplied value.
fn validate_injected_headers(headers: &[(&str, &str)]) -> Result<Vec<HeaderPair>> {
    let mut out: Vec<HeaderPair> = Vec::with_capacity(headers.len());
    for (name, value) in headers {
        let trimmed = name.trim();
        let lower = trimmed.to_ascii_lowercase();
        if trimmed.is_empty() || trimmed != *name {
            return Err(Error::Config(format!(
                "injected header name is invalid: {name:?}"
            )));
        }
        if matches!(
            lower.as_str(),
            "host"
                | "content-length"
                | "transfer-encoding"
                | "connection"
                | "keep-alive"
                | "proxy-connection"
                | "proxy-authenticate"
                | "proxy-authorization"
                | "te"
                | "trailer"
                | "upgrade"
                | "expect"
                | "sec-websocket-key"
                | "sec-websocket-version"
                | "sec-websocket-extensions"
                | "sec-websocket-accept"
        ) {
            return Err(Error::Config(format!(
                "injected header is managed by the connector: {name}"
            )));
        }
        http::header::HeaderName::from_bytes(trimmed.as_bytes())
            .map_err(|_| Error::Config("injected header name is invalid".into()))?;
        http::header::HeaderValue::from_str(value)
            .map_err(|_| Error::Config("injected header value is invalid".into()))?;
        if let Some(existing) = out
            .iter_mut()
            .find(|(n, _)| n.eq_ignore_ascii_case(trimmed))
        {
            existing.1 = (*value).to_string();
        } else {
            out.push((trimmed.to_string(), (*value).to_string()));
        }
    }
    Ok(out)
}

fn validate_service_name(name: &str) -> Result<()> {
    let b = name.as_bytes();
    let valid = (2..=64).contains(&b.len())
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b.iter().all(|c| {
            c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'.' | b'_' | b'-')
        });
    if valid {
        Ok(())
    } else {
        Err(Error::Config("service name is invalid".into()))
    }
}

/// Format a SystemTime as UTC RFC3339 without pulling in a date-time crate.
pub(crate) fn rfc3339(t: SystemTime) -> String {
    let secs = t
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (h, m, s) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    // Howard Hinnant's civil_from_days algorithm.
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let mut y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    if month <= 2 {
        y += 1;
    }
    format!("{y:04}-{month:02}-{d:02}T{h:02}:{m:02}:{s:02}Z")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_tunnel_ids() {
        assert!(validate_tunnel_id("abcd-efgh").is_ok());
        assert!(validate_tunnel_id("tunaaaaaaaaaaaaaaaaaaaaaaaaaa").is_ok());
        assert!(validate_tunnel_id("tunshort").is_err());
        assert!(validate_tunnel_id("../etc/passwd").is_err());
        assert!(validate_tunnel_id("ABCD-EFGH").is_err());
        assert!(validate_tunnel_id("abcd-efg1").is_err());
    }

    #[test]
    fn formats_utc_timestamp() {
        let t = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        assert_eq!(rfc3339(t), "2023-11-14T22:13:20Z");
    }

    #[test]
    fn validates_injected_headers() {
        let ok = validate_injected_headers(&[
            ("X-Aethlon-Gateway", "secret"),
            ("x-aethlon-gateway", "newer"),
            ("Authorization", "Bearer token"),
        ])
        .unwrap();
        assert_eq!(
            ok,
            vec![
                ("X-Aethlon-Gateway".to_string(), "newer".to_string()),
                ("Authorization".to_string(), "Bearer token".to_string()),
            ]
        );
        assert!(validate_injected_headers(&[("Host", "evil")]).is_err());
        assert!(validate_injected_headers(&[("Content-Length", "1")]).is_err());
        assert!(validate_injected_headers(&[("bad name", "x")]).is_err());
        assert!(validate_injected_headers(&[("X-Ok", "bad\r\nvalue")]).is_err());
        assert!(validate_injected_headers(&[]).unwrap().is_empty());
    }
}
