//! Aleph account device linking.
//!
//! The desktop creates a one-time display code (`XXXX-XXXX`) plus a private
//! `claim_secret`, registers the pending request with the Aleph dashboard, and
//! polls for approval. On approval the dashboard returns the relay device
//! credential once; we encrypt it into the global HARU database alongside a
//! per-link random gateway token, then run the Aethlon Connect connector and
//! register the local loopback daemon (`aleph-remote` -> 127.0.0.1:4318).
//!
//! The connector injects `X-Aethlon-Gateway: <gateway_token>` on every request
//! it forwards to the local daemon; `daemon.rs::require_pairing` accepts that
//! header as an alternative to a HARU pairing bearer token. Neither the device
//! credential, the gateway token nor the pending claim secret is ever returned
//! to the frontend or logged.

use std::time::Duration;

use aethlon_connect::{ConnectorConfig, ConnectorHandle};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use lazy_static::lazy_static;
use parking_lot::Mutex;
use rand::Rng;
use rand::RngCore;
use reqwest::redirect::Policy;
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use tauri::AppHandle;
use url::Url;

pub const DAEMON_PORT: u16 = 4318;
pub const SERVICE_NAME: &str = "aleph-remote";
pub const GATEWAY_HEADER: &str = "X-Aethlon-Gateway";
const DEFAULT_DASHBOARD_URL: &str = "https://aleph.aethlon.xyz";
const TRUSTED_DASHBOARD_ORIGINS: &[&str] = &["https://aleph.aethlon.xyz"];
const TRUSTED_RELAY_ORIGINS: &[&str] = &["https://relay.aethlon.xyz"];
const CODE_ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";

#[derive(Clone, Serialize)]
pub struct AethlonPendingLink {
    pub code: String,
    pub expires_at: String,
    pub link_url: String,
}

#[derive(Clone, Serialize)]
pub struct AethlonLinkStatus {
    pub linked: bool,
    pub pending: Option<AethlonPendingLink>,
    pub device_name: Option<String>,
    pub relay_url: Option<String>,
    pub relay_device_id: Option<String>,
    pub dashboard_device_id: Option<String>,
    pub connection: String,
    pub service_registered: bool,
    pub daemon_running: bool,
    pub last_error: Option<String>,
}

#[derive(Clone)]
struct PendingLink {
    code: String,
    claim_secret: String,
    expires_at: String,
    link_url: String,
    device_name: String,
}

#[derive(Clone)]
struct LinkSnapshot {
    connection: String,
    service_registered: bool,
    last_error: Option<String>,
}

impl Default for LinkSnapshot {
    fn default() -> Self {
        Self {
            connection: "disconnected".to_string(),
            service_registered: false,
            last_error: None,
        }
    }
}

#[derive(Default)]
struct LinkRuntime {
    handle: Option<ConnectorHandle>,
    event_task: Option<tokio::task::JoinHandle<()>>,
}

lazy_static! {
    static ref PENDING: Mutex<Option<PendingLink>> = Mutex::new(None);
    static ref SNAPSHOT: Mutex<LinkSnapshot> = Mutex::new(LinkSnapshot::default());
    static ref RUNTIME: tokio::sync::Mutex<LinkRuntime> =
        tokio::sync::Mutex::new(LinkRuntime::default());
}

fn set_snapshot<F: FnOnce(&mut LinkSnapshot)>(f: F) {
    let mut guard = SNAPSHOT.lock();
    f(&mut guard);
}

fn set_last_error(message: Option<String>) {
    set_snapshot(|snapshot| snapshot.last_error = message);
}

fn clear_pending() {
    *PENDING.lock() = None;
}

enum PendingCheck {
    None,
    Live(PendingLink),
    Expired,
}

fn is_expired(expires_at: &str) -> bool {
    chrono::DateTime::parse_from_rfc3339(expires_at.trim())
        .map(|dt| dt.with_timezone(&chrono::Utc) <= chrono::Utc::now())
        .unwrap_or(false)
}

fn check_pending() -> PendingCheck {
    let mut guard = PENDING.lock();
    let Some(pending) = guard.as_ref() else {
        return PendingCheck::None;
    };
    if is_expired(&pending.expires_at) {
        *guard = None;
        return PendingCheck::Expired;
    }
    PendingCheck::Live(pending.clone())
}

/* ------------------------------------------------------------------------- */
/* Secure storage (global HARU database, AES-encrypted secrets)              */
/* ------------------------------------------------------------------------- */

fn db_conn(app: &AppHandle) -> Result<crate::db::DbPooledConn, String> {
    let conn = crate::db::get_global_db_connection(app)?;
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS aethlon_link_state (
           id INTEGER PRIMARY KEY CHECK (id = 1),
           device_id TEXT NOT NULL,
           aleph_user_id TEXT,
           device_name TEXT,
           relay_url TEXT,
           relay_device_id TEXT,
           dashboard_device_id TEXT,
           device_credential_encrypted TEXT,
           gateway_token_encrypted TEXT,
           updated_at_ms INTEGER NOT NULL
         );",
    )
    .map_err(|e| e.to_string())?;
    // Older installs created the table without account binding. Add the
    // column, but leave existing rows NULL so legacy links are refused until
    // the device re-pairs.
    let has_account_column = {
        let mut stmt = conn
            .prepare("PRAGMA table_info(aethlon_link_state)")
            .map_err(|e| e.to_string())?;
        let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
        let mut found = false;
        while let Some(row) = rows.next().map_err(|e| e.to_string())? {
            let name: String = row.get(1).map_err(|e| e.to_string())?;
            if name == "aleph_user_id" {
                found = true;
                break;
            }
        }
        found
    };
    if !has_account_column {
        if let Err(error) = conn.execute(
            "ALTER TABLE aethlon_link_state ADD COLUMN aleph_user_id TEXT",
            [],
        ) {
            if !error
                .to_string()
                .to_ascii_lowercase()
                .contains("duplicate column")
            {
                return Err(error.to_string());
            }
        }
    }
    Ok(conn)
}

fn current_account_id() -> Option<String> {
    crate::aleph_auth::current_user_id()
        .map(|id| id.trim().to_string())
        .filter(|id| {
            !id.is_empty()
                && id.len() <= 256
                && !id
                    .bytes()
                    .any(|byte| byte.is_ascii_control() || byte.is_ascii_whitespace())
        })
}

fn same_account(stored: Option<&str>, current: Option<&str>) -> bool {
    match (
        stored.map(str::trim).filter(|value| !value.is_empty()),
        current.map(str::trim).filter(|value| !value.is_empty()),
    ) {
        (Some(stored), Some(current)) => stored == current,
        _ => false,
    }
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn is_valid_device_id(id: &str) -> bool {
    let mut chars = id.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if id.len() > 128 || !first.is_ascii_alphanumeric() {
        return false;
    }
    chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | ':' | '-'))
}

fn get_or_create_device_id(app: &AppHandle) -> Result<String, String> {
    let conn = db_conn(app)?;
    let existing: Option<String> = conn
        .query_row(
            "SELECT device_id FROM aethlon_link_state WHERE id = 1",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    if let Some(id) = existing {
        if is_valid_device_id(&id) {
            return Ok(id);
        }
    }
    let id = uuid::Uuid::new_v4().to_string();
    conn.execute(
        "INSERT INTO aethlon_link_state (id, device_id, updated_at_ms)
         VALUES (1, ?1, ?2)
         ON CONFLICT(id) DO UPDATE SET
           device_id = excluded.device_id,
           updated_at_ms = excluded.updated_at_ms",
        params![&id, now_ms()],
    )
    .map_err(|e| e.to_string())?;
    Ok(id)
}

struct LinkMeta {
    aleph_user_id: Option<String>,
    device_name: Option<String>,
    relay_url: Option<String>,
    relay_device_id: Option<String>,
    dashboard_device_id: Option<String>,
    has_credential: bool,
}

impl LinkMeta {
    fn linked(&self) -> bool {
        self.has_credential
            && self
                .relay_url
                .as_deref()
                .map(|value| !value.trim().is_empty())
                .unwrap_or(false)
            && self
                .relay_device_id
                .as_deref()
                .map(|value| !value.trim().is_empty())
                .unwrap_or(false)
    }

    fn belongs_to(&self, current_account: Option<&str>) -> bool {
        self.linked()
            && same_account(self.aleph_user_id.as_deref(), current_account)
            && self
                .relay_url
                .as_deref()
                .map(|url| validate_relay_url(url).is_ok())
                .unwrap_or(false)
    }
}

fn load_link_meta(app: &AppHandle) -> Result<Option<LinkMeta>, String> {
    let conn = db_conn(app)?;
    conn.query_row(
        "SELECT aleph_user_id, device_name, relay_url, relay_device_id, dashboard_device_id,
                device_credential_encrypted IS NOT NULL AND device_credential_encrypted != ''
         FROM aethlon_link_state WHERE id = 1",
        [],
        |row| {
            Ok(LinkMeta {
                aleph_user_id: row.get(0)?,
                device_name: row.get(1)?,
                relay_url: row.get(2)?,
                relay_device_id: row.get(3)?,
                dashboard_device_id: row.get(4)?,
                has_credential: row.get::<_, i64>(5)? != 0,
            })
        },
    )
    .optional()
    .map_err(|e| e.to_string())
}

struct LinkedCredentials {
    relay_url: String,
    relay_device_id: String,
    device_credential: String,
    gateway_token: String,
}

/// Device identity + credential for cloud sync calls. Never returns the
/// gateway token or any other secret to the caller beyond the sync auth.
pub(crate) fn linked_sync_auth(app: &AppHandle) -> Result<Option<(String, String)>, String> {
    let Some(credentials) = load_linked_credentials(app)? else {
        return Ok(None);
    };
    Ok(Some((
        credentials.relay_device_id,
        credentials.device_credential,
    )))
}

pub(crate) fn dashboard_base_url() -> String {
    dashboard_url().unwrap_or_else(|_| DEFAULT_DASHBOARD_URL.to_string())
}

fn load_linked_credentials(app: &AppHandle) -> Result<Option<LinkedCredentials>, String> {
    let Some(current_account) = current_account_id() else {
        return Ok(None);
    };
    let conn = db_conn(app)?;
    let row: Option<(
        String,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
    )> = conn
        .query_row(
            "SELECT device_id, aleph_user_id, device_name, relay_url, relay_device_id,
                    dashboard_device_id, device_credential_encrypted, gateway_token_encrypted
             FROM aethlon_link_state WHERE id = 1",
            [],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                    row.get(7)?,
                ))
            },
        )
        .optional()
        .map_err(|e| e.to_string())?;
    let Some((
        _device_id,
        stored_account,
        _device_name,
        relay_url,
        relay_device_id,
        _dashboard_device_id,
        credential_encrypted,
        gateway_token_encrypted,
    )) = row
    else {
        return Ok(None);
    };
    if !same_account(stored_account.as_deref(), Some(current_account.as_str())) {
        // Legacy unbound rows and rows bound to another account stay inert
        // until the device is re-paired.
        return Ok(None);
    }
    let Some(credential_encrypted) = credential_encrypted.filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    let Some(relay_url) = relay_url.filter(|value| !value.trim().is_empty()) else {
        return Ok(None);
    };
    let relay_url = match validate_relay_url(&relay_url) {
        Ok(origin) => origin,
        Err(_) => return Ok(None),
    };
    let Some(relay_device_id) = relay_device_id.filter(|value| !value.trim().is_empty()) else {
        return Ok(None);
    };
    let device_credential = crate::db::decrypt_content(&credential_encrypted)
        .map_err(|_| "The stored Aleph device credential could not be decrypted.".to_string())?;
    let gateway_token = match gateway_token_encrypted.filter(|value| !value.is_empty()) {
        Some(encrypted) => crate::db::decrypt_content(&encrypted)
            .map_err(|_| "The stored Aleph gateway token could not be decrypted.".to_string())?,
        None => {
            // First startup after a link that predates the gateway token:
            // generate and persist one before registering the service.
            let token = new_gateway_token();
            let encrypted = crate::db::encrypt_content(&token);
            let _ = conn.execute(
                "UPDATE aethlon_link_state SET gateway_token_encrypted = ?1, updated_at_ms = ?2
                 WHERE id = 1",
                params![encrypted, now_ms()],
            );
            token
        }
    };
    Ok(Some(LinkedCredentials {
        relay_url,
        relay_device_id,
        device_credential,
        gateway_token,
    }))
}

fn save_link_credentials(
    app: &AppHandle,
    aleph_user_id: &str,
    device_name: &str,
    relay_url: &str,
    relay_device_id: &str,
    dashboard_device_id: Option<&str>,
    device_credential: &str,
    gateway_token: &str,
) -> Result<(), String> {
    let aleph_user_id = aleph_user_id.trim();
    if !same_account(Some(aleph_user_id), current_account_id().as_deref()) {
        return Err("Sign in to Aleph to link this device.".to_string());
    }
    let relay_url = validate_relay_url(relay_url)?;
    let _ = get_or_create_device_id(app)?;
    let conn = db_conn(app)?;
    let credential_encrypted = crate::db::encrypt_content(device_credential);
    let gateway_token_encrypted = crate::db::encrypt_content(gateway_token);
    conn.execute(
        "UPDATE aethlon_link_state
         SET aleph_user_id = ?1,
             device_name = ?2,
             relay_url = ?3,
             relay_device_id = ?4,
             dashboard_device_id = ?5,
             device_credential_encrypted = ?6,
             gateway_token_encrypted = ?7,
             updated_at_ms = ?8
         WHERE id = 1",
        params![
            aleph_user_id,
            device_name,
            relay_url,
            relay_device_id,
            dashboard_device_id,
            credential_encrypted,
            gateway_token_encrypted,
            now_ms(),
        ],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

fn clear_link_credentials(app: &AppHandle) -> Result<(), String> {
    let conn = db_conn(app)?;
    conn.execute(
        "UPDATE aethlon_link_state
         SET aleph_user_id = NULL,
             device_name = NULL,
             relay_url = NULL,
             relay_device_id = NULL,
             dashboard_device_id = NULL,
             device_credential_encrypted = NULL,
             gateway_token_encrypted = NULL,
             updated_at_ms = ?1
         WHERE id = 1",
        params![now_ms()],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// Constant-time byte comparison for the gateway header token. Length is not
/// secret; content equality is checked without an early exit.
pub(crate) fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Validate a forwarded `X-Aethlon-Gateway` token against the stored gateway
/// token. Returns false unless the device is linked and the token matches.
pub fn verify_gateway_token(app: &AppHandle, presented: &str) -> Result<bool, String> {
    let presented = presented.trim();
    if presented.is_empty() {
        return Ok(false);
    }
    // Signed-out sessions and links bound to another (or no) Aleph account
    // must not accept relay-forwarded requests.
    let Some(current_account) = current_account_id() else {
        return Ok(false);
    };
    let conn = db_conn(app)?;
    let row: Option<(Option<String>, Option<String>, Option<String>)> = conn
        .query_row(
            "SELECT aleph_user_id, device_credential_encrypted, gateway_token_encrypted
             FROM aethlon_link_state WHERE id = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    let Some((stored_account, credential_encrypted, gateway_token_encrypted)) = row else {
        return Ok(false);
    };
    if !same_account(stored_account.as_deref(), Some(current_account.as_str())) {
        return Ok(false);
    }
    if credential_encrypted
        .filter(|value| !value.is_empty())
        .is_none()
    {
        return Ok(false);
    }
    let Some(gateway_token_encrypted) = gateway_token_encrypted.filter(|value| !value.is_empty())
    else {
        return Ok(false);
    };
    let stored = crate::db::decrypt_content(&gateway_token_encrypted)
        .map_err(|_| "The stored Aleph gateway token could not be decrypted.".to_string())?;
    if stored.is_empty() {
        return Ok(false);
    }
    Ok(constant_time_eq(stored.as_bytes(), presented.as_bytes()))
}

/* ------------------------------------------------------------------------- */
/* Code / secret generation                                                  */
/* ------------------------------------------------------------------------- */

fn generate_code() -> String {
    let mut rng = rand::thread_rng();
    let mut raw = String::with_capacity(8);
    for _ in 0..8 {
        let index = rng.gen_range(0..CODE_ALPHABET.len());
        raw.push(CODE_ALPHABET[index] as char);
    }
    format!("{}-{}", &raw[..4], &raw[4..])
}

fn random_urlsafe_token(bytes: usize) -> String {
    let mut buffer = vec![0u8; bytes];
    rand::thread_rng().fill_bytes(&mut buffer);
    URL_SAFE_NO_PAD.encode(buffer)
}

fn new_claim_secret() -> String {
    // 32 random bytes -> 43 URL-safe characters (>= 32 chars required).
    random_urlsafe_token(32)
}

fn new_gateway_token() -> String {
    // 32 random bytes -> 43 URL-safe characters.
    random_urlsafe_token(32)
}

/* ------------------------------------------------------------------------- */
/* Dashboard HTTP contract                                                   */
/* ------------------------------------------------------------------------- */

fn allow_loopback_origin() -> bool {
    cfg!(any(debug_assertions, test))
}

fn is_loopback_host(parsed: &Url) -> bool {
    match parsed.host() {
        Some(url::Host::Domain(domain)) => domain.eq_ignore_ascii_case("localhost"),
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

fn validate_trusted_origin(
    raw: &str,
    trusted_origins: &[&str],
    allow_loopback: bool,
) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("The URL origin is empty.".to_string());
    }
    let mut parsed = Url::parse(trimmed).map_err(|_| "The URL origin is invalid.".to_string())?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("The URL origin must not include credentials.".to_string());
    }
    if parsed.query().is_some() || parsed.fragment().is_some() {
        return Err("The URL origin must not include a query or fragment.".to_string());
    }
    if !(parsed.path().is_empty() || parsed.path() == "/") {
        return Err("The URL origin must not include a path.".to_string());
    }
    parsed.set_path("");
    parsed.set_query(None);
    parsed.set_fragment(None);
    let origin = parsed.origin().ascii_serialization();
    if parsed.scheme() == "https" {
        if trusted_origins
            .iter()
            .any(|candidate| candidate.eq_ignore_ascii_case(&origin))
        {
            return Ok(origin);
        }
        return Err("The URL origin is not trusted.".to_string());
    }
    if allow_loopback && parsed.scheme() == "http" && is_loopback_host(&parsed) {
        return Ok(origin);
    }
    Err("The URL must use HTTPS on a trusted origin.".to_string())
}

fn validate_relay_url(raw: &str) -> Result<String, String> {
    validate_trusted_origin(raw, TRUSTED_RELAY_ORIGINS, allow_loopback_origin())
        .map_err(|_| "The Aleph dashboard returned an untrusted relay URL.".to_string())
}

fn dashboard_url() -> Result<String, String> {
    match std::env::var("ALEPH_DASHBOARD_URL") {
        Ok(raw) if !raw.trim().is_empty() => {
            validate_trusted_origin(&raw, TRUSTED_DASHBOARD_ORIGINS, allow_loopback_origin())
                .map_err(|_| {
                    "ALEPH_DASHBOARD_URL must be a trusted HTTPS Aleph dashboard origin."
                        .to_string()
                })
        }
        _ => Ok(DEFAULT_DASHBOARD_URL.to_string()),
    }
}

fn connector_version() -> String {
    std::env::var("AETHLEON_CONNECTOR_VERSION")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty() && value.len() <= 64)
        .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string())
}

fn normalize_device_name(raw: &str) -> String {
    let cleaned: String = raw.chars().filter(|c| !c.is_control()).collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        let hostname = std::env::var("COMPUTERNAME")
            .or_else(|_| std::env::var("HOSTNAME"))
            .unwrap_or_default();
        let fallback = hostname.trim();
        if fallback.is_empty() {
            return "Desktop".to_string();
        }
        return truncate_chars(fallback, 128);
    }
    truncate_chars(trimmed, 128)
}

fn truncate_chars(value: &str, max: usize) -> String {
    if value.chars().count() <= max {
        value.to_string()
    } else {
        value.chars().take(max).collect()
    }
}

fn truncate_error(value: &str) -> String {
    let trimmed = value.trim();
    if trimmed.chars().count() <= 300 {
        trimmed.to_string()
    } else {
        format!("{}…", trimmed.chars().take(300).collect::<String>())
    }
}

fn http_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        // Never follow a redirect with the bearer token or claim secret attached.
        .redirect(Policy::none())
        .timeout(Duration::from_secs(15))
        .connect_timeout(Duration::from_secs(5))
        .user_agent(format!("haru-desktop/{}", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| format!("Could not create the HTTP client: {e}"))
}

fn default_expiry() -> String {
    (chrono::Utc::now() + chrono::Duration::minutes(10))
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

#[derive(Deserialize)]
struct LinkStartResponse {
    #[serde(default)]
    code: Option<String>,
    #[serde(default, rename = "expiresAt", alias = "expires_at")]
    expires_at: Option<String>,
    #[serde(default, rename = "linkUrl", alias = "link_url")]
    link_url: Option<String>,
}

#[derive(Deserialize)]
struct LinkStatusResponse {
    #[serde(default)]
    status: Option<String>,
    #[serde(default, rename = "user_id", alias = "userId")]
    user_id: Option<String>,
    #[serde(default, rename = "expiresAt", alias = "expires_at")]
    expires_at: Option<String>,
    #[serde(default, alias = "deviceId")]
    device_id: Option<String>,
    #[serde(default, rename = "relay_url", alias = "relayUrl")]
    relay_url: Option<String>,
    #[serde(default, rename = "relay_device_id", alias = "relayDeviceId")]
    relay_device_id: Option<String>,
    #[serde(default, rename = "device_credential", alias = "deviceCredential")]
    device_credential: Option<String>,
    #[serde(default, rename = "device_name", alias = "deviceName")]
    device_name: Option<String>,
}

fn extract_error_detail(body: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(body).ok()?;
    let detail = value
        .get("error")
        .or_else(|| value.get("message"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|v| !v.is_empty())?;
    Some(truncate_error(detail))
}

fn map_start_error(status: u16, body: &str) -> String {
    let detail = extract_error_detail(body);
    match status {
        400 => "The Aleph dashboard rejected the linking request (invalid code or device details)."
            .to_string(),
        409 => "That linking code is already in use. Create a new code.".to_string(),
        429 => "Too many linking attempts. Wait a few minutes and try again.".to_string(),
        500..=599 => match detail {
            Some(detail) => format!("The Aleph dashboard had a server error: {detail}"),
            None => "The Aleph dashboard had a server error. Try again in a moment.".to_string(),
        },
        _ => match detail {
            Some(detail) => format!(
                "The Aleph dashboard rejected the linking request (HTTP {status}): {detail}"
            ),
            None => format!("The Aleph dashboard rejected the linking request (HTTP {status})."),
        },
    }
}

fn map_poll_http_error(status: u16, body: &str) -> String {
    let detail = extract_error_detail(body);
    match status {
        500..=599 => match detail {
            Some(detail) => format!("The Aleph dashboard had a server error: {detail}"),
            None => "The Aleph dashboard had a server error. Try again in a moment.".to_string(),
        },
        _ => match detail {
            Some(detail) => format!(
                "The Aleph dashboard could not check the linking request (HTTP {status}): {detail}"
            ),
            None => {
                format!("The Aleph dashboard could not check the linking request (HTTP {status}).")
            }
        },
    }
}

/* ------------------------------------------------------------------------- */
/* Connector lifecycle                                                       */
/* ------------------------------------------------------------------------- */

fn map_connector_status(status: &str) -> &'static str {
    match status {
        "connected" => "connected",
        "connecting" | "starting" => "connecting",
        "reconnecting" => "reconnecting",
        _ => "disconnected",
    }
}

fn normalize_connection(value: &str) -> String {
    match value {
        "connected" => "connected",
        "connecting" => "connecting",
        "reconnecting" => "reconnecting",
        _ => "disconnected",
    }
    .to_string()
}

fn handle_connector_event(
    kind: &str,
    service: Option<&str>,
    connector: &aethlon_connect::Connector,
) {
    match kind {
        "device.connected" => set_snapshot(|snapshot| {
            snapshot.connection = "connected".to_string();
            snapshot.last_error = None;
        }),
        "device.reconnecting" => {
            let status = connector.connection_status();
            let connection = map_connector_status(&status.status).to_string();
            let error = status.last_error.map(|value| truncate_error(&value));
            set_snapshot(|snapshot| {
                snapshot.connection = connection;
                if error.is_some() {
                    snapshot.last_error = error;
                }
            });
        }
        "device.authentication_failed" => set_snapshot(|snapshot| {
            snapshot.connection = "disconnected".to_string();
            snapshot.last_error = Some(
                "The relay rejected this device's credentials. It may have been revoked — unlink and link again."
                    .to_string(),
            );
        }),
        "device.disconnected" => set_snapshot(|snapshot| {
            snapshot.connection = "disconnected".to_string();
        }),
        "service.registered" if service == Some(SERVICE_NAME) => {
            set_snapshot(|snapshot| snapshot.service_registered = true)
        }
        "service.unregistered" if service == Some(SERVICE_NAME) => {
            set_snapshot(|snapshot| snapshot.service_registered = false)
        }
        _ => {}
    }
}

async fn stop_connector_runtime() {
    let mut runtime = RUNTIME.lock().await;
    if let Some(task) = runtime.event_task.take() {
        task.abort();
    }
    if let Some(mut handle) = runtime.handle.take() {
        let _ = tokio::time::timeout(
            Duration::from_secs(5),
            handle.unregister_service(SERVICE_NAME),
        )
        .await;
        handle.shutdown().await;
    }
    set_snapshot(|snapshot| {
        snapshot.connection = "disconnected".to_string();
        snapshot.service_registered = false;
    });
}

async fn start_connector_runtime(
    app: &AppHandle,
    relay_url: &str,
    relay_device_id: &str,
    device_credential: &str,
    gateway_token: &str,
) -> Result<(), String> {
    let current_account = current_account_id();
    let meta = load_link_meta(app)?;
    if !meta
        .as_ref()
        .map(|meta| meta.belongs_to(current_account.as_deref()))
        .unwrap_or(false)
    {
        return Err("Sign in to Aleph with the linked account to connect this device.".to_string());
    }
    let relay_url = validate_relay_url(relay_url)?;
    // The account flow is loopback-only: never enable LAN exposure here.
    crate::network::daemon::start_daemon_server(app.clone(), DAEMON_PORT, false)
        .await
        .map_err(|e| format!("The local remote daemon failed to start: {e}"))?;

    stop_connector_runtime().await;
    set_snapshot(|snapshot| {
        snapshot.connection = "connecting".to_string();
        snapshot.service_registered = false;
        snapshot.last_error = None;
    });

    let config = ConnectorConfig::new(&relay_url, relay_device_id, device_credential)
        .map_err(|e| format!("Invalid relay credentials: {e}"))?;
    let handle = ConnectorHandle::connect(config)
        .await
        .map_err(|e| format!("Could not start the Aleph connector: {e}"))?;

    let status_connector = handle.connector().clone();
    let mut events = handle.subscribe_events();
    let event_task = tokio::spawn(async move {
        loop {
            match events.recv().await {
                Ok(event) => {
                    handle_connector_event(
                        &event.kind,
                        event.service.as_deref(),
                        &status_connector,
                    );
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    });

    {
        let mut runtime = RUNTIME.lock().await;
        runtime.handle = Some(handle);
        runtime.event_task = Some(event_task);
    }

    let register_result: Result<(), String> = {
        let runtime = RUNTIME.lock().await;
        match runtime.handle.as_ref() {
            Some(handle) => handle
                .register_service_with_headers(
                    SERVICE_NAME,
                    DAEMON_PORT,
                    "http+sse",
                    "private",
                    &[(GATEWAY_HEADER, gateway_token)],
                )
                .await
                .map(|_| ())
                .map_err(|e| e.to_string()),
            None => Err(
                "The Aleph connector stopped before the service could be registered.".to_string(),
            ),
        }
    };

    match register_result {
        Ok(()) => {
            set_snapshot(|snapshot| snapshot.service_registered = true);
            Ok(())
        }
        Err(error) => {
            let message = format!(
                "Could not register the remote service with the relay: {}",
                truncate_error(&error)
            );
            set_snapshot(|snapshot| {
                snapshot.service_registered = false;
                snapshot.last_error = Some(message.clone());
            });
            Err(message)
        }
    }
}

fn build_status(app: &AppHandle) -> Result<AethlonLinkStatus, String> {
    let current_account = current_account_id();
    let meta = load_link_meta(app)?;
    let linked = meta
        .as_ref()
        .map(|meta| meta.belongs_to(current_account.as_deref()))
        .unwrap_or(false);
    let stored_but_inert = !linked
        && meta.as_ref().map(LinkMeta::linked).unwrap_or(false)
        && current_account.is_some();

    let pending_full = match check_pending() {
        PendingCheck::None => None,
        PendingCheck::Expired => {
            set_last_error(Some(
                "The linking code expired. Create a new code.".to_string(),
            ));
            None
        }
        PendingCheck::Live(pending) => Some(pending),
    };
    let pending = pending_full.as_ref().map(|pending| AethlonPendingLink {
        code: pending.code.clone(),
        expires_at: pending.expires_at.clone(),
        link_url: pending.link_url.clone(),
    });

    let snapshot = SNAPSHOT.lock().clone();
    let daemon_running = crate::network::daemon::daemon_status_json(app)
        .ok()
        .and_then(|value| value.get("running").and_then(|v| v.as_bool()))
        .unwrap_or(false);

    let device_name = meta
        .as_ref()
        .and_then(|meta| meta.device_name.clone())
        .filter(|value| !value.trim().is_empty())
        .or_else(|| {
            pending_full
                .as_ref()
                .map(|pending| pending.device_name.clone())
        });

    let (relay_url, relay_device_id, dashboard_device_id) = if linked {
        (
            meta.as_ref()
                .and_then(|meta| meta.relay_url.clone())
                .filter(|value| !value.trim().is_empty()),
            meta.as_ref()
                .and_then(|meta| meta.relay_device_id.clone())
                .filter(|value| !value.trim().is_empty()),
            meta.as_ref()
                .and_then(|meta| meta.dashboard_device_id.clone())
                .filter(|value| !value.trim().is_empty()),
        )
    } else {
        (None, None, None)
    };

    let connection = if linked {
        normalize_connection(&snapshot.connection)
    } else {
        "disconnected".to_string()
    };
    let last_error = if stored_but_inert {
        Some(
            "This device link is not bound to your signed-in Aleph account. Unlink and link again."
                .to_string(),
        )
    } else {
        snapshot.last_error
    };

    Ok(AethlonLinkStatus {
        linked,
        pending,
        device_name,
        relay_url,
        relay_device_id,
        dashboard_device_id,
        connection,
        service_registered: linked && snapshot.service_registered,
        daemon_running,
        last_error,
    })
}

/* ------------------------------------------------------------------------- */
/* Startup hook                                                              */
/* ------------------------------------------------------------------------- */

/// Called from the Tauri setup hook. Non-blocking: spawns a background task
/// that reconnects a previously linked device (daemon + connector + service).
pub fn init(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        if let Err(error) = get_or_create_device_id(&app) {
            tracing::warn!(error = %error, "aleph link: could not persist device id");
        }
        let meta = match load_link_meta(&app) {
            Ok(meta) => meta,
            Err(error) => {
                tracing::warn!(error = %error, "aleph link: could not read stored link state");
                return;
            }
        };
        let Some(meta) = meta else {
            return;
        };
        if !meta.linked() {
            return;
        }
        let current_account = current_account_id();
        if !meta.belongs_to(current_account.as_deref()) {
            tracing::warn!(
                "aleph link: stored link is not bound to the signed-in Aleph account; re-pair required"
            );
            return;
        }
        let credentials = match load_linked_credentials(&app) {
            Ok(Some(credentials)) => credentials,
            Ok(None) => return,
            Err(error) => {
                set_last_error(Some(error.clone()));
                tracing::warn!(error = %error, "aleph link: stored credentials could not be loaded");
                return;
            }
        };
        match start_connector_runtime(
            &app,
            &credentials.relay_url,
            &credentials.relay_device_id,
            &credentials.device_credential,
            &credentials.gateway_token,
        )
        .await
        {
            Ok(()) => tracing::info!("aleph link: linked device connector started"),
            Err(error) => {
                set_last_error(Some(error.clone()));
                tracing::warn!(error = %error, "aleph link: startup failed");
            }
        }
    });
}

/// Stop the relay connector when the native Aleph session signs out. Stored
/// link credentials and device identity are left intact so a later sign-in by
/// the same account can reconnect without re-pairing.
pub fn suspend_for_logout() {
    clear_pending();
    set_snapshot(|snapshot| {
        snapshot.connection = "disconnected".to_string();
        snapshot.service_registered = false;
    });
    crate::LINK_STARTED.store(false, std::sync::atomic::Ordering::Release);
    tauri::async_runtime::spawn(async {
        stop_connector_runtime().await;
    });
}

/* ------------------------------------------------------------------------- */
/* Tauri commands                                                            */
/* ------------------------------------------------------------------------- */

#[tauri::command]
pub async fn aethlon_link_begin(
    app: AppHandle,
    device_name: String,
) -> Result<AethlonPendingLink, String> {
    if current_account_id().is_none() {
        let message = "Sign in to Aleph to link this device.".to_string();
        set_last_error(Some(message.clone()));
        return Err(message);
    }
    let device_name = normalize_device_name(&device_name);
    clear_pending();
    set_last_error(None);

    let device_id = get_or_create_device_id(&app)?;
    let code = generate_code();
    let claim_secret = new_claim_secret();
    let dashboard = dashboard_url().map_err(|message| {
        set_last_error(Some(message.clone()));
        message
    })?;
    let start_url = format!("{dashboard}/api/devices/link/start");
    let client = http_client()?;

    let payload = serde_json::json!({
        "code": &code,
        "claim_secret": &claim_secret,
        "device_id": &device_id,
        "device_name": &device_name,
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "connector_version": connector_version(),
    });

    let response = client
        .post(&start_url)
        .json(&payload)
        .send()
        .await
        .map_err(|error| {
            let message = format!("Could not reach the Aleph dashboard: {error}");
            set_last_error(Some(message.clone()));
            message
        })?;
    let http_status = response.status();
    let body = response.text().await.unwrap_or_default();
    if !http_status.is_success() {
        let message = map_start_error(http_status.as_u16(), &body);
        set_last_error(Some(message.clone()));
        return Err(message);
    }

    let parsed: LinkStartResponse = serde_json::from_str(&body).map_err(|_| {
        let message =
            "The Aleph dashboard returned an unexpected response while creating the linking code."
                .to_string();
        set_last_error(Some(message.clone()));
        message
    })?;
    let display_code = parsed
        .code
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| code.clone());
    let expires_at = parsed
        .expires_at
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(default_expiry);
    let link_url = parsed
        .link_url
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| format!("{dashboard}/link?code={display_code}"));

    *PENDING.lock() = Some(PendingLink {
        code: display_code.clone(),
        claim_secret,
        expires_at: expires_at.clone(),
        link_url: link_url.clone(),
        device_name,
    });

    Ok(AethlonPendingLink {
        code: display_code,
        expires_at,
        link_url,
    })
}

#[tauri::command]
pub async fn aethlon_link_poll(app: AppHandle) -> Result<AethlonLinkStatus, String> {
    let Some(current_account) = current_account_id() else {
        let message = "Sign in to Aleph to continue linking this device.".to_string();
        set_last_error(Some(message.clone()));
        return Err(message);
    };
    let pending = match check_pending() {
        PendingCheck::Expired => {
            let message = "The linking code expired. Create a new code.".to_string();
            set_last_error(Some(message.clone()));
            return Err(message);
        }
        PendingCheck::Live(pending) => pending,
        PendingCheck::None => {
            let status = build_status(&app)?;
            if status.linked {
                return Ok(status);
            }
            return Err("No linking request is pending. Create a new code.".to_string());
        }
    };

    let dashboard = dashboard_url().map_err(|message| {
        set_last_error(Some(message.clone()));
        message
    })?;
    let access_token = crate::aleph_auth::access_token(&app)
        .await
        .map_err(|message| {
            set_last_error(Some(message.clone()));
            message
        })?;
    let status_url = format!("{dashboard}/api/devices/link/status");
    let client = http_client()?;
    let response = client
        .post(&status_url)
        .bearer_auth(&access_token)
        .json(&serde_json::json!({
            "code": &pending.code,
            "claim_secret": &pending.claim_secret,
        }))
        .send()
        .await
        .map_err(|error| {
            let message = format!("Could not reach the Aleph dashboard: {error}");
            set_last_error(Some(message.clone()));
            message
        })?;
    let http_status = response.status();
    let body = response.text().await.unwrap_or_default();

    match http_status.as_u16() {
        401 => {
            clear_pending();
            let message = "Your Aleph session is no longer valid. Sign in again.".to_string();
            set_last_error(Some(message.clone()));
            return Err(message);
        }
        403 => {
            clear_pending();
            let message =
                "The linking request could not be verified or belongs to a different Aleph account. Create a new code and try again."
                    .to_string();
            set_last_error(Some(message.clone()));
            return Err(message);
        }
        404 => {
            clear_pending();
            let message = "This linking code is no longer valid. Create a new code.".to_string();
            set_last_error(Some(message.clone()));
            return Err(message);
        }
        429 => {
            let message = "Too many link status checks. Wait a moment and try again.".to_string();
            set_last_error(Some(message.clone()));
            return Err(message);
        }
        _ if !http_status.is_success() => {
            let message = map_poll_http_error(http_status.as_u16(), &body);
            set_last_error(Some(message.clone()));
            return Err(message);
        }
        _ => {}
    }

    let parsed: LinkStatusResponse = serde_json::from_str(&body).map_err(|_| {
        let message =
            "The Aleph dashboard returned an unexpected response while checking the link."
                .to_string();
        set_last_error(Some(message.clone()));
        message
    })?;
    let state = parsed.status.unwrap_or_default().to_ascii_lowercase();
    match state.as_str() {
        "pending" => {
            if let Some(expires_at) = parsed.expires_at.filter(|value| !value.trim().is_empty()) {
                if let Some(active) = PENDING.lock().as_mut() {
                    active.expires_at = expires_at;
                }
            }
            build_status(&app)
        }
        "approved" => {
            let approved_user_id = parsed
                .user_id
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty())
                .ok_or_else(|| {
                    clear_pending();
                    let message = "The Aleph dashboard approved a legacy link that is not bound to an Aleph account. Create a new code and link again."
                        .to_string();
                    set_last_error(Some(message.clone()));
                    message
                })?;
            if approved_user_id != current_account
                || current_account_id().as_deref() != Some(approved_user_id.as_str())
            {
                clear_pending();
                let message = "The approved link belongs to a different Aleph account. Create a new code and try again."
                    .to_string();
                set_last_error(Some(message.clone()));
                return Err(message);
            }
            let relay_url = parsed
                .relay_url
                .filter(|value| !value.trim().is_empty())
                .ok_or_else(|| {
                    clear_pending();
                    let message =
                        "The Aleph dashboard approved the link but did not return a relay URL."
                            .to_string();
                    set_last_error(Some(message.clone()));
                    message
                })?;
            let relay_url = validate_relay_url(&relay_url).map_err(|message| {
                clear_pending();
                set_last_error(Some(message.clone()));
                message
            })?;
            let relay_device_id = parsed
                .relay_device_id
                .filter(|value| !value.trim().is_empty())
                .ok_or_else(|| {
                    clear_pending();
                    let message = "The Aleph dashboard approved the link but did not return a relay device id."
                        .to_string();
                    set_last_error(Some(message.clone()));
                    message
                })?;
            let device_credential = parsed
                .device_credential
                .filter(|value| !value.trim().is_empty())
                .ok_or_else(|| {
                    clear_pending();
                    let message = "The Aleph dashboard approved the link but did not return a device credential."
                        .to_string();
                    set_last_error(Some(message.clone()));
                    message
                })?;
            let dashboard_device_id = parsed.device_id.filter(|value| !value.trim().is_empty());
            let device_name = parsed
                .device_name
                .filter(|value| !value.trim().is_empty())
                .unwrap_or_else(|| pending.device_name.clone());
            let gateway_token = new_gateway_token();

            save_link_credentials(
                &app,
                &approved_user_id,
                &device_name,
                &relay_url,
                &relay_device_id,
                dashboard_device_id.as_deref(),
                &device_credential,
                &gateway_token,
            )
            .map_err(|message| {
                clear_pending();
                set_last_error(Some(message.clone()));
                message
            })?;
            clear_pending();

            if let Err(error) = start_connector_runtime(
                &app,
                &relay_url,
                &relay_device_id,
                &device_credential,
                &gateway_token,
            )
            .await
            {
                set_last_error(Some(error));
            } else {
                set_last_error(None);
            }
            build_status(&app)
        }
        "claimed" => {
            clear_pending();
            let message = "This linking request was already consumed. If this device did not finish linking, revoke it in the Aleph dashboard and create a new code."
                .to_string();
            set_last_error(Some(message.clone()));
            Err(message)
        }
        "denied" => {
            clear_pending();
            let message = "The linking request was denied in the Aleph dashboard.".to_string();
            set_last_error(Some(message.clone()));
            Err(message)
        }
        "expired" => {
            clear_pending();
            let message = "The linking code expired. Create a new code.".to_string();
            set_last_error(Some(message.clone()));
            Err(message)
        }
        "invalid" => {
            clear_pending();
            let message = "This linking code is no longer valid. Create a new code.".to_string();
            set_last_error(Some(message.clone()));
            Err(message)
        }
        _ => {
            let message = "The Aleph dashboard returned an unknown link status.".to_string();
            set_last_error(Some(message.clone()));
            Err(message)
        }
    }
}

#[tauri::command]
pub fn aethlon_link_status(app: AppHandle) -> Result<AethlonLinkStatus, String> {
    build_status(&app)
}

#[tauri::command]
pub async fn aethlon_link_cancel(app: AppHandle) -> Result<(), String> {
    let _ = app;
    clear_pending();
    Ok(())
}

#[tauri::command]
pub async fn aethlon_unlink(app: AppHandle) -> Result<(), String> {
    stop_connector_runtime().await;
    clear_pending();
    clear_link_credentials(&app)?;
    set_snapshot(|snapshot| *snapshot = LinkSnapshot::default());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_codes_use_the_unambiguous_alphabet() {
        for _ in 0..100 {
            let code = generate_code();
            assert_eq!(code.len(), 9);
            assert_eq!(&code[4..5], "-");
            for ch in code.chars().filter(|ch| *ch != '-') {
                assert!(
                    CODE_ALPHABET.contains(&(ch as u8)),
                    "unexpected code character {ch}"
                );
            }
            assert!(!code.contains('I') && !code.contains('O') && !code.contains('0'));
        }
    }

    #[test]
    fn claim_secret_and_gateway_token_are_long_and_random() {
        let first = new_claim_secret();
        let second = new_claim_secret();
        assert!(first.len() >= 32);
        assert!(second.len() >= 32);
        assert_ne!(first, second);
        let token = new_gateway_token();
        assert!(token.len() >= 32);
        assert_ne!(token, first);
    }

    #[test]
    fn constant_time_eq_compares_content_without_panicking() {
        assert!(constant_time_eq(b"same-token", b"same-token"));
        assert!(!constant_time_eq(b"same-token", b"diff-token"));
        assert!(!constant_time_eq(b"short", b"longer"));
        assert!(!constant_time_eq(b"", b"x"));
        assert!(constant_time_eq(b"", b""));
    }

    #[test]
    fn device_id_validation_matches_the_dashboard_pattern() {
        assert!(is_valid_device_id("550e8400-e29b-41d4-a716-446655440000"));
        assert!(is_valid_device_id("a"));
        assert!(is_valid_device_id("A1._:-z"));
        assert!(!is_valid_device_id(""));
        assert!(!is_valid_device_id("-leading-dash"));
        assert!(!is_valid_device_id("has space"));
        assert!(!is_valid_device_id(&"a".repeat(129)));
    }

    #[test]
    fn connector_status_mapping_stays_in_the_four_ui_states() {
        assert_eq!(map_connector_status("connected"), "connected");
        assert_eq!(map_connector_status("starting"), "connecting");
        assert_eq!(map_connector_status("connecting"), "connecting");
        assert_eq!(map_connector_status("reconnecting"), "reconnecting");
        assert_eq!(
            map_connector_status("authentication_failed"),
            "disconnected"
        );
        assert_eq!(map_connector_status("stopped"), "disconnected");
        assert_eq!(normalize_connection("weird"), "disconnected");
    }

    #[test]
    fn trusted_origins_require_https_and_allowlisted_hosts() {
        assert_eq!(
            validate_trusted_origin(
                "https://aleph.aethlon.xyz/",
                TRUSTED_DASHBOARD_ORIGINS,
                false
            )
            .unwrap(),
            "https://aleph.aethlon.xyz"
        );
        assert_eq!(
            validate_trusted_origin(
                "https://aleph.aethlon.xyz",
                TRUSTED_DASHBOARD_ORIGINS,
                false
            )
            .unwrap(),
            "https://aleph.aethlon.xyz"
        );
        assert_eq!(
            validate_trusted_origin("https://relay.aethlon.xyz/", TRUSTED_RELAY_ORIGINS, false)
                .unwrap(),
            "https://relay.aethlon.xyz"
        );

        for rejected in [
            "http://aleph.aethlon.xyz",
            "https://evil.example",
            "https://aleph.aethlon.xyz.evil.example",
            "https://user:pass@aleph.aethlon.xyz",
            "https://aleph.aethlon.xyz/prefix",
            "https://aleph.aethlon.xyz/?next=https://evil.example",
            "https://aleph.aethlon.xyz/#fragment",
        ] {
            assert!(
                validate_trusted_origin(rejected, TRUSTED_DASHBOARD_ORIGINS, false).is_err(),
                "unexpectedly accepted {rejected}"
            );
        }
        assert!(
            validate_trusted_origin("https://evil.example", TRUSTED_RELAY_ORIGINS, false).is_err()
        );
    }

    #[test]
    fn debug_loopback_origin_is_limited_to_loopback_hosts() {
        assert_eq!(
            validate_trusted_origin("http://127.0.0.1:3000/", TRUSTED_DASHBOARD_ORIGINS, true)
                .unwrap(),
            "http://127.0.0.1:3000"
        );
        assert_eq!(
            validate_trusted_origin("http://localhost:3000", TRUSTED_DASHBOARD_ORIGINS, true)
                .unwrap(),
            "http://localhost:3000"
        );
        for rejected in [
            "http://10.0.0.5:3000",
            "http://127.0.0.1.evil.example:3000",
            "https://evil.example",
        ] {
            assert!(
                validate_trusted_origin(rejected, TRUSTED_DASHBOARD_ORIGINS, true).is_err(),
                "unexpectedly accepted {rejected}"
            );
        }
    }

    #[test]
    fn legacy_unbound_and_cross_account_links_are_not_active() {
        let mut meta = LinkMeta {
            aleph_user_id: None,
            device_name: Some("Desktop".to_string()),
            relay_url: Some("https://relay.aethlon.xyz".to_string()),
            relay_device_id: Some("relay-device-1".to_string()),
            dashboard_device_id: Some("dash-1".to_string()),
            has_credential: true,
        };
        assert!(meta.linked());
        assert!(!meta.belongs_to(Some("user-a")));
        assert!(!meta.belongs_to(None));

        meta.aleph_user_id = Some("user-a".to_string());
        assert!(meta.belongs_to(Some("user-a")));
        assert!(!meta.belongs_to(Some("user-b")));
        assert!(!meta.belongs_to(None));

        meta.relay_url = Some("http://relay.aethlon.xyz".to_string());
        assert!(!meta.belongs_to(Some("user-a")));
    }
}
