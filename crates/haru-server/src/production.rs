//! Production hardening for the standalone `serve` daemon.
//!
//! Everything here is pure and unit-tested: configuration validation (fail
//! fast, never silently fall back), the fixed-window rate limiter, the
//! idempotency store, request-path confinement, SSE replay filtering, and
//! secret redaction for error surfaces. `main.rs` wires these into the HTTP
//! layer; this module owns the policy values and their env parsing.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::TaskEvent;

pub(crate) const MIN_TOKEN_LEN: usize = 16;
pub(crate) const MAX_IDEMPOTENCY_KEY_LEN: usize = 128;
pub(crate) const MAX_GOAL_CHARS: usize = 100_000;

/// Production limits and feature gates for `serve` mode. Standalone `run` /
/// `runner` modes use [`ProdSettings::standalone_default`] (no listener, so
/// HTTP-facing limits do not apply).
#[derive(Debug, Clone)]
pub(crate) struct ProdSettings {
    /// Explicit loopback-only development mode with no bearer token. Only
    /// settable together with a loopback bind (see `validate_token`).
    pub allow_anonymous_dev: bool,
    pub body_limit_bytes: usize,
    pub max_active_tasks: usize,
    pub max_stored_tasks: usize,
    pub retention_secs: i64,
    pub shutdown_grace_secs: u64,
    /// Requests per minute per peer. `0` disables the limiter.
    pub rate_limit_per_min: u32,
    /// Exact CORS origins. Empty means no cross-origin browser access.
    pub cors_origins: Vec<String>,
    /// Canonical roots a task `dir` must live under. Empty = legacy
    /// behaviour (any existing directory); production must set this.
    pub allowed_dirs: Vec<PathBuf>,
    pub max_artifact_bytes: usize,
    pub max_diff_bytes: usize,
    /// Per-request wall clock for ordinary HTTP routes. SSE streams and the
    /// streaming model proxy are exempt (they are long-lived by design).
    pub request_timeout_secs: u64,
    /// Upstream model call timeout (headers *and* streamed body).
    pub provider_timeout_secs: u64,
    /// Retained events per task in memory. Older events are evicted from the
    /// front; SSE clients that ask for an evicted id get a `resync` event.
    pub max_events_per_task: usize,
    /// Concurrent queued/running orchestrations.
    pub max_active_orchestrations: usize,
}

impl ProdSettings {
    pub(crate) fn standalone_default() -> Self {
        Self {
            allow_anonymous_dev: false,
            body_limit_bytes: 1_048_576,
            max_active_tasks: 8,
            max_stored_tasks: 100,
            retention_secs: 86_400,
            shutdown_grace_secs: 20,
            rate_limit_per_min: 120,
            cors_origins: Vec::new(),
            allowed_dirs: Vec::new(),
            max_artifact_bytes: 16 * 1024 * 1024,
            max_diff_bytes: 16 * 1024 * 1024,
            request_timeout_secs: 120,
            provider_timeout_secs: 600,
            max_events_per_task: 10_000,
            max_active_orchestrations: 4,
        }
    }

    /// Parse and validate every `HARU_*` production knob. Any malformed or
    /// out-of-range value is a startup error -- never a silent fallback
    /// (the previous server silently used port 8080 for a bad `HARU_PORT`).
    pub(crate) fn load_from_env(allow_anonymous_dev: bool) -> Result<Self, String> {
        let bounded = |name: &str, default: u64, min: u64, max: u64| -> Result<u64, String> {
            parse_bounded(name, std::env::var(name).ok().as_deref(), default, min, max)
        };
        Ok(Self {
            allow_anonymous_dev,
            body_limit_bytes: bounded("HARU_MAX_BODY_BYTES", 1_048_576, 16_384, 16_777_216)?
                as usize,
            max_active_tasks: bounded("HARU_MAX_CONCURRENT_TASKS", 8, 1, 64)? as usize,
            max_stored_tasks: bounded("HARU_MAX_STORED_TASKS", 100, 1, 10_000)? as usize,
            retention_secs: bounded("HARU_TASK_RETENTION_SECS", 86_400, 60, 2_592_000)? as i64,
            shutdown_grace_secs: bounded("HARU_SHUTDOWN_GRACE_SECS", 20, 0, 120)?,
            rate_limit_per_min: bounded("HARU_RATE_LIMIT_PER_MIN", 120, 0, 100_000)? as u32,
            cors_origins: parse_cors_origins(std::env::var("HARU_CORS_ORIGINS").ok().as_deref())?,
            allowed_dirs: parse_allowed_dirs(std::env::var("HARU_ALLOWED_DIRS").ok().as_deref())?,
            max_artifact_bytes: bounded(
                "HARU_MAX_ARTIFACT_BYTES",
                16 * 1024 * 1024,
                1_024,
                256 * 1024 * 1024,
            )? as usize,
            max_diff_bytes: bounded(
                "HARU_MAX_DIFF_BYTES",
                16 * 1024 * 1024,
                1_024,
                256 * 1024 * 1024,
            )? as usize,
            request_timeout_secs: bounded("HARU_REQUEST_TIMEOUT_SECS", 120, 1, 3_600)?,
            provider_timeout_secs: bounded("HARU_PROVIDER_TIMEOUT_SECS", 600, 10, 3_600)?,
            max_events_per_task: bounded("HARU_MAX_EVENTS_PER_TASK", 10_000, 100, 1_000_000)?
                as usize,
            max_active_orchestrations: bounded("HARU_MAX_ACTIVE_ORCHESTRATIONS", 4, 1, 64)?
                as usize,
        })
    }
}

pub(crate) fn env_truthy_value(raw: Option<&str>) -> bool {
    matches!(
        raw.map(str::trim),
        Some("1" | "true" | "TRUE" | "yes" | "YES")
    )
}

/// Parse a bounded integer env value. Present-but-invalid is an error.
pub(crate) fn parse_bounded(
    name: &str,
    raw: Option<&str>,
    default: u64,
    min: u64,
    max: u64,
) -> Result<u64, String> {
    let Some(raw) = raw.map(str::trim).filter(|v| !v.is_empty()) else {
        return Ok(default);
    };
    let value: u64 = raw
        .parse()
        .map_err(|_| format!("{name} must be an integer, got '{raw}'"))?;
    if !(min..=max).contains(&value) {
        return Err(format!(
            "{name} must be between {min} and {max}, got {value}"
        ));
    }
    Ok(value)
}

/// Resolve the API token. Returns `(token, allow_anonymous_dev)`.
///
/// Production rule: a token of at least [`MIN_TOKEN_LEN`] characters is
/// mandatory. The single exception is an explicit development bind:
/// `HARU_ALLOW_DEV_NO_AUTH=1` together with a loopback address. A
/// non-loopback bind without a token always fails fast.
pub(crate) fn validate_token(
    raw: Option<String>,
    bind: SocketAddr,
    dev_flag: Option<&str>,
) -> Result<(String, bool), String> {
    let token = raw.unwrap_or_default();
    let token = token.trim().to_string();
    if !token.is_empty() {
        if token.len() < MIN_TOKEN_LEN {
            return Err(format!(
                "HARU_API_TOKEN must be at least {MIN_TOKEN_LEN} characters"
            ));
        }
        return Ok((token, false));
    }
    if env_truthy_value(dev_flag) {
        if bind.ip().is_loopback() {
            return Ok((String::new(), true));
        }
        return Err("HARU_ALLOW_DEV_NO_AUTH=1 only works with a loopback bind; \
             refusing to start unauthenticated on a non-loopback address"
            .to_string());
    }
    Err("HARU_API_TOKEN is required (at least 16 characters). \
         For local development only, bind 127.0.0.1 and set HARU_ALLOW_DEV_NO_AUTH=1."
        .to_string())
}

pub(crate) fn validate_admin_token(raw: Option<String>) -> Result<Option<String>, String> {
    let Some(raw) = raw else { return Ok(None) };
    let token = raw.trim().to_string();
    if token.is_empty() {
        return Ok(None);
    }
    if token.len() < MIN_TOKEN_LEN {
        return Err(format!(
            "HARU_ADMIN_TOKEN must be at least {MIN_TOKEN_LEN} characters"
        ));
    }
    Ok(Some(token))
}

/// Parse `HARU_BIND_ADDR` + `HARU_PORT` into a socket address.
///
/// `HARU_BIND_ADDR` is an IP literal (`127.0.0.1`, `0.0.0.0`, `::1`) or a
/// full `host:port` / `[ipv6]:port`. `localhost` maps to `127.0.0.1`. An
/// invalid port is an error -- it never silently becomes 8080.
pub(crate) fn parse_bind_addr(
    bind_addr: &str,
    port_raw: Option<&str>,
) -> Result<SocketAddr, String> {
    let bind_addr = bind_addr.trim();
    if bind_addr.is_empty() {
        return Err("HARU_BIND_ADDR must not be empty".to_string());
    }
    if bind_addr.contains(':') {
        return bind_addr.parse::<SocketAddr>().map_err(|error| {
            format!("invalid HARU_BIND_ADDR '{bind_addr}': {error} (use host:port or [ipv6]:port)")
        });
    }
    let host = if bind_addr == "localhost" {
        "127.0.0.1"
    } else {
        bind_addr
    };
    let port = match port_raw.map(str::trim).filter(|v| !v.is_empty()) {
        Some(raw) => {
            let port: u16 = raw
                .parse()
                .map_err(|_| format!("HARU_PORT must be an integer 1-65535, got '{raw}'"))?;
            if port == 0 {
                return Err("HARU_PORT must not be 0".to_string());
            }
            port
        }
        None => 8080,
    };
    format!("{host}:{port}")
        .parse::<SocketAddr>()
        .map_err(|error| {
            format!("invalid HARU_BIND_ADDR '{bind_addr}': {error} (IP literal required)")
        })
}

/// Parse `HARU_CORS_ORIGINS` (comma separated). `*` is rejected: a
/// credential-bearing daemon must never use a permissive CORS policy.
pub(crate) fn parse_cors_origins(raw: Option<&str>) -> Result<Vec<String>, String> {
    let Some(raw) = raw else {
        return Ok(Vec::new());
    };
    let mut origins = Vec::new();
    for part in raw.split(',') {
        let part = part.trim().trim_end_matches('/');
        if part.is_empty() {
            continue;
        }
        if part == "*" {
            return Err(
                "HARU_CORS_ORIGINS must not contain '*': list exact origins, or leave unset to deny cross-origin requests"
                    .to_string(),
            );
        }
        if !(part.starts_with("http://") || part.starts_with("https://")) {
            return Err(format!(
                "HARU_CORS_ORIGINS entry '{part}' must start with http:// or https://"
            ));
        }
        if part.contains('@') {
            return Err(format!(
                "HARU_CORS_ORIGINS entry '{part}' must not contain credentials"
            ));
        }
        if !origins.iter().any(|o: &String| o == part) {
            origins.push(part.to_string());
        }
    }
    Ok(origins)
}

/// Parse `HARU_ALLOWED_DIRS` (comma separated canonical roots).
pub(crate) fn parse_allowed_dirs(raw: Option<&str>) -> Result<Vec<PathBuf>, String> {
    let Some(raw) = raw else {
        return Ok(Vec::new());
    };
    let mut dirs = Vec::new();
    for part in raw.split(',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let canonical = Path::new(part)
            .canonicalize()
            .map_err(|error| format!("HARU_ALLOWED_DIRS entry '{part}': {error}"))?;
        if !canonical.is_dir() {
            return Err(format!(
                "HARU_ALLOWED_DIRS entry '{part}' is not a directory"
            ));
        }
        if !dirs.iter().any(|d: &PathBuf| d == &canonical) {
            dirs.push(canonical);
        }
    }
    Ok(dirs)
}

/// True when `canonical` is inside one of the allowed roots. An empty
/// allowlist preserves the legacy behaviour (any existing directory) --
/// production deployments must set `HARU_ALLOWED_DIRS`.
pub(crate) fn dir_within_allowed(canonical: &Path, allowed: &[PathBuf]) -> bool {
    allowed.is_empty() || allowed.iter().any(|root| canonical.starts_with(root))
}

/// Shared HTTP client with explicit timeouts (the gateway proxy previously
/// built an unbounded `Client::new()` per request). The total timeout covers a
/// streamed model body, so it is the provider knob, not the HTTP request knob.
pub(crate) fn http_client(provider_timeout_secs: u64) -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(provider_timeout_secs))
        .connect_timeout(Duration::from_secs(10))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
}

/// Atomically write `contents` to `path`, owner-only on Unix (0600) and with
/// an fsync before the rename. Used for the task snapshot, the model key
/// store, the encryption key and the profile: a crash must never leave a
/// half-written snapshot, and a shared volume must not expose another user's
/// keys.
pub(crate) fn write_private_file(path: &Path, contents: &[u8]) -> std::io::Result<()> {
    use std::io::Write;

    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent)?;
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| "haru-state".to_string());
    let tmp = parent.join(format!(".{file_name}.tmp-{}", uuid::Uuid::new_v4()));
    let result = (|| -> std::io::Result<()> {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&tmp)?;
        file.write_all(contents)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&tmp, path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

pub(crate) fn is_terminal(status: &str) -> bool {
    matches!(status, "completed" | "failed" | "cancelled")
}

pub(crate) fn is_active(status: &str) -> bool {
    matches!(status, "queued" | "running")
}

// ---------------------------------------------------------------------------
// Rate limiting (fixed window, per key). In-process only: behind a proxy
// every peer may look identical, so this is a backstop, not edge control.
// ---------------------------------------------------------------------------

pub(crate) struct RateLimiter {
    limit_per_min: u32,
    inner: Mutex<HashMap<String, (i64, u32)>>,
}

impl RateLimiter {
    pub(crate) fn new(limit_per_min: u32) -> Self {
        Self {
            limit_per_min,
            inner: Mutex::new(HashMap::new()),
        }
    }

    /// Record one attempt for `key` at `now_ms`; false when over the limit.
    pub(crate) fn allow(&self, key: &str, now_ms: i64) -> bool {
        if self.limit_per_min == 0 {
            return true;
        }
        let window = now_ms.div_euclid(60_000);
        let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if inner.len() > 1024 {
            inner.retain(|_, (w, _)| *w == window);
        }
        let entry = inner.entry(key.to_string()).or_insert((window, 0));
        if entry.0 != window {
            *entry = (window, 0);
        }
        if entry.1 >= self.limit_per_min {
            return false;
        }
        entry.1 += 1;
        true
    }
}

// ---------------------------------------------------------------------------
// Idempotency. A key replayed with the same request fingerprint returns the
// original task; the same key with a different fingerprint is a conflict.
// Records expire with the task retention window and are persisted with the
// task snapshot so a restart does not lose them.
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct IdemRecord {
    pub task_id: String,
    pub fingerprint: String,
    pub created_at_ms: i64,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum IdemLookup {
    Replay(String),
    Conflict,
    Miss,
}

pub(crate) struct IdempotencyStore {
    inner: Mutex<HashMap<String, IdemRecord>>,
}

impl Default for IdempotencyStore {
    fn default() -> Self {
        Self::new()
    }
}

impl IdempotencyStore {
    pub(crate) fn new() -> Self {
        Self {
            inner: Mutex::new(HashMap::new()),
        }
    }

    pub(crate) fn lookup(
        &self,
        key: &str,
        fingerprint: &str,
        now_ms: i64,
        ttl_ms: i64,
    ) -> IdemLookup {
        let inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        match inner.get(key) {
            Some(record) if now_ms - record.created_at_ms <= ttl_ms => {
                if record.fingerprint == fingerprint {
                    IdemLookup::Replay(record.task_id.clone())
                } else {
                    IdemLookup::Conflict
                }
            }
            _ => IdemLookup::Miss,
        }
    }

    pub(crate) fn record(&self, key: &str, task_id: &str, fingerprint: String, now_ms: i64) {
        self.inner.lock().unwrap_or_else(|p| p.into_inner()).insert(
            key.to_string(),
            IdemRecord {
                task_id: task_id.to_string(),
                fingerprint,
                created_at_ms: now_ms,
            },
        );
    }

    pub(crate) fn prune_expired(&self, now_ms: i64, ttl_ms: i64) {
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .retain(|_, record| now_ms - record.created_at_ms <= ttl_ms);
    }

    pub(crate) fn remove_for_task(&self, task_id: &str) {
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .retain(|_, record| record.task_id != task_id);
    }

    pub(crate) fn snapshot(&self) -> Vec<(String, IdemRecord)> {
        let inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        inner.iter().map(|(k, v)| (k.clone(), v.clone())).collect()
    }

    pub(crate) fn restore(&self, records: Vec<(String, IdemRecord)>) {
        let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        for (key, record) in records {
            inner.insert(key, record);
        }
    }
}

pub(crate) fn validate_idempotency_key(key: &str) -> Result<(), String> {
    if key.is_empty() || key.len() > MAX_IDEMPOTENCY_KEY_LEN {
        return Err(format!(
            "idempotency key must be 1-{MAX_IDEMPOTENCY_KEY_LEN} characters"
        ));
    }
    if !key
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':' | '.'))
    {
        return Err(
            "idempotency key may only contain letters, digits, '-', '_', ':' and '.'".to_string(),
        );
    }
    Ok(())
}

/// Stable FNV-1a fingerprint over the request-defining fields.
pub(crate) fn fingerprint(parts: &[&str]) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for part in parts {
        for byte in part.as_bytes() {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        hash ^= 0xff;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

// ---------------------------------------------------------------------------
// Redaction and SSE replay helpers.
// ---------------------------------------------------------------------------

/// Remove configured secrets and bearer/query tokens from text that is
/// about to reach a client or a log line.
pub(crate) fn redact_secrets(text: &str, secrets: &[&str]) -> String {
    let mut out = text.to_string();
    let mut ordered: Vec<&str> = secrets.iter().copied().filter(|s| s.len() >= 4).collect();
    ordered.sort_by_key(|s| std::cmp::Reverse(s.len()));
    for secret in ordered {
        out = out.replace(secret, "[redacted]");
    }
    out = redact_delimited(&out, "Bearer ");
    out = redact_delimited(&out, "bearer ");
    out = redact_query_token(&out);
    out
}

fn redact_delimited(text: &str, marker: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(idx) = rest.find(marker) {
        let after = idx + marker.len();
        out.push_str(&rest[..after]);
        let token_end = rest[after..]
            .find(|c: char| c.is_whitespace() || c == '"' || c == '\'' || c == ',')
            .map(|o| after + o)
            .unwrap_or(rest.len());
        out.push_str("[redacted]");
        rest = &rest[token_end..];
    }
    out.push_str(rest);
    out
}

fn redact_query_token(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(idx) = rest.find("token=") {
        let after = idx + "token=".len();
        out.push_str(&rest[..after]);
        let token_end = rest[after..]
            .find(|c: char| c.is_whitespace() || c == '&' || c == '"' || c == '\'')
            .map(|o| after + o)
            .unwrap_or(rest.len());
        if token_end > after {
            out.push_str("[redacted]");
        }
        rest = &rest[token_end..];
    }
    out.push_str(rest);
    out
}

pub(crate) fn parse_last_event_id(raw: Option<&str>) -> Option<u64> {
    raw.and_then(|v| v.trim().parse::<u64>().ok())
}

/// True when the client's `Last-Event-ID` is older than the oldest event still
/// retained, so a plain replay would silently skip events. The caller emits a
/// `resync` event instead and the client refetches the task.
pub(crate) fn resync_needed(oldest_seq: Option<u64>, last_id: Option<u64>) -> bool {
    match (oldest_seq, last_id) {
        (Some(oldest), Some(last)) => last.saturating_add(1) < oldest,
        _ => false,
    }
}

/// History events strictly after `last_id` (the unit of `Last-Event-ID`).
pub(crate) fn history_after<'a>(
    events: impl IntoIterator<Item = &'a TaskEvent>,
    last_id: Option<u64>,
) -> Vec<TaskEvent> {
    events
        .into_iter()
        .filter(|event| last_id.map_or(true, |id| event.seq > id))
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{now_ms, TaskEvent};

    fn loopback() -> SocketAddr {
        "127.0.0.1:8080".parse().unwrap()
    }

    fn public() -> SocketAddr {
        "0.0.0.0:8080".parse().unwrap()
    }

    #[test]
    fn token_is_mandatory_without_the_dev_exception() {
        assert!(validate_token(None, loopback(), None).is_err());
        assert!(validate_token(Some(String::new()), loopback(), None).is_err());
        assert!(validate_token(Some("short".into()), loopback(), None).is_err());
        assert!(validate_token(None, public(), None).is_err());
    }

    #[test]
    fn dev_exception_requires_loopback_and_the_flag() {
        let (token, anon) = validate_token(None, loopback(), Some("1")).expect("dev loopback");
        assert!(token.is_empty() && anon);
        assert!(validate_token(None, loopback(), Some("0")).is_err());
        assert!(validate_token(None, public(), Some("1")).is_err());
        let (token, anon) = validate_token(
            Some("a-very-long-token-value".into()),
            loopback(),
            Some("1"),
        )
        .expect("real token wins");
        assert_eq!(token, "a-very-long-token-value");
        assert!(!anon);
    }

    #[test]
    fn admin_token_length_is_validated_when_present() {
        assert!(validate_admin_token(None).unwrap().is_none());
        assert!(validate_admin_token(Some("   ".into())).unwrap().is_none());
        assert!(validate_admin_token(Some("short".into())).is_err());
        assert!(validate_admin_token(Some("a-very-long-token-value".into())).is_ok());
    }

    #[test]
    fn bind_parsing_never_falls_back_silently() {
        assert_eq!(
            parse_bind_addr("127.0.0.1", Some("9090"))
                .unwrap()
                .to_string(),
            "127.0.0.1:9090"
        );
        assert_eq!(
            parse_bind_addr("localhost", None).unwrap().to_string(),
            "127.0.0.1:8080"
        );
        assert_eq!(
            parse_bind_addr("0.0.0.0:7070", Some("1"))
                .unwrap()
                .to_string(),
            "0.0.0.0:7070"
        );
        assert!(parse_bind_addr("127.0.0.1", Some("not-a-port")).is_err());
        assert!(parse_bind_addr("127.0.0.1", Some("0")).is_err());
        assert!(parse_bind_addr("127.0.0.1", Some("70000")).is_err());
        assert!(parse_bind_addr("", None).is_err());
        assert!(parse_bind_addr("::1", None).is_err());
    }

    #[test]
    fn bounded_env_parsing_rejects_garbage_and_out_of_range() {
        assert_eq!(parse_bounded("X", None, 5, 1, 10).unwrap(), 5);
        assert_eq!(parse_bounded("X", Some("7"), 5, 1, 10).unwrap(), 7);
        assert!(parse_bounded("X", Some("abc"), 5, 1, 10).is_err());
        assert!(parse_bounded("X", Some("11"), 5, 1, 10).is_err());
        assert!(parse_bounded("X", Some("-1"), 5, 1, 10).is_err());
    }

    #[test]
    fn cors_rejects_wildcards_and_credentials() {
        assert!(parse_cors_origins(None).unwrap().is_empty());
        assert_eq!(
            parse_cors_origins(Some("https://app.example.com, https://x.test/"))
                .unwrap()
                .len(),
            2
        );
        assert!(parse_cors_origins(Some("*")).is_err());
        assert!(parse_cors_origins(Some("https://user:pw@example.com")).is_err());
        assert!(parse_cors_origins(Some("example.com")).is_err());
    }

    #[test]
    fn rate_limiter_enforces_the_window_and_resets() {
        let limiter = RateLimiter::new(2);
        assert!(limiter.allow("1.2.3.4", 0));
        assert!(limiter.allow("1.2.3.4", 1_000));
        assert!(!limiter.allow("1.2.3.4", 2_000));
        assert!(limiter.allow("5.6.7.8", 2_000));
        assert!(limiter.allow("1.2.3.4", 61_000));
        let disabled = RateLimiter::new(0);
        for _ in 0..10 {
            assert!(disabled.allow("anyone", now_ms()));
        }
    }

    #[test]
    fn idempotency_replays_conflicts_and_expires() {
        let store = IdempotencyStore::new();
        let fp = fingerprint(&["pr", "goal", "/repo"]);
        assert_eq!(store.lookup("k1", &fp, 1_000, 60_000), IdemLookup::Miss);
        store.record("k1", "task-1", fp.clone(), 1_000);
        assert_eq!(
            store.lookup("k1", &fp, 2_000, 60_000),
            IdemLookup::Replay("task-1".into())
        );
        assert_eq!(
            store.lookup("k1", "different", 2_000, 60_000),
            IdemLookup::Conflict
        );
        assert_eq!(store.lookup("k1", &fp, 1_000_000, 60_000), IdemLookup::Miss);
        store.record("k2", "task-2", fp.clone(), 1_000);
        store.remove_for_task("task-2");
        assert_eq!(store.lookup("k2", &fp, 2_000, 60_000), IdemLookup::Miss);
        assert!(validate_idempotency_key("pr-1842-head").is_ok());
        assert!(validate_idempotency_key("has space").is_err());
        assert!(validate_idempotency_key(&"x".repeat(200)).is_err());
        assert_ne!(fingerprint(&["pr", "goal"]), fingerprint(&["pr", "other"]));
    }

    #[test]
    fn redaction_removes_secrets_and_bearer_tokens() {
        let text = "failed for Bearer abcdefghij with key sk-live-12345678 in ?token=zzz999 token=sk-live-12345678";
        let out = redact_secrets(text, &["sk-live-12345678"]);
        assert!(!out.contains("abcdefghij"), "bearer token leaked: {out}");
        assert!(!out.contains("sk-live-12345678"), "secret leaked: {out}");
        assert!(!out.contains("zzz999"), "query token leaked: {out}");
        assert!(out.contains("[redacted]"));
    }

    #[test]
    fn history_filtering_honours_last_event_id() {
        let events: Vec<TaskEvent> = (1..=4)
            .map(|seq| TaskEvent {
                seq,
                kind: "status".into(),
                message: format!("m{seq}"),
                at_ms: seq as i64,
            })
            .collect();
        assert_eq!(history_after(events.iter(), None).len(), 4);
        let tail = history_after(events.iter(), Some(2));
        assert_eq!(tail.len(), 2);
        assert_eq!(tail[0].seq, 3);
        assert!(history_after(events.iter(), Some(99)).is_empty());
        assert_eq!(parse_last_event_id(Some("42")), Some(42));
        assert_eq!(parse_last_event_id(Some("junk")), None);
    }

    #[test]
    fn resync_is_only_needed_for_an_evicted_last_event_id() {
        // Retained history starts at 10: a client at 9 is exactly caught up.
        assert!(!resync_needed(Some(10), Some(9)));
        assert!(!resync_needed(Some(10), Some(12)));
        assert!(!resync_needed(Some(10), None));
        assert!(!resync_needed(None, Some(3)));
        // 8 or older missed at least one evicted event.
        assert!(resync_needed(Some(10), Some(8)));
        assert!(resync_needed(Some(10), Some(0)));
    }

    #[test]
    fn private_files_are_written_atomically() {
        let dir = std::env::temp_dir().join(format!("haru-private-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.json");
        write_private_file(&path, b"{\"a\":1}").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{\"a\":1}");
        // A rewrite replaces the content and leaves no temp file behind.
        write_private_file(&path, b"{\"a\":2}").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{\"a\":2}");
        let leftovers = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().contains(".tmp-"))
            .count();
        assert_eq!(leftovers, 0);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "state files must be owner-only");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn allowed_dirs_confine_canonical_paths() {
        // Callers pass canonicalized paths (no `..` components), so the
        // component-wise prefix check is exact.
        let allowed = std::env::temp_dir().join("haru-allowed-root");
        assert!(dir_within_allowed(&allowed, &[]));
        assert!(dir_within_allowed(&allowed, std::slice::from_ref(&allowed)));
        assert!(dir_within_allowed(
            &allowed.join("project"),
            std::slice::from_ref(&allowed)
        ));
        let outside = std::env::temp_dir().join("haru-elsewhere");
        assert!(!dir_within_allowed(
            &outside,
            std::slice::from_ref(&allowed)
        ));
        let sibling_prefix = std::env::temp_dir().join("haru-allowed-root-evil");
        assert!(!dir_within_allowed(
            &sibling_prefix,
            std::slice::from_ref(&allowed)
        ));
    }

    #[test]
    fn loads_defaults_without_env() {
        // Env mutation is intentionally avoided: load_from_env reads
        // the ambient environment, which in this test process has no HARU_*
        // production knobs set by the harness.
        let settings = ProdSettings::load_from_env(false).expect("defaults load");
        assert!(settings.body_limit_bytes >= 16_384);
        assert!(settings.max_active_tasks >= 1);
    }
}
