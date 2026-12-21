//! Mandatory desktop Aleph account sign-in.
//!
//! This is the native Aleph account session, separate from remote pairing
//! (`network::aethlon_link`) and from every model-provider credential. It talks
//! directly to Supabase Auth (GoTrue) over HTTPS with email and password; there
//! is no relay and no external harness.
//!
//! ## Configuration (compile-time / build env)
//!
//! The Supabase project URL and publishable key are read at build time, in this
//! order:
//!
//! - URL: `ALEPH_SUPABASE_URL`, then `NEXT_PUBLIC_SUPABASE_URL`, then the
//!   Aleph dashboard project default.
//! - Publishable key: `ALEPH_SUPABASE_PUBLISHABLE_KEY`, then
//!   `NEXT_PUBLIC_SUPABASE_PUBLISHABLE_KEY`, then
//!   `NEXT_PUBLIC_SUPABASE_ANON_KEY`, then the Aleph dashboard publishable-key
//!   default.
//!
//! Secure defaults: the URL must be HTTPS with no credentials, query, fragment
//! or path; the key must be non-empty and is rejected if it looks like a
//! service-role/secret key (`sb_secret_*`, a JWT whose `role` is
//! `service_role`, or text containing `service_role`). An explicit bad build
//! override fails closed rather than silently falling back. The service secret
//! is never accepted or embedded here.
//!
//! ## Storage and session rules
//!
//! - Only the refresh token is persisted, encrypted with the existing native
//!   database crypto (`crate::db::encrypt_content` / `decrypt_content`) in the
//!   global HARU database table `aleph_auth_session` (separate from remote
//!   pairing). Access tokens are never written to disk, returned to the
//!   webview, or logged; they live only in native memory.
//! - Sign-in verifies the new access token with `GET /auth/v1/user` before the
//!   session is accepted. Refresh rotates the encrypted refresh token before
//!   validating the new access token with `GET /auth/v1/user`.
//! - An expired access token is refreshed before use; a rejected/revoked
//!   refresh token clears the local session. Network or storage failures fail
//!   closed: the token is not handed out and the in-memory session is marked
//!   unvalidated, so [`is_authenticated`] returns `false`.
//! - All session-mutating operations are serialized through one async mutex,
//!   so concurrent `access_token` calls perform at most one refresh and a
//!   sign-out cannot race a refresh into restoring a session.
//! - Errors are static, safe messages. Server bodies, URLs, tokens, passwords
//!   and email addresses never appear in an error or log line.
//! - The HTTP client disables redirects and uses bounded timeouts and response
//!   sizes.

use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use base64::engine::general_purpose::{STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD};
use base64::Engine as _;
use haru_host::async_trait;
use lazy_static::lazy_static;
use parking_lot::Mutex;
use reqwest::redirect::Policy;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::AppHandle;
use tokio::sync::Mutex as AsyncMutex;
use url::Url;

/// Default project URL: the same Supabase project as
/// `../Aleph/dashboard/lib/supabase/config.ts`.
const DEFAULT_SUPABASE_URL: &str = "https://hspxioksdzphytkortfo.supabase.co";
/// Public publishable key for that project. This is client-safe; the service
/// secret is deliberately not present anywhere in this module.
const DEFAULT_SUPABASE_PUBLISHABLE_KEY: &str = "sb_publishable_herFKqN_iqDK6cB9BOo9-Q_ZhhCUg9Z";

const SESSION_TABLE: &str = "aleph_auth_session";
const HTTP_TIMEOUT: Duration = Duration::from_secs(15);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const REVOKE_TIMEOUT: Duration = Duration::from_secs(4);
const VALIDATION_TTL: Duration = Duration::from_secs(60);
/// Maximum age of the last successful `getUser` validation that the
/// synchronous IPC gate (`is_authenticated` / `current_user_id`) will trust.
/// This is longer than `VALIDATION_TTL` so a UI heartbeat calling
/// `aleph_auth_status` can refresh validation in time, but still bounded: a
/// session that is never revalidated stops passing the gate.
const GATE_FRESHNESS: Duration = Duration::from_secs(5 * 60);
const REFRESH_MARGIN_MS: i64 = 60 * 1000;
const MAX_TOKEN_BYTES: usize = 16 * 1024;
const MAX_RESPONSE_BYTES: usize = 512 * 1024;
const MAX_EMAIL_BYTES: usize = 320;
const MAX_PASSWORD_BYTES: usize = 1024;

/// What the webview is allowed to see. Serializes as
/// `{"userId": string|null, "email": string|null}`; the access and refresh
/// tokens are never part of this type.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AlephAuthStatus {
    #[serde(rename = "userId")]
    pub user_id: Option<String>,
    pub email: Option<String>,
}

impl AlephAuthStatus {
    fn signed_out() -> Self {
        Self {
            user_id: None,
            email: None,
        }
    }
}

/// Internal, static error vocabulary. Every variant maps to a fixed message so
/// server responses and request data can never leak through an error string.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AuthError {
    NotConfigured,
    NotSignedIn,
    InvalidInput,
    InvalidCredentials,
    RateLimited,
    Unavailable,
    SessionExpired,
    Unauthorized,
    InvalidResponse,
    Storage,
    Internal,
    AccountMismatch,
    Cancelled,
}

impl AuthError {
    fn message(self) -> &'static str {
        match self {
            Self::NotConfigured => "Aleph sign-in is not configured.",
            Self::NotSignedIn => "Sign in to Aleph to continue.",
            Self::InvalidInput => "Enter your email and password.",
            Self::InvalidCredentials => "Incorrect email or password.",
            Self::RateLimited => "Too many attempts. Try again later.",
            Self::Unavailable => "Aleph sign-in is unavailable right now.",
            Self::SessionExpired => "Your Aleph session has expired. Sign in again.",
            Self::Unauthorized => "Your Aleph session is no longer valid. Sign in again.",
            Self::InvalidResponse => "Aleph sign-in returned an unexpected response.",
            Self::Storage => "Could not access the Aleph session store.",
            Self::Internal => "Aleph sign-in failed.",
            Self::AccountMismatch => {
                "Sign out of the current Aleph account before signing in to another."
            }
            Self::Cancelled => "Aleph sign-in was interrupted. Try again.",
        }
    }

    fn public(self) -> String {
        self.message().to_string()
    }
}

/* ------------------------------------------------------------------------- */
/* Build-time configuration                                                   */
/* ------------------------------------------------------------------------- */

#[derive(Clone)]
struct SupabaseConfig {
    /// Normalized origin, no trailing slash (for example
    /// `https://project.supabase.co`).
    base_url: String,
    publishable_key: String,
}

impl fmt::Debug for SupabaseConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SupabaseConfig")
            .field("base_url", &self.base_url)
            .field("publishable_key", &"<redacted>")
            .finish()
    }
}

fn looks_like_service_key(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    if lower.starts_with("sb_secret_") || lower.contains("service_role") {
        return true;
    }
    // Legacy Supabase keys are JWTs. Inspect the payload's `role` claim so a
    // service_role JWT is rejected even if it does not spell out its role.
    if let Some(payload) = key.split('.').nth(1) {
        let decoded = URL_SAFE_NO_PAD
            .decode(payload)
            .or_else(|_| URL_SAFE.decode(payload))
            .or_else(|_| STANDARD_NO_PAD.decode(payload));
        if let Ok(bytes) = decoded {
            if let Ok(Value::Object(claims)) = serde_json::from_slice::<Value>(&bytes) {
                if claims.get("role").and_then(Value::as_str) == Some("service_role") {
                    return true;
                }
            }
        }
    }
    false
}

fn parse_config(raw_url: &str, raw_key: &str) -> Result<SupabaseConfig, AuthError> {
    let url_text = raw_url.trim();
    if url_text.is_empty() || url_text.len() > 2048 {
        return Err(AuthError::NotConfigured);
    }
    let mut parsed = Url::parse(url_text).map_err(|_| AuthError::NotConfigured)?;
    // Secure default: never send credentials over cleartext HTTP, even to a
    // loopback address. Tests construct a config directly for loopback HTTP.
    if parsed.scheme() != "https" {
        return Err(AuthError::NotConfigured);
    }
    if parsed.host_str().map(str::is_empty).unwrap_or(true) {
        return Err(AuthError::NotConfigured);
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(AuthError::NotConfigured);
    }
    if parsed.query().is_some() || parsed.fragment().is_some() {
        return Err(AuthError::NotConfigured);
    }
    let path = parsed.path();
    if !(path.is_empty() || path == "/") {
        return Err(AuthError::NotConfigured);
    }
    parsed.set_path("");
    parsed.set_query(None);
    parsed.set_fragment(None);
    let base_url = parsed.as_str().trim_end_matches('/').to_string();
    if base_url.is_empty() {
        return Err(AuthError::NotConfigured);
    }

    let key = raw_key.trim();
    if key.is_empty()
        || key.len() > 4096
        || key.chars().any(|c| c.is_whitespace() || c.is_control())
        || looks_like_service_key(key)
    {
        return Err(AuthError::NotConfigured);
    }

    Ok(SupabaseConfig {
        base_url,
        publishable_key: key.to_string(),
    })
}

/// Compile-time configuration. A present-but-invalid env override fails closed
/// (it does not fall back to the embedded project default).
fn build_time_config() -> Result<SupabaseConfig, AuthError> {
    let url = option_env!("ALEPH_SUPABASE_URL")
        .or(option_env!("NEXT_PUBLIC_SUPABASE_URL"))
        .unwrap_or(DEFAULT_SUPABASE_URL);
    let key = option_env!("ALEPH_SUPABASE_PUBLISHABLE_KEY")
        .or(option_env!("NEXT_PUBLIC_SUPABASE_PUBLISHABLE_KEY"))
        .or(option_env!("NEXT_PUBLIC_SUPABASE_ANON_KEY"))
        .unwrap_or(DEFAULT_SUPABASE_PUBLISHABLE_KEY);
    parse_config(url, key)
}

/* ------------------------------------------------------------------------- */
/* Protocol values and strict parsing                                         */
/* ------------------------------------------------------------------------- */

#[derive(Clone)]
struct UserInfo {
    id: String,
    email: Option<String>,
}

#[derive(Clone)]
struct TokenSet {
    access_token: String,
    refresh_token: Option<String>,
    expires_at_ms: i64,
    user: Option<UserInfo>,
}

/// Persisted record. Only `refresh_token` is secret; the caller encrypts it
/// before it reaches SQLite. No access token is ever part of this struct.
#[derive(Clone)]
struct StoredSession {
    refresh_token: String,
    user_id: String,
    email: Option<String>,
}

/// Native-memory session. Deliberately not `Debug`: it holds the access token.
#[derive(Clone)]
struct MemorySession {
    access_token: String,
    expires_at_ms: i64,
    user_id: String,
    email: Option<String>,
    /// `Some` only after a successful `GET /auth/v1/user` validation. Cleared
    /// on any fail-closed path so the IPC gate cannot trust an unverified token.
    validated_at: Option<Instant>,
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn is_valid_token(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_TOKEN_BYTES
        && value
            .bytes()
            .all(|byte| !byte.is_ascii_control() && !byte.is_ascii_whitespace())
}

fn valid_user_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 256
        && value
            .bytes()
            .all(|byte| !byte.is_ascii_control() && !byte.is_ascii_whitespace())
}

fn normalize_email(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|email| {
            !email.is_empty()
                && email.len() <= MAX_EMAIL_BYTES
                && !email.chars().any(char::is_control)
        })
        .map(str::to_string)
}

fn valid_email_input(email: &str) -> bool {
    !email.is_empty()
        && email.len() <= MAX_EMAIL_BYTES
        && email.contains('@')
        && !email.chars().any(|c| c.is_whitespace() || c.is_control())
}

fn json_i64(value: &Value) -> Option<i64> {
    value
        .as_i64()
        .or_else(|| value.as_u64().and_then(|n| i64::try_from(n).ok()))
}

fn token_expiry_ms(
    object: &serde_json::Map<String, Value>,
    current_ms: i64,
) -> Result<i64, AuthError> {
    if let Some(expires_at) = object.get("expires_at").and_then(json_i64) {
        if expires_at > 0 {
            return expires_at
                .checked_mul(1000)
                .filter(|ms| *ms > 0)
                .ok_or(AuthError::InvalidResponse);
        }
    }
    if let Some(expires_in) = object.get("expires_in").and_then(json_i64) {
        if expires_in > 0 {
            let delta = expires_in
                .checked_mul(1000)
                .ok_or(AuthError::InvalidResponse)?;
            return current_ms
                .checked_add(delta)
                .ok_or(AuthError::InvalidResponse);
        }
    }
    // Secure default: refuse a session whose expiry cannot be established.
    Err(AuthError::InvalidResponse)
}

fn parse_user_object(object: &serde_json::Map<String, Value>) -> Result<UserInfo, AuthError> {
    let id = object
        .get("id")
        .and_then(Value::as_str)
        .filter(|id| valid_user_id(id))
        .ok_or(AuthError::InvalidResponse)?
        .to_string();
    let email = match object.get("email") {
        None | Some(Value::Null) => None,
        Some(Value::String(email)) => normalize_email(Some(email)),
        Some(_) => return Err(AuthError::InvalidResponse),
    };
    Ok(UserInfo { id, email })
}

fn parse_token_response(body: &[u8], current_ms: i64) -> Result<TokenSet, AuthError> {
    let value: Value = serde_json::from_slice(body).map_err(|_| AuthError::InvalidResponse)?;
    let object = value.as_object().ok_or(AuthError::InvalidResponse)?;
    let access_token = object
        .get("access_token")
        .and_then(Value::as_str)
        .filter(|token| is_valid_token(token))
        .ok_or(AuthError::InvalidResponse)?
        .to_string();
    let refresh_token = object
        .get("refresh_token")
        .and_then(Value::as_str)
        .filter(|token| is_valid_token(token))
        .ok_or(AuthError::InvalidResponse)?
        .to_string();
    let expires_at_ms = token_expiry_ms(object, current_ms)?;
    let user = match object.get("user") {
        None | Some(Value::Null) => None,
        Some(Value::Object(user)) => Some(parse_user_object(user)?),
        Some(_) => return Err(AuthError::InvalidResponse),
    };
    Ok(TokenSet {
        access_token,
        refresh_token: Some(refresh_token),
        expires_at_ms,
        user,
    })
}

fn parse_user_response(body: &[u8]) -> Result<UserInfo, AuthError> {
    let value: Value = serde_json::from_slice(body).map_err(|_| AuthError::InvalidResponse)?;
    let object = value.as_object().ok_or(AuthError::InvalidResponse)?;
    parse_user_object(object)
}

/* ------------------------------------------------------------------------- */
/* HTTP transport (Supabase GoTrue REST, direct, no relay)                    */
/* ------------------------------------------------------------------------- */

#[async_trait]
trait AuthTransport: Send + Sync {
    async fn sign_in_password(
        &self,
        config: &SupabaseConfig,
        email: &str,
        password: &str,
    ) -> Result<TokenSet, AuthError>;

    async fn refresh(
        &self,
        config: &SupabaseConfig,
        refresh_token: &str,
    ) -> Result<TokenSet, AuthError>;

    async fn get_user(
        &self,
        config: &SupabaseConfig,
        access_token: &str,
    ) -> Result<UserInfo, AuthError>;

    async fn logout(&self, config: &SupabaseConfig, access_token: &str) -> Result<(), AuthError>;
}

struct ReqwestTransport;

fn http_client() -> Result<&'static reqwest::Client, AuthError> {
    static CLIENT: OnceLock<Result<reqwest::Client, ()>> = OnceLock::new();
    match CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            // Never follow a redirect with the apikey or bearer header attached.
            .redirect(Policy::none())
            .timeout(HTTP_TIMEOUT)
            .connect_timeout(CONNECT_TIMEOUT)
            .user_agent("Aleph-Desktop/0.1")
            .build()
            .map_err(|_| ())
    }) {
        Ok(client) => Ok(client),
        Err(()) => Err(AuthError::Unavailable),
    }
}

async fn read_limited_body(
    response: reqwest::Response,
) -> Result<(reqwest::StatusCode, Vec<u8>), AuthError> {
    let status = response.status();
    if let Some(length) = response.content_length() {
        if length > MAX_RESPONSE_BYTES as u64 {
            return Err(AuthError::InvalidResponse);
        }
    }
    let bytes = response.bytes().await.map_err(|_| AuthError::Unavailable)?;
    if bytes.len() > MAX_RESPONSE_BYTES {
        return Err(AuthError::InvalidResponse);
    }
    Ok((status, bytes.to_vec()))
}

#[async_trait]
impl AuthTransport for ReqwestTransport {
    async fn sign_in_password(
        &self,
        config: &SupabaseConfig,
        email: &str,
        password: &str,
    ) -> Result<TokenSet, AuthError> {
        let client = http_client()?;
        let url = format!("{}/auth/v1/token?grant_type=password", config.base_url);
        let response = client
            .post(url)
            .header("apikey", &config.publishable_key)
            .bearer_auth(&config.publishable_key)
            .header(reqwest::header::ACCEPT, "application/json")
            .json(&serde_json::json!({
                "email": email,
                "password": password,
            }))
            .send()
            .await
            .map_err(|_| AuthError::Unavailable)?;
        let (status, body) = read_limited_body(response).await?;
        if status.is_success() {
            return parse_token_response(&body, now_ms());
        }
        match status.as_u16() {
            400 | 401 | 403 => Err(AuthError::InvalidCredentials),
            422 => Err(AuthError::InvalidInput),
            429 => Err(AuthError::RateLimited),
            _ => Err(AuthError::Unavailable),
        }
    }

    async fn refresh(
        &self,
        config: &SupabaseConfig,
        refresh_token: &str,
    ) -> Result<TokenSet, AuthError> {
        let client = http_client()?;
        let url = format!("{}/auth/v1/token?grant_type=refresh_token", config.base_url);
        let response = client
            .post(url)
            .header("apikey", &config.publishable_key)
            .bearer_auth(&config.publishable_key)
            .header(reqwest::header::ACCEPT, "application/json")
            .json(&serde_json::json!({ "refresh_token": refresh_token }))
            .send()
            .await
            .map_err(|_| AuthError::Unavailable)?;
        let (status, body) = read_limited_body(response).await?;
        if status.is_success() {
            return parse_token_response(&body, now_ms());
        }
        match status.as_u16() {
            400 | 401 | 403 => Err(AuthError::SessionExpired),
            429 => Err(AuthError::RateLimited),
            _ => Err(AuthError::Unavailable),
        }
    }

    async fn get_user(
        &self,
        config: &SupabaseConfig,
        access_token: &str,
    ) -> Result<UserInfo, AuthError> {
        let client = http_client()?;
        let url = format!("{}/auth/v1/user", config.base_url);
        let response = client
            .get(url)
            .header("apikey", &config.publishable_key)
            .bearer_auth(access_token)
            .header(reqwest::header::ACCEPT, "application/json")
            .send()
            .await
            .map_err(|_| AuthError::Unavailable)?;
        let (status, body) = read_limited_body(response).await?;
        if status.is_success() {
            return parse_user_response(&body);
        }
        match status.as_u16() {
            429 => Err(AuthError::RateLimited),
            400..=499 => Err(AuthError::Unauthorized),
            _ => Err(AuthError::Unavailable),
        }
    }

    async fn logout(&self, config: &SupabaseConfig, access_token: &str) -> Result<(), AuthError> {
        let client = http_client()?;
        let url = format!("{}/auth/v1/logout?scope=local", config.base_url);
        let response = client
            .post(url)
            .header("apikey", &config.publishable_key)
            .bearer_auth(access_token)
            .send()
            .await
            .map_err(|_| AuthError::Unavailable)?;
        let status = response.status();
        if status.is_success() {
            return Ok(());
        }
        match status.as_u16() {
            400 | 401 | 403 => Err(AuthError::SessionExpired),
            429 => Err(AuthError::RateLimited),
            _ => Err(AuthError::Unavailable),
        }
    }
}

/* ------------------------------------------------------------------------- */
/* Encrypted refresh-token storage (existing native DB crypto)                */
/* ------------------------------------------------------------------------- */

fn ensure_table(connection: &Connection) -> Result<(), AuthError> {
    connection
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS aleph_auth_session (
               id INTEGER PRIMARY KEY CHECK (id = 1),
               refresh_token_encrypted TEXT NOT NULL,
               user_id TEXT NOT NULL,
               email TEXT,
               updated_at_ms INTEGER NOT NULL
             );",
        )
        .map_err(|_| AuthError::Storage)
}

/// `encrypt_content` produces hex(nonce[12] || ciphertext+tag[>=16]), so a
/// valid sealed value is at least 56 hex characters. Checking this before
/// `decrypt_content` matters because that helper returns short/non-hex input
/// unchanged instead of erroring.
fn valid_ciphertext(value: &str) -> bool {
    value.len() >= 56 && value.len() % 2 == 0 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn clear_row(connection: &Connection) -> Result<(), AuthError> {
    connection
        .execute("DELETE FROM aleph_auth_session WHERE id = 1", [])
        .map(|_| ())
        .map_err(|_| AuthError::Storage)
}

fn read_stored(connection: &Connection) -> Result<Option<StoredSession>, AuthError> {
    ensure_table(connection)?;
    let row: Option<(String, String, Option<String>)> = connection
        .query_row(
            "SELECT refresh_token_encrypted, user_id, email
             FROM aleph_auth_session WHERE id = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()
        .map_err(|_| AuthError::Storage)?;
    let Some((encrypted, user_id, email)) = row else {
        return Ok(None);
    };

    let refresh_token = if valid_ciphertext(&encrypted) {
        crate::db::decrypt_content(&encrypted).ok()
    } else {
        None
    };
    // Corrupt, tampered or undecryptable storage fails closed: drop the row
    // and report signed out instead of trusting plaintext or stale state.
    let Some(refresh_token) = refresh_token.filter(|token| is_valid_token(token)) else {
        let _ = clear_row(connection);
        return Ok(None);
    };
    if !valid_user_id(&user_id) {
        let _ = clear_row(connection);
        return Ok(None);
    }
    Ok(Some(StoredSession {
        refresh_token,
        user_id,
        email: normalize_email(email.as_deref()),
    }))
}

fn write_stored(connection: &Connection, session: &StoredSession) -> Result<(), AuthError> {
    ensure_table(connection)?;
    if !is_valid_token(&session.refresh_token) || !valid_user_id(&session.user_id) {
        return Err(AuthError::Storage);
    }
    let encrypted = crate::db::encrypt_content(&session.refresh_token);
    if !valid_ciphertext(&encrypted) {
        return Err(AuthError::Storage);
    }
    connection
        .execute(
            "INSERT INTO aleph_auth_session
               (id, refresh_token_encrypted, user_id, email, updated_at_ms)
             VALUES (1, ?1, ?2, ?3, ?4)
             ON CONFLICT(id) DO UPDATE SET
               refresh_token_encrypted = excluded.refresh_token_encrypted,
               user_id = excluded.user_id,
               email = excluded.email,
               updated_at_ms = excluded.updated_at_ms",
            params![encrypted, session.user_id, session.email, now_ms()],
        )
        .map(|_| ())
        .map_err(|_| AuthError::Storage)
}

fn clear_stored(connection: &Connection) -> Result<(), AuthError> {
    ensure_table(connection)?;
    clear_row(connection)
}

trait SessionStore: Send + Sync {
    fn load(&self) -> Result<Option<StoredSession>, AuthError>;
    fn save(&self, session: &StoredSession) -> Result<(), AuthError>;
    fn clear(&self) -> Result<(), AuthError>;
}

struct GlobalDbStore {
    app: AppHandle,
}

impl GlobalDbStore {
    fn with_connection<T>(
        &self,
        operation: impl FnOnce(&Connection) -> Result<T, AuthError>,
    ) -> Result<T, AuthError> {
        let connection =
            crate::db::get_global_db_connection(&self.app).map_err(|_| AuthError::Storage)?;
        operation(&connection)
    }
}

impl SessionStore for GlobalDbStore {
    fn load(&self) -> Result<Option<StoredSession>, AuthError> {
        self.with_connection(read_stored)
    }

    fn save(&self, session: &StoredSession) -> Result<(), AuthError> {
        self.with_connection(|connection| write_stored(connection, session))
    }

    fn clear(&self) -> Result<(), AuthError> {
        self.with_connection(clear_stored)
    }
}

/* ------------------------------------------------------------------------- */
/* Session engine                                                             */
/* ------------------------------------------------------------------------- */

struct AuthState {
    memory: Mutex<Option<MemorySession>>,
    /// Serializes sign-in, status/validation, refresh and sign-out so refresh
    /// token rotation cannot race.
    lock: AsyncMutex<()>,
    /// Incremented by sign-out before it waits for the lock. In-flight
    /// operations capture the epoch and refuse to commit tokens or memory if
    /// it changed, so a logout cannot be undone by a refresh that was already
    /// on the wire.
    epoch: AtomicU64,
}

impl AuthState {
    fn new() -> Self {
        Self {
            memory: Mutex::new(None),
            lock: AsyncMutex::new(()),
            epoch: AtomicU64::new(0),
        }
    }

    fn epoch(&self) -> u64 {
        self.epoch.load(Ordering::SeqCst)
    }

    fn is_current(&self, epoch: u64) -> bool {
        self.epoch() == epoch
    }
}

lazy_static! {
    static ref AUTH_STATE: AuthState = AuthState::new();
    static ref HTTP_TRANSPORT: ReqwestTransport = ReqwestTransport;
}

fn clear_memory(state: &AuthState) {
    *state.memory.lock() = None;
}

fn mark_unvalidated(state: &AuthState) {
    if let Some(session) = state.memory.lock().as_mut() {
        session.validated_at = None;
    }
}

fn invalidate_session(state: &AuthState, store: &dyn SessionStore) {
    clear_memory(state);
    let _ = store.clear();
}

fn validated_within(session: &MemorySession, now: Instant, max_age: Duration) -> bool {
    session
        .validated_at
        .is_some_and(|at| now.saturating_duration_since(at) < max_age)
}

fn validated_recently(session: &MemorySession, now: Instant) -> bool {
    validated_within(session, now, VALIDATION_TTL)
}

/// A validated, unexpired session whose last `getUser` validation is still
/// inside the bounded gate-freshness window.
fn fresh_validated_session(state: &AuthState) -> Option<MemorySession> {
    let current_ms = now_ms();
    let now = Instant::now();
    let guard = state.memory.lock();
    guard.as_ref().and_then(|session| {
        let valid = !session.access_token.is_empty()
            && !session.user_id.is_empty()
            && session.expires_at_ms > current_ms
            && validated_within(session, now, GATE_FRESHNESS);
        valid.then(|| session.clone())
    })
}

fn is_authenticated_in(state: &AuthState) -> bool {
    fresh_validated_session(state).is_some()
}

/// Publish a new memory session only if sign-out has not begun since `epoch`
/// was captured. Checking the epoch while holding the memory lock makes the
/// commit atomic with respect to sign-out's increment + clear.
fn commit_memory_if_current(state: &AuthState, epoch: u64, session: MemorySession) -> bool {
    let mut guard = state.memory.lock();
    if !state.is_current(epoch) {
        return false;
    }
    *guard = Some(session);
    true
}

/// Mark the current memory session validated only if the epoch is still
/// current and the session still holds the same access token.
fn mark_validated_if_current(
    state: &AuthState,
    epoch: u64,
    access_token: &str,
    email: Option<String>,
) -> Option<MemorySession> {
    let mut guard = state.memory.lock();
    if !state.is_current(epoch) {
        return None;
    }
    let current = guard.as_mut()?;
    if current.access_token != access_token {
        return None;
    }
    let next_email = match email {
        Some(email) => Some(email),
        None => current.email.clone(),
    };
    current.email = next_email;
    current.validated_at = Some(Instant::now());
    Some(current.clone())
}

async fn best_effort_logout(
    transport: &dyn AuthTransport,
    config: &SupabaseConfig,
    access_token: &str,
) {
    if is_valid_token(access_token) {
        let _ = tokio::time::timeout(REVOKE_TIMEOUT, transport.logout(config, access_token)).await;
    }
}

async fn refresh_and_validate(
    state: &AuthState,
    store: &dyn SessionStore,
    transport: &dyn AuthTransport,
    config: &SupabaseConfig,
    stored: &StoredSession,
    epoch: u64,
) -> Result<MemorySession, AuthError> {
    let refresh_result = transport.refresh(config, &stored.refresh_token).await;
    if !state.is_current(epoch) {
        if let Ok(tokens) = refresh_result {
            best_effort_logout(transport, config, &tokens.access_token).await;
        }
        clear_memory(state);
        return Err(AuthError::Cancelled);
    }
    let tokens = match refresh_result {
        Ok(tokens) => tokens,
        Err(AuthError::SessionExpired)
        | Err(AuthError::Unauthorized)
        | Err(AuthError::InvalidCredentials) => {
            // Revoked / invalid refresh token: fail closed and clear local state.
            invalidate_session(state, store);
            return Err(AuthError::SessionExpired);
        }
        Err(AuthError::RateLimited) | Err(AuthError::Unavailable) => {
            // Transient failure: keep the encrypted refresh token so a retry can
            // work, but do not hand out or trust any token right now.
            mark_unvalidated(state);
            return Err(AuthError::Unavailable);
        }
        Err(AuthError::InvalidResponse) => {
            // A malformed 2xx may have consumed the old refresh token; fail closed.
            invalidate_session(state, store);
            return Err(AuthError::InvalidResponse);
        }
        Err(other) => {
            mark_unvalidated(state);
            return Err(other);
        }
    };

    if !is_valid_token(&tokens.access_token) {
        invalidate_session(state, store);
        return Err(AuthError::InvalidResponse);
    }
    let Some(new_refresh) = tokens
        .refresh_token
        .as_deref()
        .filter(|token| is_valid_token(token))
    else {
        invalidate_session(state, store);
        return Err(AuthError::InvalidResponse);
    };
    if let Some(user) = tokens.user.as_ref() {
        if user.id != stored.user_id {
            invalidate_session(state, store);
            return Err(AuthError::SessionExpired);
        }
    }
    let email = tokens
        .user
        .as_ref()
        .and_then(|user| user.email.clone())
        .or_else(|| stored.email.clone());

    // Rotation must be persisted before anything else can fail, otherwise the
    // old refresh token (now consumed server-side) would be left on disk.
    if !state.is_current(epoch) {
        best_effort_logout(transport, config, &tokens.access_token).await;
        clear_memory(state);
        return Err(AuthError::Cancelled);
    }
    let next_stored = StoredSession {
        refresh_token: new_refresh.to_string(),
        user_id: stored.user_id.clone(),
        email: email.clone(),
    };
    if store.save(&next_stored).is_err() {
        clear_memory(state);
        best_effort_logout(transport, config, &tokens.access_token).await;
        return Err(AuthError::Storage);
    }
    if !state.is_current(epoch) {
        best_effort_logout(transport, config, &tokens.access_token).await;
        invalidate_session(state, store);
        return Err(AuthError::Cancelled);
    }

    let session = MemorySession {
        access_token: tokens.access_token,
        expires_at_ms: tokens.expires_at_ms,
        user_id: stored.user_id.clone(),
        email,
        validated_at: None,
    };
    if !commit_memory_if_current(state, epoch, session.clone()) {
        best_effort_logout(transport, config, &session.access_token).await;
        return Err(AuthError::Cancelled);
    }

    let user_result = transport.get_user(config, &session.access_token).await;
    if !state.is_current(epoch) {
        clear_memory(state);
        return Err(AuthError::Cancelled);
    }
    match user_result {
        Ok(user) => {
            if user.id != stored.user_id {
                invalidate_session(state, store);
                return Err(AuthError::SessionExpired);
            }
            match mark_validated_if_current(state, epoch, &session.access_token, user.email) {
                Some(session) => Ok(session),
                None if !state.is_current(epoch) => Err(AuthError::Cancelled),
                None => Err(AuthError::Internal),
            }
        }
        Err(AuthError::Unauthorized) | Err(AuthError::SessionExpired) => {
            invalidate_session(state, store);
            Err(AuthError::SessionExpired)
        }
        Err(AuthError::RateLimited) | Err(AuthError::Unavailable) => {
            mark_unvalidated(state);
            Err(AuthError::Unavailable)
        }
        Err(other) => {
            mark_unvalidated(state);
            Err(other)
        }
    }
}

async fn ensure_session(
    state: &AuthState,
    store: &dyn SessionStore,
    transport: &dyn AuthTransport,
    config: &SupabaseConfig,
    epoch: u64,
) -> Result<Option<MemorySession>, AuthError> {
    if !state.is_current(epoch) {
        return Err(AuthError::Cancelled);
    }
    let stored = match store.load() {
        Ok(stored) => stored,
        Err(error) => {
            mark_unvalidated(state);
            return Err(error);
        }
    };
    let Some(stored) = stored else {
        clear_memory(state);
        return Ok(None);
    };

    let candidate = {
        let guard = state.memory.lock();
        guard.as_ref().and_then(|session| {
            if session.user_id == stored.user_id && !session.access_token.is_empty() {
                Some(session.clone())
            } else {
                None
            }
        })
    };

    let Some(session) = candidate else {
        // Fresh process or stored account changed: restore via the encrypted
        // refresh token, then validate with getUser.
        return refresh_and_validate(state, store, transport, config, &stored, epoch)
            .await
            .map(Some);
    };

    let current_ms = now_ms();
    if session.expires_at_ms <= current_ms + REFRESH_MARGIN_MS {
        return refresh_and_validate(state, store, transport, config, &stored, epoch)
            .await
            .map(Some);
    }

    if validated_recently(&session, Instant::now()) {
        return Ok(Some(session));
    }

    // Revalidate an unexpired access token with GoTrue so a server-side
    // revocation is observed within VALIDATION_TTL instead of at expiry.
    let user_result = transport.get_user(config, &session.access_token).await;
    if !state.is_current(epoch) {
        return Err(AuthError::Cancelled);
    }
    match user_result {
        Ok(user) => {
            if user.id != stored.user_id {
                invalidate_session(state, store);
                return Err(AuthError::SessionExpired);
            }
            match mark_validated_if_current(state, epoch, &session.access_token, user.email) {
                Some(updated) if updated.user_id == stored.user_id => Ok(Some(updated)),
                Some(_) => Ok(None),
                None if !state.is_current(epoch) => Err(AuthError::Cancelled),
                None => Ok(None),
            }
        }
        Err(AuthError::Unauthorized) | Err(AuthError::SessionExpired) => {
            // The access token was revoked or expired early; try one refresh.
            refresh_and_validate(state, store, transport, config, &stored, epoch)
                .await
                .map(Some)
        }
        Err(AuthError::RateLimited) | Err(AuthError::Unavailable) => {
            mark_unvalidated(state);
            Err(AuthError::Unavailable)
        }
        Err(other) => {
            mark_unvalidated(state);
            Err(other)
        }
    }
}

async fn sign_in_impl(
    state: &AuthState,
    store: &dyn SessionStore,
    transport: &dyn AuthTransport,
    config: &SupabaseConfig,
    email: &str,
    password: &str,
) -> Result<AlephAuthStatus, AuthError> {
    let email = email.trim();
    if !valid_email_input(email) || password.is_empty() || password.len() > MAX_PASSWORD_BYTES {
        return Err(AuthError::InvalidInput);
    }

    let epoch = state.epoch();
    let _guard = state.lock.lock().await;
    if !state.is_current(epoch) {
        return Err(AuthError::Cancelled);
    }

    // Capture the existing account before any network call. A different
    // existing account must be signed out explicitly before another can sign in.
    let existing = store.load()?;

    let tokens = match transport.sign_in_password(config, email, password).await {
        Ok(tokens) => tokens,
        Err(AuthError::InvalidCredentials) | Err(AuthError::Unauthorized) => {
            return Err(AuthError::InvalidCredentials);
        }
        Err(AuthError::InvalidInput) => return Err(AuthError::InvalidInput),
        Err(AuthError::RateLimited) => return Err(AuthError::RateLimited),
        Err(AuthError::Unavailable) => return Err(AuthError::Unavailable),
        Err(AuthError::InvalidResponse) => return Err(AuthError::InvalidResponse),
        Err(_) => return Err(AuthError::Internal),
    };
    if !state.is_current(epoch) {
        best_effort_logout(transport, config, &tokens.access_token).await;
        return Err(AuthError::Cancelled);
    }

    if !is_valid_token(&tokens.access_token) {
        return Err(AuthError::InvalidResponse);
    }
    let Some(refresh_token) = tokens
        .refresh_token
        .as_deref()
        .filter(|token| is_valid_token(token))
    else {
        return Err(AuthError::InvalidResponse);
    };

    // Validate the new access token before trusting or persisting anything.
    let user = match transport.get_user(config, &tokens.access_token).await {
        Ok(user) => user,
        Err(error) => {
            // Do not leave a half-created server session behind.
            best_effort_logout(transport, config, &tokens.access_token).await;
            return Err(match error {
                AuthError::RateLimited => AuthError::RateLimited,
                AuthError::Unavailable => AuthError::Unavailable,
                AuthError::InvalidResponse => AuthError::InvalidResponse,
                _ => AuthError::Internal,
            });
        }
    };
    if !state.is_current(epoch) {
        best_effort_logout(transport, config, &tokens.access_token).await;
        return Err(AuthError::Cancelled);
    }
    if !valid_user_id(&user.id) {
        best_effort_logout(transport, config, &tokens.access_token).await;
        return Err(AuthError::InvalidResponse);
    }
    if let Some(token_user) = tokens.user.as_ref() {
        if token_user.id != user.id {
            best_effort_logout(transport, config, &tokens.access_token).await;
            return Err(AuthError::InvalidResponse);
        }
    }

    // Never overwrite a different signed-in account without an explicit
    // sign-out first. Revoke the newly created session and leave the existing
    // account and its stored refresh token untouched.
    let existing_memory_id = state
        .memory
        .lock()
        .as_ref()
        .map(|session| session.user_id.clone());
    let existing_stored_id = existing.as_ref().map(|session| session.user_id.clone());
    let mismatch = existing_stored_id
        .as_deref()
        .is_some_and(|id| id != user.id)
        || existing_memory_id
            .as_deref()
            .is_some_and(|id| id != user.id);
    if mismatch {
        best_effort_logout(transport, config, &tokens.access_token).await;
        return Err(AuthError::AccountMismatch);
    }

    let stored = StoredSession {
        refresh_token: refresh_token.to_string(),
        user_id: user.id.clone(),
        email: user.email.clone(),
    };
    if !state.is_current(epoch) {
        best_effort_logout(transport, config, &tokens.access_token).await;
        return Err(AuthError::Cancelled);
    }
    if store.save(&stored).is_err() {
        best_effort_logout(transport, config, &tokens.access_token).await;
        return Err(AuthError::Storage);
    }

    let access_token = tokens.access_token;
    let session = MemorySession {
        access_token: access_token.clone(),
        expires_at_ms: tokens.expires_at_ms,
        user_id: user.id.clone(),
        email: user.email.clone(),
        validated_at: Some(Instant::now()),
    };
    if !commit_memory_if_current(state, epoch, session) {
        best_effort_logout(transport, config, &access_token).await;
        invalidate_session(state, store);
        return Err(AuthError::Cancelled);
    }

    Ok(AlephAuthStatus {
        user_id: Some(user.id),
        email: user.email,
    })
}

async fn status_impl(
    state: &AuthState,
    store: &dyn SessionStore,
    transport: &dyn AuthTransport,
    config: &SupabaseConfig,
) -> Result<AlephAuthStatus, AuthError> {
    let epoch = state.epoch();
    let _guard = state.lock.lock().await;
    match ensure_session(state, store, transport, config, epoch).await {
        Ok(Some(session)) if session.validated_at.is_some() => Ok(AlephAuthStatus {
            user_id: Some(session.user_id),
            email: session.email,
        }),
        Ok(_) => Ok(AlephAuthStatus::signed_out()),
        Err(AuthError::SessionExpired)
        | Err(AuthError::NotSignedIn)
        | Err(AuthError::Cancelled) => Ok(AlephAuthStatus::signed_out()),
        Err(error) => Err(error),
    }
}

async fn access_token_impl(
    state: &AuthState,
    store: &dyn SessionStore,
    transport: &dyn AuthTransport,
    config: &SupabaseConfig,
) -> Result<String, AuthError> {
    let epoch = state.epoch();
    let _guard = state.lock.lock().await;
    match ensure_session(state, store, transport, config, epoch).await {
        Ok(Some(session))
            if session.validated_at.is_some()
                && !session.access_token.is_empty()
                && session.expires_at_ms > now_ms() =>
        {
            Ok(session.access_token)
        }
        Ok(_) => Err(AuthError::NotSignedIn),
        Err(AuthError::Cancelled) => Err(AuthError::NotSignedIn),
        Err(error) => Err(error),
    }
}

async fn sign_out_impl(
    state: &AuthState,
    store: &dyn SessionStore,
    transport: &dyn AuthTransport,
    config: Option<&SupabaseConfig>,
) -> Result<AlephAuthStatus, AuthError> {
    // Capture the access token for revocation, then close the gate and clear
    // cached auth immediately, before waiting for any in-flight operation.
    let memory_token = {
        let guard = state.memory.lock();
        guard.as_ref().and_then(|session| {
            if !session.access_token.is_empty() && session.expires_at_ms > now_ms() {
                Some(session.access_token.clone())
            } else {
                None
            }
        })
    };
    state.epoch.fetch_add(1, Ordering::SeqCst);
    clear_memory(state);

    let _guard = state.lock.lock().await;
    // A racing operation that checked the epoch just before the increment may
    // have written memory; clear again once it has released the lock.
    clear_memory(state);
    let stored = store.load().ok().flatten();

    if let Some(config) = config {
        let revoke = async {
            let mut access = memory_token;
            if access.is_none() {
                if let Some(stored) = stored.as_ref() {
                    if let Ok(tokens) = transport.refresh(config, &stored.refresh_token).await {
                        if is_valid_token(&tokens.access_token) {
                            access = Some(tokens.access_token);
                        }
                    }
                }
            }
            if let Some(token) = access {
                let _ = transport.logout(config, &token).await;
            }
        };
        // Best effort: server revocation must not block or fail local logout,
        // but it is attempted so the refresh token cannot be reused.
        let _ = tokio::time::timeout(REVOKE_TIMEOUT, revoke).await;
    }

    // Local deletion is authoritative. If it fails, report the error (the
    // memory session is already cleared) so the caller can retry.
    store.clear()?;
    Ok(AlephAuthStatus::signed_out())
}

/* ------------------------------------------------------------------------- */
/* Public interface                                                           */
/* ------------------------------------------------------------------------- */

/// Whether the process currently holds a validated, unexpired Aleph session
/// whose last `getUser` validation is inside the bounded gate-freshness window
/// (which includes grace for the UI's status heartbeat).
///
/// Synchronous and network-free, for IPC gates. It becomes `true` only after
/// sign-in or a successful status/refresh validation, and fails closed on
/// expiry, stale validation, sign-out, revocation, or any validation/refresh
/// failure.
pub fn is_authenticated() -> bool {
    is_authenticated_in(&AUTH_STATE)
}

/// The signed-in Aleph user id, only when the session is validated, unexpired
/// and within the bounded freshness window. Never exposes tokens.
pub fn current_user_id() -> Option<String> {
    fresh_validated_session(&AUTH_STATE).map(|session| session.user_id)
}

/// The signed-in Aleph account email, under the same gating as
/// [`current_user_id`]. Used by the loopback daemon's `/api/v1/account` route
/// so the CLI can show the account the desktop is signed in with.
pub fn current_email() -> Option<String> {
    fresh_validated_session(&AUTH_STATE).and_then(|session| session.email)
}

/// Return the current Aleph account for the webview, restoring and validating
/// the encrypted refresh token when needed. Signed out is
/// `Ok({"userId": null, "email": null})`.
#[tauri::command]
pub async fn aleph_auth_status(app: AppHandle) -> Result<AlephAuthStatus, String> {
    let config = build_time_config().map_err(AuthError::public)?;
    let store = GlobalDbStore { app: app.clone() };
    let transport: &dyn AuthTransport = &*HTTP_TRANSPORT;
    let status = status_impl(&AUTH_STATE, &store, transport, &config)
        .await
        .map_err(AuthError::public)?;
    if status.user_id.is_some() {
        crate::start_authenticated_runtime(&app);
    }
    Ok(status)
}

/// Sign in to the Aleph account with email and password against Supabase Auth.
/// The password is sent directly to the configured Supabase project and is
/// never stored; only the encrypted refresh token is persisted.
#[tauri::command]
pub async fn aleph_auth_sign_in(
    app: AppHandle,
    email: String,
    password: String,
) -> Result<AlephAuthStatus, String> {
    let config = build_time_config().map_err(AuthError::public)?;
    let store = GlobalDbStore { app: app.clone() };
    let transport: &dyn AuthTransport = &*HTTP_TRANSPORT;
    let status = sign_in_impl(&AUTH_STATE, &store, transport, &config, &email, &password)
        .await
        .map_err(AuthError::public)?;
    if status.user_id.is_some() {
        crate::start_authenticated_runtime(&app);
    }
    Ok(status)
}

/// Revoke the Aleph session (best effort, bounded) and always clear the local
/// in-memory session and encrypted refresh token. Returns the signed-out shape.
#[tauri::command]
pub async fn aleph_auth_sign_out(app: AppHandle) -> Result<AlephAuthStatus, String> {
    // Remote pairing is separate from this account session; suspend the linked
    // runtime immediately when logout starts.
    crate::aleph_cloud::stop_all_streams();
    crate::network::aethlon_link::suspend_for_logout();
    // Sign-out must still clear local state if the build config is invalid.
    let config = build_time_config().ok();
    let store = GlobalDbStore { app };
    let transport: &dyn AuthTransport = &*HTTP_TRANSPORT;
    sign_out_impl(&AUTH_STATE, &store, transport, config.as_ref())
        .await
        .map_err(AuthError::public)
}

/// Rust-only accessor for a validated, unexpired access token. Refreshes and
/// revalidates as needed; fails closed on revocation, expiry or any error.
/// Never exposed as a Tauri command.
pub async fn access_token(app: &AppHandle) -> Result<String, String> {
    let config = build_time_config().map_err(AuthError::public)?;
    let store = GlobalDbStore { app: app.clone() };
    let transport: &dyn AuthTransport = &*HTTP_TRANSPORT;
    access_token_impl(&AUTH_STATE, &store, transport, &config)
        .await
        .map_err(AuthError::public)
}

/* ------------------------------------------------------------------------- */
/* Focused tests                                                              */
/* ------------------------------------------------------------------------- */

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};

    fn test_config() -> SupabaseConfig {
        SupabaseConfig {
            base_url: "https://project.supabase.co".to_string(),
            publishable_key: "sb_publishable_test_key".to_string(),
        }
    }

    fn user() -> UserInfo {
        user_with("user-1", "person@example.com")
    }

    fn user_with(id: &str, email: &str) -> UserInfo {
        UserInfo {
            id: id.to_string(),
            email: Some(email.to_string()),
        }
    }

    fn tokens(access: &str, refresh: &str, expires_in_secs: i64) -> TokenSet {
        tokens_for(&user(), access, refresh, expires_in_secs)
    }

    fn tokens_for(user: &UserInfo, access: &str, refresh: &str, expires_in_secs: i64) -> TokenSet {
        TokenSet {
            access_token: access.to_string(),
            refresh_token: Some(refresh.to_string()),
            expires_at_ms: now_ms() + expires_in_secs * 1000,
            user: Some(user.clone()),
        }
    }

    struct MockState {
        sign_in: Option<Result<TokenSet, AuthError>>,
        refresh: VecDeque<Result<TokenSet, AuthError>>,
        get_user: VecDeque<Result<UserInfo, AuthError>>,
        logout: Result<(), AuthError>,
        sign_in_calls: usize,
        refresh_calls: usize,
        get_user_calls: usize,
        logout_calls: usize,
        last_email: Option<String>,
        last_password: Option<String>,
        last_refresh_token: Option<String>,
        last_logout_access: Option<String>,
    }

    struct MockTransport {
        state: Mutex<MockState>,
        delay: Duration,
    }

    impl MockTransport {
        fn new() -> Self {
            Self {
                state: Mutex::new(MockState {
                    sign_in: None,
                    refresh: VecDeque::new(),
                    get_user: VecDeque::new(),
                    logout: Ok(()),
                    sign_in_calls: 0,
                    refresh_calls: 0,
                    get_user_calls: 0,
                    logout_calls: 0,
                    last_email: None,
                    last_password: None,
                    last_refresh_token: None,
                    last_logout_access: None,
                }),
                delay: Duration::ZERO,
            }
        }

        fn with_delay(delay: Duration) -> Self {
            let mut mock = Self::new();
            mock.delay = delay;
            mock
        }

        fn set_sign_in(&self, result: Result<TokenSet, AuthError>) {
            self.state.lock().sign_in = Some(result);
        }

        fn push_refresh(&self, result: Result<TokenSet, AuthError>) {
            self.state.lock().refresh.push_back(result);
        }

        fn push_user(&self, result: Result<UserInfo, AuthError>) {
            self.state.lock().get_user.push_back(result);
        }

        fn set_logout(&self, result: Result<(), AuthError>) {
            self.state.lock().logout = result;
        }

        fn counts(&self) -> (usize, usize, usize, usize) {
            let state = self.state.lock();
            (
                state.sign_in_calls,
                state.refresh_calls,
                state.get_user_calls,
                state.logout_calls,
            )
        }

        fn reset_counts(&self) {
            let mut state = self.state.lock();
            state.sign_in_calls = 0;
            state.refresh_calls = 0;
            state.get_user_calls = 0;
            state.logout_calls = 0;
        }

        fn last_sign_in_input(&self) -> (Option<String>, Option<String>) {
            let state = self.state.lock();
            (state.last_email.clone(), state.last_password.clone())
        }

        fn last_refresh_token(&self) -> Option<String> {
            self.state.lock().last_refresh_token.clone()
        }

        fn last_logout_access(&self) -> Option<String> {
            self.state.lock().last_logout_access.clone()
        }
    }

    #[async_trait]
    impl AuthTransport for MockTransport {
        async fn sign_in_password(
            &self,
            _config: &SupabaseConfig,
            email: &str,
            password: &str,
        ) -> Result<TokenSet, AuthError> {
            let result = {
                let mut state = self.state.lock();
                state.sign_in_calls += 1;
                state.last_email = Some(email.to_string());
                state.last_password = Some(password.to_string());
                state.sign_in.clone().unwrap_or(Err(AuthError::Unavailable))
            };
            if !self.delay.is_zero() {
                tokio::time::sleep(self.delay).await;
            }
            result
        }

        async fn refresh(
            &self,
            _config: &SupabaseConfig,
            refresh_token: &str,
        ) -> Result<TokenSet, AuthError> {
            let result = {
                let mut state = self.state.lock();
                state.refresh_calls += 1;
                state.last_refresh_token = Some(refresh_token.to_string());
                state
                    .refresh
                    .pop_front()
                    .unwrap_or(Err(AuthError::Unavailable))
            };
            if !self.delay.is_zero() {
                tokio::time::sleep(self.delay).await;
            }
            result
        }

        async fn get_user(
            &self,
            _config: &SupabaseConfig,
            _access_token: &str,
        ) -> Result<UserInfo, AuthError> {
            let result = {
                let mut state = self.state.lock();
                state.get_user_calls += 1;
                state
                    .get_user
                    .pop_front()
                    .unwrap_or(Err(AuthError::Unavailable))
            };
            if !self.delay.is_zero() {
                tokio::time::sleep(self.delay).await;
            }
            result
        }

        async fn logout(
            &self,
            _config: &SupabaseConfig,
            access_token: &str,
        ) -> Result<(), AuthError> {
            let result = {
                let mut state = self.state.lock();
                state.logout_calls += 1;
                state.last_logout_access = Some(access_token.to_string());
                state.logout
            };
            if !self.delay.is_zero() {
                tokio::time::sleep(self.delay).await;
            }
            result
        }
    }

    #[derive(Default)]
    struct MemoryStore {
        inner: Mutex<Option<StoredSession>>,
        saves: AtomicUsize,
        clears: AtomicUsize,
    }

    impl SessionStore for MemoryStore {
        fn load(&self) -> Result<Option<StoredSession>, AuthError> {
            Ok(self.inner.lock().clone())
        }

        fn save(&self, session: &StoredSession) -> Result<(), AuthError> {
            *self.inner.lock() = Some(session.clone());
            self.saves.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }

        fn clear(&self) -> Result<(), AuthError> {
            *self.inner.lock() = None;
            self.clears.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }

    #[test]
    fn config_requires_https_and_rejects_service_secrets() {
        let ok = parse_config("https://project.supabase.co/", "sb_publishable_abc").unwrap();
        assert_eq!(ok.base_url, "https://project.supabase.co");
        assert_eq!(ok.publishable_key, "sb_publishable_abc");

        // Cleartext, embedded credentials, paths and queries are refused.
        assert!(parse_config("http://project.supabase.co", "sb_publishable_abc").is_err());
        assert!(parse_config("https://user:pw@project.supabase.co", "sb_publishable_abc").is_err());
        assert!(parse_config("https://project.supabase.co/rest/v1", "sb_publishable_abc").is_err());
        assert!(parse_config("https://project.supabase.co?x=1", "sb_publishable_abc").is_err());
        assert!(parse_config("https://project.supabase.co#frag", "sb_publishable_abc").is_err());
        assert!(parse_config("", "sb_publishable_abc").is_err());

        // Secret / service-role keys are refused, including legacy JWTs.
        assert!(parse_config("https://project.supabase.co", "").is_err());
        assert!(parse_config("https://project.supabase.co", "sb_secret_abc").is_err());
        assert!(parse_config("https://project.supabase.co", "anything service_role").is_err());
        let header = URL_SAFE_NO_PAD.encode(r#"{"alg":"HS256","typ":"JWT"}"#);
        let payload = URL_SAFE_NO_PAD.encode(r#"{"iss":"supabase","role":"service_role"}"#);
        let service_jwt = format!("{header}.{payload}.signature");
        assert!(parse_config("https://project.supabase.co", &service_jwt).is_err());
        let anon_payload = URL_SAFE_NO_PAD.encode(r#"{"iss":"supabase","role":"anon"}"#);
        let anon_jwt = format!("{header}.{anon_payload}.signature");
        assert!(parse_config("https://project.supabase.co", &anon_jwt).is_ok());

        // Embedded default project config is valid and publishable.
        assert!(parse_config(DEFAULT_SUPABASE_URL, DEFAULT_SUPABASE_PUBLISHABLE_KEY).is_ok());
        assert!(!looks_like_service_key(DEFAULT_SUPABASE_PUBLISHABLE_KEY));
    }

    #[test]
    fn status_serializes_camel_case_user_id_and_nulls() {
        let signed_out = AlephAuthStatus::signed_out();
        let value = serde_json::to_value(&signed_out).unwrap();
        assert_eq!(value, serde_json::json!({"userId": null, "email": null}));

        let signed_in = AlephAuthStatus {
            user_id: Some("u1".to_string()),
            email: Some("a@example.com".to_string()),
        };
        let value = serde_json::to_value(&signed_in).unwrap();
        assert_eq!(
            value,
            serde_json::json!({"userId": "u1", "email": "a@example.com"})
        );
    }

    #[test]
    fn token_parsing_requires_tokens_and_expiry() {
        let now = 1_700_000_000_000i64;
        let parsed = parse_token_response(
            br#"{"access_token":"a1","refresh_token":"r1","expires_in":3600,"user":{"id":"u1","email":"a@example.com"}}"#,
            now,
        )
        .unwrap();
        assert_eq!(parsed.access_token, "a1");
        assert_eq!(parsed.expires_at_ms, now + 3_600_000);
        assert_eq!(parsed.user.as_ref().unwrap().id, "u1");

        let parsed_at = parse_token_response(
            br#"{"access_token":"a1","refresh_token":"r1","expires_at":1700003600}"#,
            now,
        )
        .unwrap();
        assert_eq!(parsed_at.expires_at_ms, 1_700_003_600_000);

        // Missing refresh token, missing expiry, empty tokens and malformed
        // bodies all fail closed without echoing the body.
        assert_eq!(
            parse_token_response(br#"{"access_token":"a1","expires_in":60}"#, now)
                .err()
                .unwrap(),
            AuthError::InvalidResponse
        );
        assert_eq!(
            parse_token_response(br#"{"access_token":"a1","refresh_token":"r1"}"#, now)
                .err()
                .unwrap(),
            AuthError::InvalidResponse
        );
        assert_eq!(
            parse_token_response(
                br#"{"access_token":"","refresh_token":"r1","expires_in":60}"#,
                now
            )
            .err()
            .unwrap(),
            AuthError::InvalidResponse
        );
        assert_eq!(
            parse_token_response(b"secret-server-body", now)
                .err()
                .unwrap(),
            AuthError::InvalidResponse
        );
    }

    #[test]
    fn storage_encrypts_refresh_token_and_corruption_fails_closed() {
        let connection = Connection::open_in_memory().unwrap();
        let stored = StoredSession {
            refresh_token: "refresh-secret-value".to_string(),
            user_id: "user-1".to_string(),
            email: Some("person@example.com".to_string()),
        };
        write_stored(&connection, &stored).unwrap();

        let (encrypted, user_id, email): (String, String, Option<String>) = connection
            .query_row(
                "SELECT refresh_token_encrypted, user_id, email
                 FROM aleph_auth_session WHERE id = 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_ne!(encrypted, "refresh-secret-value");
        assert!(!encrypted.contains("refresh-secret-value"));
        assert!(valid_ciphertext(&encrypted));
        assert_eq!(user_id, "user-1");
        assert_eq!(email.as_deref(), Some("person@example.com"));

        let loaded = read_stored(&connection).unwrap().unwrap();
        assert_eq!(loaded.refresh_token, "refresh-secret-value");
        assert_eq!(loaded.user_id, "user-1");

        // Non-hex tampering (which decrypt_content would otherwise return
        // verbatim) must be treated as corrupt, dropped, and reported signed out.
        connection
            .execute(
                "UPDATE aleph_auth_session SET refresh_token_encrypted = 'not-hex' WHERE id = 1",
                [],
            )
            .unwrap();
        assert!(read_stored(&connection).unwrap().is_none());
        let remaining: i64 = connection
            .query_row("SELECT COUNT(*) FROM aleph_auth_session", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(remaining, 0);

        // Well-formed hex that fails authentication also fails closed.
        write_stored(&connection, &stored).unwrap();
        let bogus = "00".repeat(28);
        connection
            .execute(
                "UPDATE aleph_auth_session SET refresh_token_encrypted = ?1 WHERE id = 1",
                params![bogus],
            )
            .unwrap();
        assert!(read_stored(&connection).unwrap().is_none());
        assert!(read_stored(&connection).unwrap().is_none());

        write_stored(&connection, &stored).unwrap();
        clear_stored(&connection).unwrap();
        assert!(read_stored(&connection).unwrap().is_none());
    }

    #[tokio::test]
    async fn sign_in_validates_user_keeps_access_in_memory_and_sign_out_clears() {
        let state = AuthState::new();
        let store = MemoryStore::default();
        let transport = MockTransport::new();
        let config = test_config();
        transport.set_sign_in(Ok(tokens("access-1", "refresh-1", 3600)));
        transport.push_user(Ok(user()));

        let status = sign_in_impl(
            &state,
            &store,
            &transport,
            &config,
            "  person@example.com  ",
            "correct horse",
        )
        .await
        .unwrap();
        assert_eq!(
            status,
            AlephAuthStatus {
                user_id: Some("user-1".to_string()),
                email: Some("person@example.com".to_string()),
            }
        );
        assert!(is_authenticated_in(&state));
        assert_eq!(transport.counts(), (1, 0, 1, 0));
        assert_eq!(
            transport.last_sign_in_input(),
            (
                Some("person@example.com".to_string()),
                Some("correct horse".to_string())
            )
        );

        // Only the refresh token is stored; no access token is persisted.
        let stored = store.load().unwrap().unwrap();
        assert_eq!(stored.refresh_token, "refresh-1");
        assert_eq!(stored.user_id, "user-1");
        let debug_stored = format!("{:?}", stored.refresh_token);
        assert!(debug_stored.contains("refresh-1"));
        // The memory session holds the access token, but not any field that is
        // written to the store.
        assert_eq!(
            access_token_impl(&state, &store, &transport, &config)
                .await
                .unwrap(),
            "access-1"
        );
        // Fresh validation is cached; no extra network calls.
        assert_eq!(transport.counts(), (1, 0, 1, 0));
        let status = status_impl(&state, &store, &transport, &config)
            .await
            .unwrap();
        assert_eq!(status.user_id.as_deref(), Some("user-1"));
        assert_eq!(transport.counts(), (1, 0, 1, 0));

        let out = sign_out_impl(&state, &store, &transport, Some(&config))
            .await
            .unwrap();
        assert_eq!(out, AlephAuthStatus::signed_out());
        assert!(!is_authenticated_in(&state));
        assert!(store.load().unwrap().is_none());
        assert_eq!(transport.last_logout_access().as_deref(), Some("access-1"));
        assert_eq!(transport.counts().3, 1);
    }

    #[tokio::test]
    async fn expired_access_refreshes_rotates_and_validates() {
        let state = AuthState::new();
        let store = MemoryStore::default();
        let transport = MockTransport::new();
        let config = test_config();
        transport.set_sign_in(Ok(tokens("access-1", "refresh-1", 3600)));
        transport.push_user(Ok(user()));

        sign_in_impl(
            &state,
            &store,
            &transport,
            &config,
            "person@example.com",
            "pw",
        )
        .await
        .unwrap();
        transport.reset_counts();

        // Force the in-memory access token into the refresh margin.
        {
            let mut guard = state.memory.lock();
            guard.as_mut().unwrap().expires_at_ms = now_ms() + 1_000;
        }
        transport.push_refresh(Ok(tokens("access-2", "refresh-2", 3600)));
        transport.push_user(Ok(user()));

        let token = access_token_impl(&state, &store, &transport, &config)
            .await
            .unwrap();
        assert_eq!(token, "access-2");
        assert!(is_authenticated_in(&state));
        assert_eq!(transport.counts(), (0, 1, 1, 0));
        assert_eq!(transport.last_refresh_token().as_deref(), Some("refresh-1"));
        let stored = store.load().unwrap().unwrap();
        assert_eq!(stored.refresh_token, "refresh-2");
        // Rotated refresh token is persisted once; no second save for validation.
        assert_eq!(store.saves.load(Ordering::SeqCst), 2);

        // After validation TTL elapses, the next access checks getUser again.
        {
            let mut guard = state.memory.lock();
            guard.as_mut().unwrap().validated_at =
                Some(Instant::now() - VALIDATION_TTL - Duration::from_secs(1));
        }
        transport.push_user(Ok(user()));
        assert_eq!(
            access_token_impl(&state, &store, &transport, &config)
                .await
                .unwrap(),
            "access-2"
        );
        assert_eq!(transport.counts(), (0, 1, 2, 0));
    }

    #[tokio::test]
    async fn revoked_refresh_fails_closed_and_clears_session() {
        let state = AuthState::new();
        let store = MemoryStore::default();
        let transport = MockTransport::new();
        let config = test_config();
        transport.set_sign_in(Ok(tokens("access-1", "refresh-1", 3600)));
        transport.push_user(Ok(user()));
        sign_in_impl(
            &state,
            &store,
            &transport,
            &config,
            "person@example.com",
            "pw",
        )
        .await
        .unwrap();
        transport.reset_counts();

        {
            let mut guard = state.memory.lock();
            guard.as_mut().unwrap().expires_at_ms = now_ms() - 1_000;
        }
        transport.push_refresh(Err(AuthError::SessionExpired));

        let error = access_token_impl(&state, &store, &transport, &config)
            .await
            .unwrap_err();
        assert_eq!(error, AuthError::SessionExpired);
        assert_eq!(
            error.public(),
            "Your Aleph session has expired. Sign in again."
        );
        assert!(!is_authenticated_in(&state));
        assert!(store.load().unwrap().is_none());

        // Status reports signed out rather than an error for a revoked session.
        let status = status_impl(&state, &store, &transport, &config)
            .await
            .unwrap();
        assert_eq!(status, AlephAuthStatus::signed_out());
    }

    #[tokio::test]
    async fn transient_refresh_failure_keeps_stored_token_but_fails_closed() {
        let state = AuthState::new();
        let store = MemoryStore::default();
        let transport = MockTransport::new();
        let config = test_config();
        transport.set_sign_in(Ok(tokens("access-1", "refresh-1", 3600)));
        transport.push_user(Ok(user()));
        sign_in_impl(
            &state,
            &store,
            &transport,
            &config,
            "person@example.com",
            "pw",
        )
        .await
        .unwrap();
        {
            let mut guard = state.memory.lock();
            guard.as_mut().unwrap().expires_at_ms = now_ms() + 1_000;
        }
        transport.push_refresh(Err(AuthError::Unavailable));

        let error = access_token_impl(&state, &store, &transport, &config)
            .await
            .unwrap_err();
        assert_eq!(error, AuthError::Unavailable);
        // Gate is closed even though the old access token has not reached its
        // nominal expiry, and the encrypted refresh token survives for retry.
        assert!(!is_authenticated_in(&state));
        assert_eq!(store.load().unwrap().unwrap().refresh_token, "refresh-1");

        // Once the network returns, the stored refresh token restores the session.
        transport.push_refresh(Ok(tokens("access-2", "refresh-2", 3600)));
        transport.push_user(Ok(user()));
        let token = access_token_impl(&state, &store, &transport, &config)
            .await
            .unwrap();
        assert_eq!(token, "access-2");
        assert!(is_authenticated_in(&state));
    }

    #[tokio::test]
    async fn concurrent_access_token_calls_refresh_once() {
        let state = Arc::new(AuthState::new());
        let store = Arc::new(MemoryStore::default());
        let transport = Arc::new(MockTransport::with_delay(Duration::from_millis(40)));
        let config = test_config();

        transport.set_sign_in(Ok(tokens("access-1", "refresh-1", 3600)));
        transport.push_user(Ok(user()));
        sign_in_impl(
            &state,
            &*store,
            &*transport,
            &config,
            "person@example.com",
            "pw",
        )
        .await
        .unwrap();
        transport.reset_counts();
        {
            let mut guard = state.memory.lock();
            guard.as_mut().unwrap().expires_at_ms = now_ms() + 1_000;
        }
        transport.push_refresh(Ok(tokens("access-2", "refresh-2", 3600)));
        transport.push_user(Ok(user()));

        let mut tasks = Vec::new();
        for _ in 0..8 {
            let state = state.clone();
            let store = store.clone();
            let transport = transport.clone();
            let config = config.clone();
            tasks.push(tokio::spawn(async move {
                access_token_impl(&state, &*store, &*transport, &config).await
            }));
        }
        for task in tasks {
            assert_eq!(task.await.unwrap().unwrap(), "access-2");
        }
        let (_, refresh_calls, get_user_calls, _) = transport.counts();
        assert_eq!(refresh_calls, 1);
        assert_eq!(get_user_calls, 1);
        assert_eq!(store.saves.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn sign_out_clears_local_session_when_revoke_fails() {
        let state = AuthState::new();
        let store = MemoryStore::default();
        let transport = MockTransport::new();
        let config = test_config();
        transport.set_sign_in(Ok(tokens("access-1", "refresh-1", 3600)));
        transport.push_user(Ok(user()));
        sign_in_impl(
            &state,
            &store,
            &transport,
            &config,
            "person@example.com",
            "pw",
        )
        .await
        .unwrap();
        transport.set_logout(Err(AuthError::Unavailable));

        let out = sign_out_impl(&state, &store, &transport, Some(&config))
            .await
            .unwrap();
        assert_eq!(out, AlephAuthStatus::signed_out());
        assert!(!is_authenticated_in(&state));
        assert!(store.load().unwrap().is_none());
        assert!(status_impl(&state, &store, &transport, &config)
            .await
            .unwrap()
            .user_id
            .is_none());
    }

    #[tokio::test]
    async fn sign_out_with_expired_access_refreshes_to_revoke() {
        let state = AuthState::new();
        let store = MemoryStore::default();
        let transport = MockTransport::new();
        let config = test_config();
        transport.set_sign_in(Ok(tokens("access-1", "refresh-1", 3600)));
        transport.push_user(Ok(user()));
        sign_in_impl(
            &state,
            &store,
            &transport,
            &config,
            "person@example.com",
            "pw",
        )
        .await
        .unwrap();
        transport.reset_counts();
        {
            let mut guard = state.memory.lock();
            guard.as_mut().unwrap().expires_at_ms = now_ms() - 1_000;
        }
        transport.push_refresh(Ok(tokens("access-2", "refresh-2", 3600)));

        sign_out_impl(&state, &store, &transport, Some(&config))
            .await
            .unwrap();
        assert_eq!(transport.counts(), (0, 1, 0, 1));
        assert_eq!(transport.last_refresh_token().as_deref(), Some("refresh-1"));
        assert_eq!(transport.last_logout_access().as_deref(), Some("access-2"));
        assert!(store.load().unwrap().is_none());
        assert!(!is_authenticated_in(&state));
    }

    #[tokio::test]
    async fn invalid_input_and_bad_credentials_return_safe_errors() {
        let state = AuthState::new();
        let store = MemoryStore::default();
        let transport = MockTransport::new();
        let config = test_config();

        let invalid = sign_in_impl(&state, &store, &transport, &config, "not-an-email", "pw")
            .await
            .unwrap_err();
        assert_eq!(invalid.public(), "Enter your email and password.");
        let empty_pw = sign_in_impl(&state, &store, &transport, &config, "a@b.com", "")
            .await
            .unwrap_err();
        assert_eq!(empty_pw.public(), "Enter your email and password.");
        assert_eq!(transport.counts().0, 0);

        transport.set_sign_in(Err(AuthError::InvalidCredentials));
        let error = sign_in_impl(
            &state,
            &store,
            &transport,
            &config,
            "secret-email@example.com",
            "secret-password",
        )
        .await
        .unwrap_err();
        let message = error.public();
        assert_eq!(message, "Incorrect email or password.");
        assert!(!message.contains("secret"));
        assert!(!message.contains("example.com"));
        assert!(!is_authenticated_in(&state));
        assert!(store.load().unwrap().is_none());
    }

    #[tokio::test]
    async fn sign_in_get_user_failure_does_not_persist_and_revokes() {
        let state = AuthState::new();
        let store = MemoryStore::default();
        let transport = MockTransport::new();
        let config = test_config();
        transport.set_sign_in(Ok(tokens("access-1", "refresh-1", 3600)));
        transport.push_user(Err(AuthError::Unavailable));

        let error = sign_in_impl(
            &state,
            &store,
            &transport,
            &config,
            "person@example.com",
            "pw",
        )
        .await
        .unwrap_err();
        assert_eq!(error, AuthError::Unavailable);
        assert!(!is_authenticated_in(&state));
        assert!(store.load().unwrap().is_none());
        assert_eq!(store.saves.load(Ordering::SeqCst), 0);
        assert_eq!(transport.counts().3, 1);
    }

    #[test]
    fn public_gate_and_current_user_id_start_signed_out() {
        assert!(!is_authenticated());
        assert_eq!(current_user_id(), None);
    }

    #[tokio::test]
    async fn gate_freshness_is_bounded_with_grace_and_heartbeat_revalidates() {
        let state = AuthState::new();
        let store = MemoryStore::default();
        let transport = MockTransport::new();
        let config = test_config();
        transport.set_sign_in(Ok(tokens("access-1", "refresh-1", 3600)));
        transport.push_user(Ok(user()));
        sign_in_impl(
            &state,
            &store,
            &transport,
            &config,
            "person@example.com",
            "pw",
        )
        .await
        .unwrap();
        transport.reset_counts();

        // Fresh session passes the gate and yields the user id.
        assert!(is_authenticated_in(&state));
        assert_eq!(
            fresh_validated_session(&state).map(|session| session.user_id),
            Some("user-1".to_string())
        );

        // Past VALIDATION_TTL but inside the gate grace window: the gate still
        // accepts the session (UI heartbeat has time to refresh it).
        {
            let mut guard = state.memory.lock();
            guard.as_mut().unwrap().validated_at =
                Some(Instant::now() - VALIDATION_TTL - Duration::from_secs(1));
        }
        assert!(is_authenticated_in(&state));
        assert_eq!(
            fresh_validated_session(&state).map(|session| session.user_id),
            Some("user-1".to_string())
        );

        // A status heartbeat revalidates via getUser and renews freshness.
        transport.push_user(Ok(user()));
        let status = status_impl(&state, &store, &transport, &config)
            .await
            .unwrap();
        assert_eq!(status.user_id.as_deref(), Some("user-1"));
        assert_eq!(transport.counts(), (0, 0, 1, 0));
        assert!(is_authenticated_in(&state));
        assert_eq!(
            fresh_validated_session(&state).map(|session| session.user_id),
            Some("user-1".to_string())
        );

        // Past the bounded gate freshness window: the gate fails closed even
        // though the access token has not reached its nominal expiry.
        {
            let mut guard = state.memory.lock();
            guard.as_mut().unwrap().validated_at =
                Some(Instant::now() - GATE_FRESHNESS - Duration::from_secs(1));
        }
        assert!(!is_authenticated_in(&state));
        assert!(fresh_validated_session(&state).is_none());

        // Another heartbeat can still restore the validated state.
        transport.push_user(Ok(user()));
        let status = status_impl(&state, &store, &transport, &config)
            .await
            .unwrap();
        assert_eq!(status.user_id.as_deref(), Some("user-1"));
        assert!(is_authenticated_in(&state));
        assert_eq!(
            fresh_validated_session(&state).map(|session| session.user_id),
            Some("user-1".to_string())
        );

        // Expiry still closes the gate regardless of validation freshness.
        {
            let mut guard = state.memory.lock();
            guard.as_mut().unwrap().expires_at_ms = now_ms() - 1;
        }
        assert!(!is_authenticated_in(&state));
        assert!(fresh_validated_session(&state).is_none());
    }

    #[tokio::test]
    async fn sign_in_refuses_to_overwrite_different_account_without_sign_out() {
        let state = AuthState::new();
        let store = MemoryStore::default();
        let transport = MockTransport::new();
        let config = test_config();
        transport.set_sign_in(Ok(tokens("access-1", "refresh-1", 3600)));
        transport.push_user(Ok(user()));
        sign_in_impl(
            &state,
            &store,
            &transport,
            &config,
            "person@example.com",
            "pw",
        )
        .await
        .unwrap();
        transport.reset_counts();

        let other = user_with("user-2", "other@example.com");
        transport.set_sign_in(Ok(tokens_for(&other, "access-new", "refresh-2", 3600)));
        transport.push_user(Ok(other.clone()));
        let error = sign_in_impl(
            &state,
            &store,
            &transport,
            &config,
            "other@example.com",
            "pw2",
        )
        .await
        .unwrap_err();
        assert_eq!(error, AuthError::AccountMismatch);
        assert_eq!(
            error.public(),
            "Sign out of the current Aleph account before signing in to another."
        );

        // Existing account, stored refresh token and gate state are untouched;
        // the newly created server session was revoked.
        let stored = store.load().unwrap().unwrap();
        assert_eq!(stored.user_id, "user-1");
        assert_eq!(stored.refresh_token, "refresh-1");
        assert_eq_fresh_user(&state, "user-1");
        assert_eq!(
            transport.last_logout_access().as_deref(),
            Some("access-new")
        );
        assert_eq!(
            access_token_impl(&state, &store, &transport, &config)
                .await
                .unwrap(),
            "access-1"
        );

        // Explicit sign-out then allows the other account to sign in.
        sign_out_impl(&state, &store, &transport, Some(&config))
            .await
            .unwrap();
        assert!(!is_authenticated_in(&state));
        transport.reset_counts();
        transport.set_sign_in(Ok(tokens_for(&other, "access-2", "refresh-2", 3600)));
        transport.push_user(Ok(other));
        let status = sign_in_impl(
            &state,
            &store,
            &transport,
            &config,
            "other@example.com",
            "pw2",
        )
        .await
        .unwrap();
        assert_eq!(status.user_id.as_deref(), Some("user-2"));
        let stored = store.load().unwrap().unwrap();
        assert_eq!(stored.user_id, "user-2");
        assert_eq!(stored.refresh_token, "refresh-2");
        assert_eq!(
            access_token_impl(&state, &store, &transport, &config)
                .await
                .unwrap(),
            "access-2"
        );
    }

    fn assert_eq_fresh_user(state: &AuthState, expected: &str) {
        assert_eq!(
            fresh_validated_session(state).map(|session| session.user_id),
            Some(expected.to_string())
        );
    }

    #[tokio::test]
    async fn logout_closes_gate_immediately_and_beats_inflight_refresh() {
        let state = Arc::new(AuthState::new());
        let store = Arc::new(MemoryStore::default());
        let transport = Arc::new(MockTransport::with_delay(Duration::from_millis(150)));
        let config = test_config();

        transport.set_sign_in(Ok(tokens("access-1", "refresh-1", 3600)));
        transport.push_user(Ok(user()));
        sign_in_impl(
            &state,
            &*store,
            &*transport,
            &config,
            "person@example.com",
            "pw",
        )
        .await
        .unwrap();
        transport.reset_counts();
        {
            let mut guard = state.memory.lock();
            guard.as_mut().unwrap().expires_at_ms = now_ms() + 1_000;
        }
        transport.push_refresh(Ok(tokens("access-2", "refresh-2", 3600)));
        transport.push_user(Ok(user()));

        let access_state = state.clone();
        let access_store = store.clone();
        let access_transport = transport.clone();
        let access_config = config.clone();
        let access_task = tokio::spawn(async move {
            access_token_impl(
                &access_state,
                &*access_store,
                &*access_transport,
                &access_config,
            )
            .await
        });

        // Wait until the refresh request is actually in flight (holding the lock).
        let mut started = false;
        for _ in 0..100 {
            if transport.counts().1 == 1 {
                started = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(started, "refresh should have started");
        assert!(is_authenticated_in(&state));

        let out_state = state.clone();
        let out_store = store.clone();
        let out_transport = transport.clone();
        let out_config = config.clone();
        let out_task = tokio::spawn(async move {
            sign_out_impl(&out_state, &*out_store, &*out_transport, Some(&out_config)).await
        });

        // Sign-out must close the gate immediately even though the refresh
        // still holds the session lock.
        let mut closed_while_inflight = false;
        for _ in 0..50 {
            if !is_authenticated_in(&state) && fresh_validated_session(&state).is_none() {
                closed_while_inflight = transport.counts().1 == 1;
                break;
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        assert!(
            closed_while_inflight,
            "gate should close while refresh is in flight"
        );

        let access_result = access_task.await.unwrap();
        assert!(access_result.is_err());
        let out = out_task.await.unwrap().unwrap();
        assert_eq!(out, AlephAuthStatus::signed_out());
        assert!(!is_authenticated_in(&state));
        assert!(fresh_validated_session(&state).is_none());
        assert!(store.load().unwrap().is_none());
    }

    #[tokio::test]
    async fn stale_memory_without_stored_session_is_dropped() {
        let state = AuthState::new();
        let store = MemoryStore::default();
        let transport = MockTransport::new();
        let config = test_config();
        *state.memory.lock() = Some(MemorySession {
            access_token: "stale-access".to_string(),
            expires_at_ms: now_ms() + 3_600_000,
            user_id: "user-1".to_string(),
            email: Some("person@example.com".to_string()),
            validated_at: Some(Instant::now()),
        });
        assert!(is_authenticated_in(&state));
        assert_eq!(
            access_token_impl(&state, &store, &transport, &config)
                .await
                .unwrap_err(),
            AuthError::NotSignedIn
        );
        assert!(!is_authenticated_in(&state));
    }

    /* ----- Real reqwest transport against a loopback GoTrue mock ---------- */

    #[derive(Debug, Clone)]
    struct CapturedRequest {
        method: String,
        path: String,
        apikey: Option<String>,
        authorization: Option<String>,
        body: String,
    }

    async fn read_http_request(socket: &mut TcpStream) -> Option<CapturedRequest> {
        let mut buffer = Vec::new();
        let mut chunk = [0u8; 2048];
        let header_end;
        loop {
            let read = socket.read(&mut chunk).await.ok()?;
            if read == 0 {
                return None;
            }
            buffer.extend_from_slice(&chunk[..read]);
            if let Some(position) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
                header_end = position + 4;
                break;
            }
            if buffer.len() > 64 * 1024 {
                return None;
            }
        }
        let head = String::from_utf8_lossy(&buffer[..header_end]).to_string();
        let mut lines = head.split("\r\n");
        let mut request_line = lines.next()?.split_whitespace();
        let method = request_line.next()?.to_string();
        let path = request_line.next()?.to_string();
        let mut content_length = 0usize;
        let mut apikey = None;
        let mut authorization = None;
        for line in lines {
            if let Some((name, value)) = line.split_once(':') {
                let name = name.trim().to_ascii_lowercase();
                let value = value.trim();
                match name.as_str() {
                    "content-length" => content_length = value.parse().ok()?,
                    "apikey" => apikey = Some(value.to_string()),
                    "authorization" => authorization = Some(value.to_string()),
                    _ => {}
                }
            }
        }
        while buffer.len() < header_end + content_length {
            let read = socket.read(&mut chunk).await.ok()?;
            if read == 0 {
                return None;
            }
            buffer.extend_from_slice(&chunk[..read]);
        }
        let body =
            String::from_utf8_lossy(&buffer[header_end..header_end + content_length]).to_string();
        Some(CapturedRequest {
            method,
            path,
            apikey,
            authorization,
            body,
        })
    }

    async fn start_http_mock(
        responses: Vec<(u16, String)>,
    ) -> (
        String,
        Arc<Mutex<Vec<CapturedRequest>>>,
        tokio::task::JoinHandle<()>,
    ) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let captured = Arc::new(Mutex::new(Vec::new()));
        let captured_by_server = captured.clone();
        let handle = tokio::spawn(async move {
            for (status, body) in responses {
                let (mut socket, _) = listener.accept().await.unwrap();
                let request = read_http_request(&mut socket).await.unwrap();
                captured_by_server.lock().push(request);
                let reason = match status {
                    200 => "OK",
                    204 => "No Content",
                    400 => "Bad Request",
                    401 => "Unauthorized",
                    _ => "Error",
                };
                let response = format!(
                    "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                socket.write_all(response.as_bytes()).await.unwrap();
                let _ = socket.shutdown().await;
            }
        });
        (format!("http://{address}"), captured, handle)
    }

    #[tokio::test]
    async fn reqwest_transport_uses_gotrue_endpoints_and_headers() {
        let sign_in_body = r#"{"access_token":"access-1","refresh_token":"refresh-1","expires_in":3600,"user":{"id":"user-1","email":"person@example.com"}}"#.to_string();
        let user_body = r#"{"id":"user-1","email":"person@example.com"}"#.to_string();
        let refresh_body = r#"{"access_token":"access-2","refresh_token":"refresh-2","expires_in":3600,"user":{"id":"user-1","email":"person@example.com"}}"#.to_string();
        let (base_url, captured, server) = start_http_mock(vec![
            (200, sign_in_body),
            (200, user_body.clone()),
            (200, refresh_body),
            (200, user_body),
            (204, String::new()),
        ])
        .await;

        let config = SupabaseConfig {
            base_url,
            publishable_key: "sb_publishable_loopback".to_string(),
        };
        let state = AuthState::new();
        let store = MemoryStore::default();
        let transport = ReqwestTransport;

        let status = sign_in_impl(
            &state,
            &store,
            &transport,
            &config,
            "person@example.com",
            "correct horse",
        )
        .await
        .unwrap();
        assert_eq!(status.user_id.as_deref(), Some("user-1"));
        assert!(is_authenticated_in(&state));
        assert_eq!(
            access_token_impl(&state, &store, &transport, &config)
                .await
                .unwrap(),
            "access-1"
        );

        // Force a refresh through the real HTTP path.
        {
            let mut guard = state.memory.lock();
            guard.as_mut().unwrap().expires_at_ms = now_ms() + 1_000;
        }
        assert_eq!(
            access_token_impl(&state, &store, &transport, &config)
                .await
                .unwrap(),
            "access-2"
        );
        assert_eq!(store.load().unwrap().unwrap().refresh_token, "refresh-2");
        assert_eq!(
            sign_out_impl(&state, &store, &transport, Some(&config))
                .await
                .unwrap(),
            AlephAuthStatus::signed_out()
        );
        assert!(store.load().unwrap().is_none());

        server.await.unwrap();
        let requests = captured.lock().clone();
        assert_eq!(requests.len(), 5);

        assert_eq!(requests[0].method, "POST");
        assert_eq!(requests[0].path, "/auth/v1/token?grant_type=password");
        assert_eq!(
            requests[0].apikey.as_deref(),
            Some("sb_publishable_loopback")
        );
        let sign_in_json: Value = serde_json::from_str(&requests[0].body).unwrap();
        assert_eq!(sign_in_json["email"], "person@example.com");
        assert_eq!(sign_in_json["password"], "correct horse");

        assert_eq!(requests[1].method, "GET");
        assert_eq!(requests[1].path, "/auth/v1/user");
        assert_eq!(
            requests[1].authorization.as_deref(),
            Some("Bearer access-1")
        );
        assert_eq!(
            requests[1].apikey.as_deref(),
            Some("sb_publishable_loopback")
        );

        assert_eq!(requests[2].method, "POST");
        assert_eq!(requests[2].path, "/auth/v1/token?grant_type=refresh_token");
        let refresh_json: Value = serde_json::from_str(&requests[2].body).unwrap();
        assert_eq!(refresh_json["refresh_token"], "refresh-1");

        assert_eq!(requests[3].method, "GET");
        assert_eq!(requests[3].path, "/auth/v1/user");
        assert_eq!(
            requests[3].authorization.as_deref(),
            Some("Bearer access-2")
        );

        assert_eq!(requests[4].method, "POST");
        assert_eq!(requests[4].path, "/auth/v1/logout?scope=local");
        assert_eq!(
            requests[4].authorization.as_deref(),
            Some("Bearer access-2")
        );
    }

    #[tokio::test]
    async fn reqwest_transport_maps_auth_failures_without_leaking_body() {
        let secret_body =
            r#"{"error":"invalid_grant","error_description":"secret-password-was-wrong"}"#
                .to_string();
        let (base_url, _captured, server) = start_http_mock(vec![(400, secret_body)]).await;
        let config = SupabaseConfig {
            base_url,
            publishable_key: "sb_publishable_loopback".to_string(),
        };
        let transport = ReqwestTransport;
        let error = transport
            .sign_in_password(&config, "person@example.com", "secret-password")
            .await
            .err()
            .unwrap();
        server.await.unwrap();
        assert_eq!(error, AuthError::InvalidCredentials);
        assert_eq!(error.public(), "Incorrect email or password.");
        assert!(!error.public().contains("secret"));
    }
}
