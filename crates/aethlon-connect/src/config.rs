//! Credentials, local state, paths and runtime connector configuration.

use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use url::Url;

use crate::error::{Error, Result};
use crate::protocol::TunnelInfo;

pub const DEFAULT_IPC_PORT: u16 = 47_831;
pub const DEFAULT_HEARTBEAT_MS: u64 = 15_000;
pub const MAX_STREAM_MESSAGE: usize = 1 << 20;

/// Persistent device credentials returned by enrollment.
#[derive(Clone, Serialize, Deserialize)]
pub struct Credentials {
    pub relay_url: String,
    pub device_id: String,
    pub credential: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_name: Option<String>,
}

impl fmt::Debug for Credentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Credentials")
            .field("relay_url", &self.relay_url)
            .field("device_id", &self.device_id)
            .field("credential", &"[redacted]")
            .finish()
    }
}

/// Local cache of the relay's authoritative tunnel list. It lets the daemon
/// report tunnels while disconnected; a hello snapshot replaces it.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct LocalState {
    #[serde(default)]
    pub tunnels: Vec<TunnelInfo>,
}

/// Runtime configuration for the reusable connector library.
#[derive(Clone)]
pub struct ConnectorConfig {
    /// Normalized relay origin, e.g. `https://relay.aethlon.xyz`.
    pub relay_url: String,
    pub device_id: String,
    pub credential: String,
    pub connector_version: String,
    pub heartbeat_interval: Duration,
    pub connect_timeout: Duration,
    pub local_connect_timeout: Duration,
    pub max_concurrent_streams: usize,
    pub max_message_size: usize,
    /// Optional path used to persist the tunnel snapshot.
    pub state_file: Option<PathBuf>,
}

impl fmt::Debug for ConnectorConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConnectorConfig")
            .field("relay_url", &self.relay_url)
            .field("device_id", &self.device_id)
            .field("credential", &"[redacted]")
            .field("max_concurrent_streams", &self.max_concurrent_streams)
            .finish()
    }
}

impl ConnectorConfig {
    /// Build a configuration from explicit device credentials.
    pub fn new(relay_url: &str, device_id: &str, credential: &str) -> Result<Self> {
        let relay_url = normalize_relay_url(relay_url)?;
        if device_id.is_empty() || credential.is_empty() {
            return Err(Error::Config(
                "device_id and credential are required; run `aethlon-connect login`".into(),
            ));
        }
        Ok(Self {
            relay_url,
            device_id: device_id.to_string(),
            credential: credential.to_string(),
            connector_version: env!("CARGO_PKG_VERSION").to_string(),
            heartbeat_interval: Duration::from_millis(DEFAULT_HEARTBEAT_MS),
            connect_timeout: Duration::from_secs(10),
            local_connect_timeout: Duration::from_secs(5),
            max_concurrent_streams: 64,
            max_message_size: MAX_STREAM_MESSAGE,
            state_file: None,
        })
    }

    /// Build a configuration from stored credentials and the default state path.
    pub fn from_credentials(creds: &Credentials) -> Result<Self> {
        let mut cfg = Self::new(&creds.relay_url, &creds.device_id, &creds.credential)?;
        cfg.state_file = Some(state_path()?);
        Ok(cfg)
    }

    /// Convert the relay origin to a WebSocket URL for the given path.
    pub fn ws_url(&self, path: &str) -> Result<String> {
        relay_ws_url(&self.relay_url, path)
    }

    pub fn http_url(&self, path: &str) -> Result<String> {
        relay_http_url(&self.relay_url, path)
    }
}

/// Validate and normalize a relay origin. A relay URL must be an http(s) origin
/// without credentials, query, fragment or a base path.
pub fn normalize_relay_url(raw: &str) -> Result<String> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return Err(Error::Config("relay URL is required".into()));
    }
    let url =
        Url::parse(trimmed).map_err(|e| Error::Config(format!("relay URL is invalid: {e}")))?;
    if url.scheme() != "http" && url.scheme() != "https" {
        return Err(Error::Config(
            "relay URL must use https:// (or http:// for local testing)".into(),
        ));
    }
    if url.host_str().is_none() {
        return Err(Error::Config("relay URL must include a host".into()));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(Error::Config(
            "relay URL must not contain credentials".into(),
        ));
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err(Error::Config(
            "relay URL must not contain a query or fragment".into(),
        ));
    }
    if url.path() != "/" && !url.path().is_empty() {
        return Err(Error::Config(
            "relay URL must be an origin without a path".into(),
        ));
    }
    Ok(url.origin().ascii_serialization())
}

fn relay_http_url(base: &str, path: &str) -> Result<String> {
    let origin = normalize_relay_url(base)?;
    if !path.starts_with('/') {
        return Err(Error::Config("relay path must start with '/'".into()));
    }
    Ok(format!("{origin}{path}"))
}

fn relay_ws_url(base: &str, path: &str) -> Result<String> {
    let origin = normalize_relay_url(base)?;
    if !path.starts_with('/') {
        return Err(Error::Config("relay path must start with '/'".into()));
    }
    let ws_origin = if let Some(rest) = origin.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = origin.strip_prefix("http://") {
        format!("ws://{rest}")
    } else {
        return Err(Error::Config("relay URL has an unsupported scheme".into()));
    };
    Ok(format!("{ws_origin}{path}"))
}

/// Daemon IPC endpoint information stored with restrictive permissions.
#[derive(Clone, Serialize, Deserialize)]
pub struct DaemonInfo {
    pub port: u16,
    pub token: String,
    pub pid: u32,
    pub version: String,
}

impl fmt::Debug for DaemonInfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DaemonInfo")
            .field("port", &self.port)
            .field("token", &"[redacted]")
            .field("pid", &self.pid)
            .finish()
    }
}

/// Base configuration/state directory (`AETHLON_CONNECT_CONFIG_DIR` overrides).
pub fn config_dir() -> Result<PathBuf> {
    if let Some(dir) = std::env::var_os("AETHLON_CONNECT_CONFIG_DIR") {
        if !dir.is_empty() {
            return Ok(PathBuf::from(dir));
        }
    }
    #[cfg(windows)]
    {
        if let Some(appdata) = std::env::var_os("APPDATA") {
            return Ok(PathBuf::from(appdata).join("aethlon-connect"));
        }
    }
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
        if !xdg.is_empty() {
            return Ok(PathBuf::from(xdg).join("aethlon-connect"));
        }
    }
    if let Some(home) = std::env::var_os("HOME") {
        return Ok(PathBuf::from(home).join(".config").join("aethlon-connect"));
    }
    Err(Error::Config(
        "could not determine a configuration directory; set AETHLON_CONNECT_CONFIG_DIR".into(),
    ))
}

pub fn credentials_path() -> Result<PathBuf> {
    Ok(config_dir()?.join("credentials.json"))
}

pub fn state_path() -> Result<PathBuf> {
    Ok(config_dir()?.join("state.json"))
}

pub fn daemon_path() -> Result<PathBuf> {
    Ok(config_dir()?.join("daemon.json"))
}

pub fn load_credentials() -> Result<Credentials> {
    let path = credentials_path()?;
    let bytes = fs::read(&path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            Error::Config("not logged in; run `aethlon-connect login` first".into())
        } else {
            Error::Io(format!("read {}: {e}", path.display()))
        }
    })?;
    let creds: Credentials = serde_json::from_slice(&bytes)
        .map_err(|e| Error::Config(format!("credentials file is invalid: {e}")))?;
    Ok(creds)
}

pub fn save_credentials(creds: &Credentials) -> Result<()> {
    let path = credentials_path()?;
    let bytes = serde_json::to_vec_pretty(creds)?;
    write_secure_atomic(&path, &bytes)
}

pub fn delete_credentials() -> Result<()> {
    remove_secure(&credentials_path()?)
}

pub fn load_state(path: &Path) -> LocalState {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_default(),
        Err(_) => LocalState::default(),
    }
}

pub fn save_state(path: &Path, state: &LocalState) -> Result<()> {
    let bytes = serde_json::to_vec_pretty(state)?;
    write_secure_atomic(path, &bytes)
}

pub fn load_daemon_info() -> Result<DaemonInfo> {
    let path = daemon_path()?;
    let bytes = fs::read(&path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            Error::NotRunning
        } else {
            Error::Io(format!("read {}: {e}", path.display()))
        }
    })?;
    serde_json::from_slice(&bytes).map_err(|_| Error::NotRunning)
}

pub fn save_daemon_info(info: &DaemonInfo) -> Result<()> {
    let bytes = serde_json::to_vec_pretty(info)?;
    write_secure_atomic(&daemon_path()?, &bytes)
}

pub fn remove_daemon_info() -> Result<()> {
    remove_secure(&daemon_path()?)
}

/// Ensure a directory exists with 0700 permissions on Unix.
pub fn ensure_private_dir(dir: &Path) -> Result<()> {
    fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

/// Atomically write a private file (0600 on Unix) using a same-directory temp
/// file and rename. Parent directories are created with 0700 on Unix.
pub fn write_secure_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| Error::Config("file path has no parent directory".into()))?;
    ensure_private_dir(parent)?;
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp = parent.join(format!(
        ".{}.{}.{}.tmp",
        path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("aethlon"),
        std::process::id(),
        nanos
    ));
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(&tmp)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600))?;
    }
    fs::rename(&tmp, path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

/// Best-effort secure removal: overwrite with zeros, then unlink.
pub fn remove_secure(path: &Path) -> Result<()> {
    match fs::metadata(path) {
        Ok(meta) => {
            if let Ok(mut f) = OpenOptions::new().write(true).open(path) {
                let zeros = vec![0u8; (meta.len() as usize).min(64 * 1024)];
                let mut remaining = meta.len() as usize;
                while remaining > 0 {
                    let n = remaining.min(zeros.len());
                    if f.write_all(&zeros[..n]).is_err() {
                        break;
                    }
                    remaining -= n;
                }
                let _ = f.sync_all();
            }
            fs::remove_file(path)?;
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(Error::Io(format!("remove {}: {e}", path.display()))),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_relay_urls() {
        assert_eq!(
            normalize_relay_url("https://relay.aethlon.xyz/").unwrap(),
            "https://relay.aethlon.xyz"
        );
        assert_eq!(
            normalize_relay_url("http://127.0.0.1:8080").unwrap(),
            "http://127.0.0.1:8080"
        );
        assert!(normalize_relay_url("https://user:pass@relay.example").is_err());
        assert!(normalize_relay_url("ftp://relay.example").is_err());
        assert!(normalize_relay_url("https://relay.example/base").is_err());
    }

    #[test]
    fn builds_websocket_urls() {
        assert_eq!(
            relay_ws_url("https://relay.aethlon.xyz", "/v1/connect").unwrap(),
            "wss://relay.aethlon.xyz/v1/connect"
        );
        assert_eq!(
            relay_ws_url("http://127.0.0.1:8080/", "/v1/stream").unwrap(),
            "ws://127.0.0.1:8080/v1/stream"
        );
    }

    #[test]
    fn credentials_debug_redacts_secret() {
        let c = Credentials {
            relay_url: "https://relay.example".into(),
            device_id: "dev_x".into(),
            credential: "acd_supersecret".into(),
            device_name: None,
        };
        let text = format!("{c:?}");
        assert!(!text.contains("acd_supersecret"));
        assert!(text.contains("redacted"));
    }
}
