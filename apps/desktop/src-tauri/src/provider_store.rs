//! Unified provider credential store (user-global DB) plus endpoint
//! resolution for harness LLM calls.
//!
//! `resolve_endpoint_from_store` prefers stored credentials, then falls back
//! to the on-disk `crate::config::AppConfig` keys, then to built-in defaults.
//! API keys are encrypted at rest with `crate::db::encrypt_content` and never
//! returned by the Tauri commands (only `has_key`).

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant, SystemTime};

use lazy_static::lazy_static;
use parking_lot::Mutex;
use rusqlite::params;
use serde::{Deserialize, Serialize};

/// How long a memoized credential row or parsed config may live without an
/// explicit invalidation. Every write path in this module invalidates
/// immediately; the TTL only bounds staleness from a change made elsewhere
/// (another process editing the DB or `config.toml`).
const PROVIDER_CACHE_TTL: Duration = Duration::from_secs(10 * 60);

/// One warmup per provider per window. The command is fired from focus
/// events, which are cheap to send and must stay cheap to serve.
const WARM_COOLDOWN: Duration = Duration::from_secs(30);

/// Non-secret result of the last entitlement check for a saved credential.
///
/// `ModelsUnavailable` is deliberately distinct from `InvalidCredential` and
/// `NetworkUnavailable`: a key can be accepted while the plan cannot call the
/// Provider API. Missing values from older rows mean `Available`.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderAvailability {
    #[default]
    Available,
    ModelsUnavailable,
    InvalidCredential,
    NetworkUnavailable,
}

impl ProviderAvailability {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Available => "available",
            Self::ModelsUnavailable => "models_unavailable",
            Self::InvalidCredential => "invalid_credential",
            Self::NetworkUnavailable => "network_unavailable",
        }
    }

    pub fn from_db(value: Option<&str>) -> Self {
        match value.map(str::trim) {
            Some("models_unavailable") => Self::ModelsUnavailable,
            Some("invalid_credential") => Self::InvalidCredential,
            Some("network_unavailable") => Self::NetworkUnavailable,
            _ => Self::Available,
        }
    }

    pub fn is_available(self) -> bool {
        self == Self::Available
    }
}

/// The safe, static reason shown beside an availability state. Never stores a
/// provider response body.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderAvailabilityReason {
    PlanUpgradeRequired,
    CredentialRejected,
    NetworkError,
    RateLimited,
    ServiceUnavailable,
}

impl ProviderAvailabilityReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::PlanUpgradeRequired => "plan_upgrade_required",
            Self::CredentialRejected => "credential_rejected",
            Self::NetworkError => "network_error",
            Self::RateLimited => "rate_limited",
            Self::ServiceUnavailable => "service_unavailable",
        }
    }

    pub fn from_db(value: Option<&str>) -> Option<Self> {
        match value.map(str::trim) {
            Some("plan_upgrade_required") => Some(Self::PlanUpgradeRequired),
            Some("credential_rejected") => Some(Self::CredentialRejected),
            Some("network_error") => Some(Self::NetworkError),
            Some("rate_limited") => Some(Self::RateLimited),
            Some("service_unavailable") => Some(Self::ServiceUnavailable),
            _ => None,
        }
    }

    pub fn user_message(self) -> &'static str {
        match self {
            Self::PlanUpgradeRequired => {
                "Provider API access is not included in this plan. Add credits or upgrade to GOAT."
            }
            Self::CredentialRejected => "The provider rejected this key. Reconnect with a new key.",
            Self::NetworkError => {
                "The provider could not be reached. Retest when the network is back."
            }
            Self::RateLimited => "The provider is rate limiting this account. Retest later.",
            Self::ServiceUnavailable => {
                "The provider could not serve the test request. Retest later."
            }
        }
    }
}

/// A provider credential row from the global DB.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderCredential {
    pub provider: String,
    pub api_key: Option<String>,
    pub base_url: Option<String>,
    pub model: Option<String>,
    pub thinking_mode: Option<String>,
    pub thinking_level: Option<String>,
    pub availability: ProviderAvailability,
    pub availability_reason: Option<ProviderAvailabilityReason>,
    pub availability_checked_at: Option<i64>,
}

fn db_conn() -> Result<crate::db::DbPooledConn, String> {
    let app = crate::agent::permission_store::app_handle()
        .ok_or_else(|| "HARU app handle not initialized".to_string())?;
    crate::db::get_global_db_connection(app)
}

/// PRAGMA-guarded additive migration: adds a column to an existing table when
/// it is missing (older DBs predate the `provider_credentials` thinking cols).
fn ensure_column(
    conn: &rusqlite::Connection,
    table: &str,
    col: &str,
    decl: &str,
) -> Result<(), String> {
    let mut stmt = conn
        .prepare(&format!("PRAGMA table_info({table})"))
        .map_err(|e| e.to_string())?;
    let cols: Vec<String> = stmt
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(|e| e.to_string())?
        .collect::<Result<_, _>>()
        .map_err(|e| e.to_string())?;
    drop(stmt);
    if !cols.iter().any(|c| c == col) {
        conn.execute(&format!("ALTER TABLE {table} ADD COLUMN {col} {decl}"), [])
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn ensure_credential_columns(conn: &rusqlite::Connection) -> Result<(), String> {
    ensure_column(conn, "provider_credentials", "thinking_mode", "TEXT")?;
    ensure_column(conn, "provider_credentials", "thinking_level", "TEXT")?;
    ensure_column(conn, "provider_credentials", "availability", "TEXT")?;
    ensure_column(conn, "provider_credentials", "availability_reason", "TEXT")?;
    ensure_column(
        conn,
        "provider_credentials",
        "availability_checked_at",
        "INTEGER",
    )?;
    ensure_column(conn, "provider_credentials", "auth_source", "TEXT")?;
    Ok(())
}

/// Prepare a credential-row query; falls back to the legacy shape when the
/// newer columns have not been migrated in yet.
fn prepare_credential_query<'a>(
    conn: &'a rusqlite::Connection,
    where_clause: &str,
    order_clause: &str,
) -> Result<rusqlite::Statement<'a>, rusqlite::Error> {
    let extended = format!(
        "SELECT provider, api_key, base_url, model, thinking_mode, thinking_level,
                availability, availability_reason, availability_checked_at, auth_source
         FROM provider_credentials {where_clause} {order_clause}"
    );
    conn.prepare(&extended).or_else(|_| {
        conn.prepare(&format!(
            "SELECT provider, api_key, base_url, model, NULL, NULL, NULL, NULL, NULL, NULL
             FROM provider_credentials {where_clause} {order_clause}"
        ))
    })
}

/// One credential row exactly as stored. The API key travels as the encrypted
/// blob from the DB and is only decrypted per call in [`CredentialRow::into_credential`],
/// so no cache ever holds plaintext.
#[derive(Debug, Clone)]
struct CredentialRow {
    provider: String,
    encrypted_key: Option<String>,
    base_url: Option<String>,
    model: Option<String>,
    thinking_mode: Option<String>,
    thinking_level: Option<String>,
    availability: ProviderAvailability,
    availability_reason: Option<ProviderAvailabilityReason>,
    availability_checked_at: Option<i64>,
    /// Where the key came from, e.g. `opencode-account` for an account mirror.
    auth_source: Option<String>,
}

impl CredentialRow {
    fn into_credential(self) -> ProviderCredential {
        let api_key = self
            .encrypted_key
            .as_deref()
            .and_then(|sealed| crate::db::decrypt_content(sealed).ok());
        ProviderCredential {
            provider: self.provider,
            api_key,
            base_url: self.base_url,
            model: self.model,
            thinking_mode: self.thinking_mode,
            thinking_level: self.thinking_level,
            availability: self.availability,
            availability_reason: self.availability_reason,
            availability_checked_at: self.availability_checked_at,
        }
    }
}

/// Whether a stored row may act as this provider's credential.
///
/// The OpenCode account token may mirror into both the `opencode` (Zen) and
/// `opencode-go` rows, so an `opencode-account` auth source is allowed for
/// either provider. A real manually-saved Go key is protected at write time by
/// `preserve_existing_key`, not by refusing the mirror here.
fn credential_row_allowed(_provider: &str, _auth_source: Option<&str>) -> bool {
    true
}

/// Read one credential row from the global DB (blocking).
fn read_credential_row(provider: &str) -> Option<CredentialRow> {
    let conn = db_conn().ok()?;
    let _ = ensure_credential_columns(&conn);
    let mut stmt = prepare_credential_query(&conn, "WHERE provider = ?1", "").ok()?;
    let mut rows = stmt
        .query_map(params![provider], |row| {
            let availability_raw: Option<String> = row.get(6)?;
            let reason_raw: Option<String> = row.get(7)?;
            Ok(CredentialRow {
                provider: row.get(0)?,
                encrypted_key: row.get(1)?,
                base_url: row.get(2)?,
                model: row.get(3)?,
                thinking_mode: row.get(4)?,
                thinking_level: row.get(5)?,
                availability: ProviderAvailability::from_db(availability_raw.as_deref()),
                availability_reason: ProviderAvailabilityReason::from_db(reason_raw.as_deref()),
                availability_checked_at: row.get(8)?,
                auth_source: row.get(9)?,
            })
        })
        .ok()?;
    let Some(Ok(row)) = rows.next() else {
        return None;
    };
    if !credential_row_allowed(&row.provider, row.auth_source.as_deref()) {
        return None;
    }
    Some(row)
}

#[derive(Debug, Clone)]
struct CachedCredential {
    row: CredentialRow,
    at: Instant,
}

/// Memoized credential rows, keyed by provider.
///
/// A miss costs a DB pool checkout, a query and an AES decrypt on every turn,
/// sub-agent and model probe. Entries hold the sealed key only.
#[derive(Default)]
struct CredentialCache {
    generation: u64,
    entries: HashMap<String, CachedCredential>,
}

impl CredentialCache {
    fn get(&self, provider: &str, now: Instant) -> Option<CredentialRow> {
        let entry = self.entries.get(provider)?;
        if now.saturating_duration_since(entry.at) >= PROVIDER_CACHE_TTL {
            return None;
        }
        Some(entry.row.clone())
    }

    /// `seen_generation` is the generation observed *before* the row was read.
    /// If a write invalidated the cache meanwhile, the freshly read row may
    /// already be stale, so it is dropped instead of re-inserted.
    fn put(&mut self, provider: &str, row: CredentialRow, seen_generation: u64, now: Instant) {
        if seen_generation != self.generation {
            return;
        }
        self.entries
            .retain(|_, entry| now.saturating_duration_since(entry.at) < PROVIDER_CACHE_TTL);
        self.entries
            .insert(provider.to_string(), CachedCredential { row, at: now });
    }

    fn invalidate(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.entries.clear();
    }
}

/// Cheap change detector for `config.toml`: one stat per resolve instead of a
/// read + line parse, and an edit is still picked up without a restart.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct ConfigStamp {
    modified: Option<SystemTime>,
    len: u64,
}

fn config_stamp() -> ConfigStamp {
    match std::fs::metadata(crate::config::config_file()) {
        Ok(meta) => ConfigStamp {
            modified: meta.modified().ok(),
            len: meta.len(),
        },
        Err(_) => ConfigStamp::default(),
    }
}

lazy_static! {
    static ref CREDENTIAL_CACHE: Mutex<CredentialCache> = Mutex::new(CredentialCache::default());
    static ref CONFIG_MEMO: Mutex<Option<(ConfigStamp, crate::config::AppConfig)>> =
        Mutex::new(None);
}

/// Drop every memoized provider fact. Every write path in this module calls
/// it; a `config.toml` edit made elsewhere is caught by the file stamp.
pub fn invalidate_provider_caches() {
    CREDENTIAL_CACHE.lock().invalidate();
    *CONFIG_MEMO.lock() = None;
    tracing::debug!(target: "haru::provider_store", "provider caches invalidated");
}

/// `crate::config::load()` memoized until the file changes.
fn config_cached() -> crate::config::AppConfig {
    let stamp = config_stamp();
    if let Some((cached_stamp, config)) = CONFIG_MEMO.lock().as_ref() {
        if cached_stamp == &stamp {
            return config.clone();
        }
    }
    let config = crate::config::load();
    *CONFIG_MEMO.lock() = Some((stamp, config.clone()));
    config
}

/// Look up stored credentials for a provider (encrypted key decrypted).
/// Returns `None` on missing rows or any DB error.
pub fn get_credential(provider: &str) -> Option<ProviderCredential> {
    let provider = provider.trim().to_lowercase();
    let (generation, hit) = {
        let cache = CREDENTIAL_CACHE.lock();
        (cache.generation, cache.get(&provider, Instant::now()))
    };
    if let Some(row) = hit {
        return Some(row.into_credential());
    }
    let row = read_credential_row(&provider)?;
    let credential = row.clone().into_credential();
    CREDENTIAL_CACHE
        .lock()
        .put(&provider, row, generation, Instant::now());
    Some(credential)
}

/// Persist only the typed, non-secret result of an entitlement check.
pub(crate) fn set_availability(
    provider: &str,
    availability: ProviderAvailability,
    reason: Option<ProviderAvailabilityReason>,
) -> Result<(), String> {
    let conn = db_conn()?;
    ensure_column(&conn, "provider_credentials", "availability", "TEXT")?;
    ensure_column(&conn, "provider_credentials", "availability_reason", "TEXT")?;
    ensure_column(
        &conn,
        "provider_credentials",
        "availability_checked_at",
        "INTEGER",
    )?;
    let now = chrono::Utc::now().timestamp_millis();
    conn.execute(
        "UPDATE provider_credentials
         SET availability = ?1, availability_reason = ?2,
             availability_checked_at = ?3, updated_at = ?3
         WHERE provider = ?4",
        params![
            availability.as_str(),
            reason.map(ProviderAvailabilityReason::as_str),
            now,
            provider,
        ],
    )
    .map_err(|e| e.to_string())?;
    // A provider that just became unavailable must not keep serving from the
    // memoized row.
    invalidate_provider_caches();
    Ok(())
}

/// The result of one entitlement probe. The raw provider body never leaves
/// this function; only the typed state and a static reason are retained.
#[derive(Debug, Clone)]
pub(crate) struct ProviderProbe {
    pub availability: ProviderAvailability,
    pub reason: Option<ProviderAvailabilityReason>,
    pub model: Option<String>,
    pub model_count: usize,
    pub latency_ms: u64,
}

impl ProviderProbe {
    fn unavailable(
        availability: ProviderAvailability,
        reason: ProviderAvailabilityReason,
        latency_ms: u64,
    ) -> Self {
        Self {
            availability,
            reason: Some(reason),
            model: None,
            model_count: 0,
            latency_ms,
        }
    }
}

fn classify_model_probe_error(error: &str) -> (ProviderAvailability, ProviderAvailabilityReason) {
    if error.contains("HTTP 401") || error.contains("HTTP 403") {
        (
            ProviderAvailability::InvalidCredential,
            ProviderAvailabilityReason::CredentialRejected,
        )
    } else if error.contains("HTTP 429") {
        (
            ProviderAvailability::NetworkUnavailable,
            ProviderAvailabilityReason::RateLimited,
        )
    } else {
        (
            ProviderAvailability::NetworkUnavailable,
            ProviderAvailabilityReason::NetworkError,
        )
    }
}

/// OpenCode's two providers have different meanings for a rejected list:
/// a Go 403 is a subscription/plan gate, while a Zen 403 is the credential
/// being unable to list models. Neither ever falls back to the other list.
fn classify_opencode_probe_error(
    provider: &str,
    error: &str,
) -> (ProviderAvailability, ProviderAvailabilityReason) {
    if error.contains("HTTP 401") {
        (
            ProviderAvailability::InvalidCredential,
            ProviderAvailabilityReason::CredentialRejected,
        )
    } else if error.contains("HTTP 403") {
        if provider.trim().eq_ignore_ascii_case("opencode-go") {
            (
                ProviderAvailability::ModelsUnavailable,
                ProviderAvailabilityReason::PlanUpgradeRequired,
            )
        } else {
            (
                ProviderAvailability::InvalidCredential,
                ProviderAvailabilityReason::CredentialRejected,
            )
        }
    } else if error.contains("HTTP 429") {
        (
            ProviderAvailability::NetworkUnavailable,
            ProviderAvailabilityReason::RateLimited,
        )
    } else if error.contains("HTTP 5") {
        (
            ProviderAvailability::NetworkUnavailable,
            ProviderAvailabilityReason::ServiceUnavailable,
        )
    } else {
        (
            ProviderAvailability::NetworkUnavailable,
            ProviderAvailabilityReason::NetworkError,
        )
    }
}

/// Probe a provider's credential. Command Code is special: `/models` is public
/// and proves nothing about the key, so the decision comes from a one-token
/// chat request. A documented `upgrade_required` permission error means the key
/// was accepted but the plan cannot call the Provider API.
pub(crate) async fn probe_entitlement(
    provider: &str,
    base_url: &str,
    api_key: &str,
    preferred_model: Option<&str>,
) -> ProviderProbe {
    let started = std::time::Instant::now();
    let provider = provider.trim().to_lowercase();
    if provider == "commandcode" {
        return probe_command_code(base_url, api_key, preferred_model).await;
    }

    match crate::provider_models::fetch_models(&provider, base_url, Some(api_key)).await {
        Ok(models) => {
            let model = preferred_model
                .map(str::to_string)
                .filter(|preferred| models.iter().any(|row| row.id == *preferred))
                .or_else(|| models.first().map(|row| row.id.clone()));
            ProviderProbe {
                availability: ProviderAvailability::Available,
                reason: None,
                model,
                model_count: models.len(),
                latency_ms: started.elapsed().as_millis() as u64,
            }
        }
        Err(error) => {
            let (availability, reason) = classify_model_probe_error(&error);
            ProviderProbe::unavailable(availability, reason, started.elapsed().as_millis() as u64)
        }
    }
}

fn classify_command_code_forbidden(
    body: Option<&serde_json::Value>,
) -> (ProviderAvailability, ProviderAvailabilityReason) {
    let code = body
        .and_then(|value| value.pointer("/error/code"))
        .and_then(|value| value.as_str());
    let kind = body
        .and_then(|value| value.pointer("/error/type"))
        .and_then(|value| value.as_str());
    if code == Some("upgrade_required") && kind == Some("permission_error") {
        (
            ProviderAvailability::ModelsUnavailable,
            ProviderAvailabilityReason::PlanUpgradeRequired,
        )
    } else if kind == Some("authentication_error") {
        (
            ProviderAvailability::InvalidCredential,
            ProviderAvailabilityReason::CredentialRejected,
        )
    } else {
        (
            ProviderAvailability::NetworkUnavailable,
            ProviderAvailabilityReason::ServiceUnavailable,
        )
    }
}

async fn probe_command_code(
    base_url: &str,
    api_key: &str,
    preferred_model: Option<&str>,
) -> ProviderProbe {
    let started = std::time::Instant::now();
    let models =
        match crate::provider_models::fetch_models("commandcode", base_url, Some(api_key)).await {
            Ok(models) if !models.is_empty() => models,
            _ => {
                return ProviderProbe::unavailable(
                    ProviderAvailability::NetworkUnavailable,
                    ProviderAvailabilityReason::ServiceUnavailable,
                    started.elapsed().as_millis() as u64,
                );
            }
        };
    let model = preferred_model
        .map(str::to_string)
        .filter(|preferred| models.iter().any(|row| row.id == *preferred))
        .or_else(|| models.first().map(|row| row.id.clone()));
    let Some(model) = model else {
        return ProviderProbe::unavailable(
            ProviderAvailability::NetworkUnavailable,
            ProviderAvailabilityReason::ServiceUnavailable,
            started.elapsed().as_millis() as u64,
        );
    };

    let client = match reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .redirect(crate::provider_models::same_origin_redirect_policy())
        .build()
    {
        Ok(client) => client,
        Err(_) => {
            return ProviderProbe::unavailable(
                ProviderAvailability::NetworkUnavailable,
                ProviderAvailabilityReason::NetworkError,
                started.elapsed().as_millis() as u64,
            );
        }
    };
    let response = client
        .post(format!(
            "{}/chat/completions",
            base_url.trim_end_matches('/')
        ))
        .header("User-Agent", format!("haru/{}", env!("CARGO_PKG_VERSION")))
        .bearer_auth(api_key)
        .json(&serde_json::json!({
            "model": model,
            "messages": [{ "role": "user", "content": "ping" }],
            "max_tokens": 1,
            "stream": false,
        }))
        .send()
        .await;
    let response = match response {
        Ok(response) => response,
        Err(_) => {
            return ProviderProbe::unavailable(
                ProviderAvailability::NetworkUnavailable,
                ProviderAvailabilityReason::NetworkError,
                started.elapsed().as_millis() as u64,
            );
        }
    };
    let latency_ms = started.elapsed().as_millis() as u64;
    let status = response.status().as_u16();
    if (200..=299).contains(&status) {
        return ProviderProbe {
            availability: ProviderAvailability::Available,
            reason: None,
            model: Some(model),
            model_count: models.len(),
            latency_ms,
        };
    }
    if status == 401 {
        return ProviderProbe::unavailable(
            ProviderAvailability::InvalidCredential,
            ProviderAvailabilityReason::CredentialRejected,
            latency_ms,
        );
    }
    if status == 403 {
        let body = response.json::<serde_json::Value>().await.ok();
        let (availability, reason) = classify_command_code_forbidden(body.as_ref());
        if availability == ProviderAvailability::ModelsUnavailable {
            return ProviderProbe {
                availability,
                reason: Some(reason),
                model: Some(model),
                model_count: models.len(),
                latency_ms,
            };
        }
        return ProviderProbe::unavailable(availability, reason, latency_ms);
    }
    if status == 429 {
        return ProviderProbe::unavailable(
            ProviderAvailability::NetworkUnavailable,
            ProviderAvailabilityReason::RateLimited,
            latency_ms,
        );
    }
    ProviderProbe::unavailable(
        ProviderAvailability::NetworkUnavailable,
        ProviderAvailabilityReason::ServiceUnavailable,
        latency_ms,
    )
}

lazy_static! {
    /// Process-lifetime memo of the config-derived custom base URL.
    /// `default_url` used to re-read + parse `config.toml` synchronously on
    /// every call; config edits are rare and picked up on next app start.
    static ref CONFIG_CUSTOM_URL: String = {
        let config = crate::config::load();
        match config.custom_base_url.as_deref() {
            Some(base) if !base.trim().is_empty() => {
                if base.ends_with("/chat/completions") {
                    base.to_string()
                } else {
                    format!("{}/chat/completions", base.trim_end_matches('/'))
                }
            }
            _ => "https://api.openai.com/v1/chat/completions".to_string(),
        }
    };
}

/// Built-in URL for a provider when no override is configured.
fn default_url(provider: &str) -> String {
    match provider {
        "deepseek" => "https://api.deepseek.com/chat/completions".to_string(),
        "anthropic" => "https://api.anthropic.com/v1/messages".to_string(),
        "opencode" => "https://opencode.ai/inference/openai/v1/chat/completions".to_string(),
        "opencode-go" => "https://opencode.ai/inference/go/openai/v1/chat/completions".to_string(),
        "commandcode" => "https://api.commandcode.ai/provider/v1/chat/completions".to_string(),
        "kimi-code" => "https://api.kimi.com/coding/v1/chat/completions".to_string(),
        "fireworks" => "https://api.fireworks.ai/inference/v1/chat/completions".to_string(),
        "glm-coding" => "https://api.z.ai/api/coding/paas/v4/chat/completions".to_string(),
        "github-copilot" => "https://api.githubcopilot.com/chat/completions".to_string(),
        _ => CONFIG_CUSTOM_URL.clone(),
    }
}

/// Fallback model per provider catalog; "deepseek-chat" for unknown providers.
///
/// OpenCode's served list is authoritative when it is warm - a free runnable
/// model first - so the default never pins an id the provider has retired.
fn fallback_model(provider: &str) -> String {
    crate::provider_models::cached_opencode_default(provider)
        .or_else(|| crate::provider_models::preset(provider).map(|p| p.default_model.to_string()))
        .filter(|m| !m.is_empty())
        .unwrap_or_else(|| "deepseek-chat".to_string())
}

/// Everything one LLM turn needs: where to send it, with what key, using what
/// model.
pub struct ResolvedTurn {
    pub provider: String,
    pub url: String,
    pub api_key: Option<String>,
    pub model: String,
}

/// **The** resolver. Every path that talks to a provider goes through here.
///
/// There used to be three of these. `run_loop.rs` had one, `swarm/runner.rs` had
/// a second, and this module had a third - which was dead code, because both
/// callers had already hand-rolled their own instead of calling it. That is how
/// a key saved through Settings worked for the main agent and failed for every
/// sub-agent: `run_loop.rs` consulted the encrypted credential store and
/// `swarm/runner.rs` read plaintext `config.toml`, so the two paths could not
/// agree about who the user was.
///
/// Precedence, highest first:
/// 1. explicit per-call overrides (`endpoint_url`, `api_key`, `model`) - a caller
///    that was handed a concrete value is not asking to be second-guessed;
/// 2. the encrypted credential store row for the provider, including its own
///    saved `base_url` and `model`;
/// 3. a one-time import of the legacy `AppConfig` key into the encrypted store,
///    for installs that predate it - after which the plaintext file is no longer
///    consulted;
/// 4. the provider catalog's default URL, and its preset default model.
///
/// [`migrate_legacy_credential`] performs step 3.
///
/// Import a pre-encryption `config.toml` key into the encrypted store, once.
///
/// The plaintext fallback used to be read on every turn. That kept working for
/// anyone whose key had only ever been written by `set_config`, but it left the
/// secret sitting in cleartext on disk indefinitely. Importing on first use keeps
/// those installs working while letting the plaintext path go away: after the
/// first resolve the encrypted row wins, so this returns `None` from then on.
///
/// Returns the key that was imported so the caller can use it immediately
/// without waiting on a second read.
fn legacy_config_key(provider: &str, config: &crate::config::AppConfig) -> Option<String> {
    let legacy = match provider {
        "deepseek" => config.deepseek_api_key.clone(),
        "anthropic" => config.anthropic_api_key.clone(),
        "gemini" => config.gemini_api_key.clone(),
        // These have their own key namespace; do not inherit the OpenAI key.
        "opencode" | "opencode-go" | "commandcode" | "kimi-code" | "glm-coding"
        | "github-copilot" | "fireworks" => None,
        _ => config.openai_api_key.clone(),
    };
    legacy.filter(|k| !k.trim().is_empty())
}

fn migrate_legacy_credential(provider: &str, config: &crate::config::AppConfig) -> Option<String> {
    let legacy = legacy_config_key(provider, config)?;

    // Best-effort: if the write fails the key still works this turn, and the next
    // resolve tries again. Failing to migrate must not break the turn.
    if let Err(e) = store_key_only(provider, &legacy) {
        tracing::warn!(
            provider,
            error = %e,
            "could not migrate legacy plaintext API key into the encrypted store; \
             it will be retried on the next turn"
        );
    }
    Some(legacy)
}

/// Write only the encrypted key for a provider, leaving every other column alone.
///
/// Deliberately not [`commands::provider_save_config_sync`]: that clears the
/// columns it is handed `None` for (so Settings can unset a model), which would
/// let a key migration wipe a base URL the user had already configured.
fn store_key_only(provider: &str, key: &str) -> Result<(), String> {
    let conn = db_conn()?;
    let encrypted = crate::db::encrypt_content(key);
    let now = chrono::Utc::now().timestamp_millis();
    conn.execute(
        "INSERT INTO provider_credentials (provider, api_key, updated_at)
         VALUES (?1, ?2, ?3)
         ON CONFLICT(provider) DO UPDATE SET
           api_key = excluded.api_key,
           updated_at = excluded.updated_at",
        params![provider, encrypted, now],
    )
    .map_err(|e| e.to_string())?;
    invalidate_provider_caches();
    Ok(())
}

/// Mirror an OpenCode account token into a provider row.
///
/// The account token may mirror into both the `opencode` (Zen) and
/// `opencode-go` rows; Go can sign in with the OpenCode account like Zen does.
/// `preserve_existing_key` keeps a real key already stored in the row (the Go
/// mirror always passes `true`); the `auth_source` column records that the key
/// is an account mirror so signing out can remove it without deleting a manual
/// key.
pub(crate) fn store_opencode_account(
    provider: &str,
    access: &str,
    base_url: &str,
    model: &str,
    preserve_existing_key: bool,
) -> Result<(), String> {
    let conn = db_conn()?;
    ensure_column(&conn, "provider_credentials", "auth_source", "TEXT")?;
    let encrypted = crate::db::encrypt_content(access);
    let now = chrono::Utc::now().timestamp_millis();
    let model = model.trim();
    let model = (!model.is_empty()).then_some(model);
    if preserve_existing_key {
        conn.execute(
            "INSERT INTO provider_credentials
               (provider, api_key, base_url, model, auth_source, updated_at)
             VALUES (?1, ?2, ?3, ?4, 'opencode-account', ?5)
             ON CONFLICT(provider) DO UPDATE SET
               api_key = CASE
                 WHEN provider_credentials.api_key IS NULL
                   OR provider_credentials.auth_source = 'opencode-account'
                 THEN excluded.api_key ELSE provider_credentials.api_key END,
               base_url = COALESCE(provider_credentials.base_url, excluded.base_url),
               model = COALESCE(NULLIF(provider_credentials.model, ''), excluded.model),
               auth_source = CASE
                 WHEN provider_credentials.api_key IS NULL
                   OR provider_credentials.auth_source = 'opencode-account'
                 THEN 'opencode-account' ELSE provider_credentials.auth_source END,
               updated_at = excluded.updated_at",
            params![provider, encrypted, base_url, model, now],
        )
        .map_err(|e| e.to_string())?;
    } else {
        conn.execute(
            "INSERT INTO provider_credentials
               (provider, api_key, base_url, model, auth_source, updated_at)
             VALUES (?1, ?2, ?3, ?4, 'opencode-account', ?5)
             ON CONFLICT(provider) DO UPDATE SET
               api_key = excluded.api_key,
               base_url = COALESCE(provider_credentials.base_url, excluded.base_url),
               model = COALESCE(NULLIF(provider_credentials.model, ''), excluded.model),
               auth_source = 'opencode-account',
               updated_at = excluded.updated_at",
            params![provider, encrypted, base_url, model, now],
        )
        .map_err(|e| e.to_string())?;
    }
    invalidate_provider_caches();
    Ok(())
}

/// Remove a provider row only when it was created by the OpenCode account
/// mirror. A manually saved key survives sign-out.
pub(crate) fn clear_opencode_mirror(provider: &str) -> Result<(), String> {
    let conn = db_conn()?;
    ensure_column(&conn, "provider_credentials", "auth_source", "TEXT")?;
    let removed = conn
        .execute(
            "DELETE FROM provider_credentials
             WHERE provider = ?1 AND auth_source = 'opencode-account'",
            params![provider],
        )
        .map_err(|e| e.to_string())?;
    if removed > 0 {
        invalidate_provider_caches();
    }
    Ok(())
}

/// Apply a cached model route to the resolved turn URL.
///
/// The route's base is only trusted on the same service as the resolved
/// endpoint (the same rule the request builder applies), so a user's proxy
/// keeps its own URL. The dialect appends the protocol path later, which is
/// what makes a Responses-only or Messages-only model reach the right
/// endpoint instead of Chat Completions.
fn route_turn_url(provider: &str, endpoint: &str, model: &str) -> String {
    let Some(route) = crate::provider_models::cached_model_route(provider, Some(endpoint), model)
    else {
        return endpoint.to_string();
    };
    if !route.supported {
        return endpoint.to_string();
    }
    let Some(base) = route.base_url else {
        return endpoint.to_string();
    };
    if !same_service_origin(endpoint, &base) {
        return endpoint.to_string();
    }
    base
}

/// Same scheme, host and port: a catalog base may replace the resolved URL
/// only when it is a path-family variant of the same service.
fn same_service_origin(endpoint: &str, base: &str) -> bool {
    let (Ok(endpoint_url), Ok(base_url)) = (url::Url::parse(endpoint), url::Url::parse(base))
    else {
        return false;
    };
    endpoint_url.scheme() == base_url.scheme()
        && endpoint_url.host_str() == base_url.host_str()
        && endpoint_url.port_or_known_default() == base_url.port_or_known_default()
}

/// Stored credential provider ids. Best effort: an uninitialized app handle or
/// a database without the table yields an empty list.
fn stored_provider_ids() -> Vec<String> {
    let Some(conn) = db_conn().ok() else {
        return Vec::new();
    };
    let Ok(mut stmt) = conn.prepare("SELECT provider FROM provider_credentials") else {
        return Vec::new();
    };
    let Ok(rows) = stmt.query_map([], |row| row.get::<_, String>(0)) else {
        return Vec::new();
    };
    rows.filter_map(|row| row.ok()).collect()
}

/// Stable provider order for the no-hint fallback: the built-in catalog order
/// first (`provider_models::presets`), then any other provider that has a
/// stored credential row sorted by id, and the custom endpoint last.
fn provider_candidates(config: &crate::config::AppConfig) -> Vec<String> {
    let mut ids: Vec<String> = crate::provider_models::presets()
        .iter()
        .map(|preset| preset.id.clone())
        .collect();
    let mut stored = stored_provider_ids();
    stored.sort();
    for id in stored {
        if !ids.iter().any(|known| known == &id) {
            ids.push(id);
        }
    }
    if config
        .custom_base_url
        .as_deref()
        .map(str::trim)
        .is_some_and(|value| !value.is_empty())
        && !ids.iter().any(|id| id == "custom")
    {
        ids.push("custom".to_string());
    }
    ids
}

/// Whether a provider can actually serve a turn now: an available stored
/// credential carrying a key (or an endpoint for a keyless local provider), or
/// a legacy plaintext key in `config.toml`.
fn provider_has_usable_credential(provider: &str, config: &crate::config::AppConfig) -> bool {
    if let Some(credential) = get_credential(provider) {
        if credential.availability.is_available() {
            if credential
                .api_key
                .as_deref()
                .is_some_and(|key| !key.trim().is_empty())
            {
                return true;
            }
            if !provider_requires_key(provider)
                && credential
                    .base_url
                    .as_deref()
                    .is_some_and(|base| !base.trim().is_empty())
            {
                return true;
            }
        }
    }
    legacy_config_key(provider, config).is_some()
}

/// First candidate with a credential. Pure so the priority is testable
/// without a database.
fn first_configured_provider(
    candidates: &[String],
    has_credential: impl Fn(&str) -> bool,
) -> Option<String> {
    candidates
        .iter()
        .find(|id| has_credential(id.as_str()))
        .cloned()
}

/// Deterministic provider choice for one turn:
/// 1. an explicit request hint,
/// 2. `config.ai_provider`,
/// 3. the first configured provider in [`provider_candidates`] order.
///
/// It never invents a provider: an install with nothing configured is an
/// error, and each caller decides how to surface it.
fn choose_provider(
    provider_hint: Option<&str>,
    config: &crate::config::AppConfig,
) -> Result<String, String> {
    if let Some(hint) = provider_hint.map(str::trim).filter(|p| !p.is_empty()) {
        return Ok(hint.to_lowercase());
    }
    if let Some(configured) = config
        .ai_provider
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty())
    {
        return Ok(configured.to_lowercase());
    }
    let candidates = provider_candidates(config);
    if let Some(found) = first_configured_provider(&candidates, |provider| {
        provider_has_usable_credential(provider, config)
    }) {
        return Ok(found);
    }
    Err(
        "No AI provider is configured. Add a provider key in Settings → Providers and try again."
            .to_string(),
    )
}

/// Normalize and validate a provider id an explicit surface (a Crew room
/// setting) is about to pin. Known ids come from the built-in catalog, the
/// live catalog, a stored credential row or a legacy `config.toml` key.
pub fn validate_provider_choice(raw: &str) -> Result<String, String> {
    let provider = raw.trim().to_lowercase();
    if provider.is_empty() {
        return Err("Provider must not be empty.".to_string());
    }
    if provider.chars().count() > 128 {
        return Err("Provider id is too long (max 128 characters).".to_string());
    }
    let config = config_cached();
    let known = crate::provider_models::preset(&provider).is_some()
        || crate::llm::catalog::resolve_provider(&provider).is_some()
        || get_credential(&provider).is_some()
        || legacy_config_key(&provider, &config).is_some();
    if !known {
        return Err(format!(
            "Unknown provider '{provider}'. Configure it in Settings → Providers first."
        ));
    }
    Ok(provider)
}

/// Infallible resolver kept for callers that only build metadata (warmup,
/// simulation, editor AI). Precedence is [`choose_provider`]'s; "openai" is the
/// historical last resort when nothing is configured.
pub fn resolve_turn(
    provider_hint: Option<&str>,
    endpoint_url: Option<&str>,
    api_key: Option<&str>,
    model: Option<&str>,
) -> ResolvedTurn {
    // Memoized until the file changes: a parse of config.toml used to happen
    // on every turn. Credential rows are memoized the same way in
    // `get_credential`; both caches are invalidated by every write path.
    let config = config_cached();
    let provider = choose_provider(provider_hint, &config).unwrap_or_else(|_| "openai".to_string());
    resolve_turn_for_provider(provider, endpoint_url, api_key, model, &config)
}

/// Runtime resolver: same precedence as [`resolve_turn`], but an install with
/// no configured provider (or a named provider with no usable key) is an
/// explicit error instead of a silent attempt against an unconfigured
/// endpoint.
pub fn resolve_turn_checked(
    provider_hint: Option<&str>,
    endpoint_url: Option<&str>,
    api_key: Option<&str>,
    model: Option<&str>,
) -> Result<ResolvedTurn, String> {
    let config = config_cached();
    let provider = choose_provider(provider_hint, &config)?;
    let turn = resolve_turn_for_provider(provider, endpoint_url, api_key, model, &config);
    if provider_requires_key(&turn.provider) && turn.api_key.is_none() {
        return Err(format!(
            "No usable API key for provider '{}'. Configure it in Settings → Providers, or choose another provider.",
            turn.provider
        ));
    }
    Ok(turn)
}

fn resolve_turn_for_provider(
    provider: String,
    endpoint_url: Option<&str>,
    api_key: Option<&str>,
    model: Option<&str>,
    config: &crate::config::AppConfig,
) -> ResolvedTurn {
    let started = Instant::now();
    let stored = get_credential(&provider);

    // A stored Copilot endpoint is a credential-bearing destination. If it is
    // not one of the exact official hosts, drop the whole credential so the
    // token can never be sent to it. The default public host remains available
    // for a future reconnect; nothing is silently rewritten in the store.
    let stored = if provider == "github-copilot" {
        stored.and_then(|mut credential| match credential.base_url.as_deref() {
            Some(base) => match crate::provider_models::validate_github_copilot_api_base(base) {
                Ok(base) => {
                    credential.base_url = Some(base);
                    Some(credential)
                }
                Err(error) => {
                    tracing::warn!(
                        provider = %provider,
                        error = %error,
                        "refusing a Copilot credential with an untrusted stored endpoint"
                    );
                    None
                }
            },
            None => Some(credential),
        })
    } else {
        stored
    };

    // A blocked provider must not run until a successful retest clears it.
    // Keep the row for the settings UI, but withhold the credential from every
    // runtime path.
    let blocked = stored
        .as_ref()
        .is_some_and(|credential| !credential.availability.is_available());

    // An explicit endpoint override must pass the same check. A bad override
    // is ignored rather than used as the destination for a stored token.
    let explicit_endpoint = endpoint_url
        .map(str::trim)
        .filter(|u| !u.is_empty())
        .map(|u| u.to_string())
        .map(|raw| {
            if provider == "github-copilot" {
                match crate::provider_models::validate_github_copilot_api_base(&raw) {
                    Ok(base) => base,
                    Err(error) => {
                        tracing::warn!(
                            provider = %provider,
                            error = %error,
                            "ignoring an untrusted explicit Copilot endpoint"
                        );
                        default_url(&provider)
                    }
                }
            } else {
                raw
            }
        });

    let url = explicit_endpoint
        .or_else(|| {
            stored
                .as_ref()
                .and_then(|c| c.base_url.clone())
                .filter(|b| !b.trim().is_empty())
        })
        .or_else(|| {
            // A Copilot credential is only ever sent to the official Copilot
            // origin. The global custom endpoint belongs to other providers
            // and must not become a fallback for it.
            if provider == "github-copilot" {
                return None;
            }
            config
                .custom_base_url
                .as_deref()
                .map(str::trim)
                .filter(|b| !b.is_empty())
                .map(|b| b.to_string())
        })
        .map(|base| {
            // A base that already names the endpoint is used verbatim; a bare
            // origin gets the provider's conventional path appended, so a
            // self-hosted or proxy URL works without the user hand-writing it.
            if base.contains("/chat/completions") || base.contains("/messages") {
                base
            } else {
                format!("{}/chat/completions", base.trim_end_matches('/'))
            }
        })
        .unwrap_or_else(|| default_url(&provider));

    let key = if blocked {
        None
    } else {
        api_key
            .map(str::trim)
            .filter(|k| !k.is_empty())
            .map(|k| k.to_string())
            .or_else(|| {
                stored
                    .as_ref()
                    .and_then(|c| c.api_key.clone())
                    .filter(|k| !k.trim().is_empty())
            })
            .or_else(|| migrate_legacy_credential(&provider, config))
            .filter(|k| !k.trim().is_empty())
    };

    let resolved_model = model
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .map(|m| m.to_string())
        .or_else(|| {
            stored
                .as_ref()
                .and_then(|c| c.model.clone())
                .filter(|m| !m.trim().is_empty())
        })
        .or_else(|| {
            if provider == "github-copilot" {
                return None;
            }
            config
                .custom_model
                .as_deref()
                .map(str::trim)
                .filter(|m| !m.is_empty())
                .map(|m| m.to_string())
        })
        .unwrap_or_else(|| fallback_model(&provider));

    // Protocol routing: a cached route can move this turn to the model's own
    // wire API (Responses, Messages, ...) while staying on the same service.
    let url = route_turn_url(&provider, &url, &resolved_model);

    tracing::debug!(
        target: "haru::provider_store",
        provider = %provider,
        blocked,
        elapsed_ms = started.elapsed().as_millis() as u64,
        "turn endpoint resolved"
    );
    ResolvedTurn {
        provider,
        url,
        api_key: key,
        model: resolved_model,
    }
}

/// Resolve `(url, api_key, model)` for a provider.
///
/// A thin wrapper over [`resolve_turn`] for callers that only have a provider
/// name and a per-call model.
pub fn resolve_endpoint_from_store(
    provider: &str,
    custom_model: Option<String>,
) -> (String, Option<String>, String) {
    let r = resolve_turn(Some(provider), None, None, custom_model.as_deref());
    (r.url, r.api_key, r.model)
}

// ---------------------------------------------------------------------------
// Connection warmup
// ---------------------------------------------------------------------------

/// What a warmup call did, as returned to the caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WarmAdmission {
    /// A background warmup was spawned.
    Started,
    /// The same provider is already warming; nothing new was spawned.
    AlreadyInFlight,
    /// Warmed recently enough that another attempt would be waste.
    RecentlyWarmed,
}

impl WarmAdmission {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Started => "started",
            Self::AlreadyInFlight => "already_in_flight",
            Self::RecentlyWarmed => "recently_warmed",
        }
    }
}

/// The non-secret result of one warmup. Deliberately carries no URL, header or
/// body: a warmup must not be able to leak a credential into a log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WarmOutcome {
    Warmed {
        status: Option<u16>,
        elapsed_ms: u64,
    },
    Failed {
        elapsed_ms: u64,
    },
    /// The stored credential is blocked; a denied provider is never reported
    /// as warmed.
    SkippedUnavailable,
    SkippedNoCredential,
}

impl WarmOutcome {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Warmed { .. } => "warmed",
            Self::Failed { .. } => "failed",
            Self::SkippedUnavailable => "skipped_unavailable",
            Self::SkippedNoCredential => "skipped_no_credential",
        }
    }
}

/// Single-flight bookkeeping for warmups. The lock is held only for these
/// fields - never across resolving or the network request - so a warmup can
/// never make a turn wait.
#[derive(Default)]
struct WarmState {
    in_flight: HashSet<String>,
    last_finished: HashMap<String, Instant>,
}

impl WarmState {
    fn admit(&mut self, provider: &str, now: Instant) -> WarmAdmission {
        if self.in_flight.contains(provider) {
            return WarmAdmission::AlreadyInFlight;
        }
        if self
            .last_finished
            .get(provider)
            .is_some_and(|at| now.saturating_duration_since(*at) < WARM_COOLDOWN)
        {
            return WarmAdmission::RecentlyWarmed;
        }
        self.in_flight.insert(provider.to_string());
        WarmAdmission::Started
    }

    fn finish(&mut self, provider: &str, now: Instant) {
        self.in_flight.remove(provider);
        self.last_finished.insert(provider.to_string(), now);
    }
}

lazy_static! {
    static ref WARM_STATE: Mutex<WarmState> = Mutex::new(WarmState::default());
}

type WarmFuture = std::pin::Pin<
    Box<dyn std::future::Future<Output = Result<crate::llm::warmup::WarmReport, String>> + Send>,
>;

fn provider_requires_key(provider: &str) -> bool {
    crate::llm::catalog::resolve_provider(provider)
        .map(|p| p.requires_key && !p.local)
        .unwrap_or(false)
}

/// A provider that is denied or has no usable credential is skipped, never
/// reported as warmed.
fn warm_decision(blocked: bool, requires_key: bool, has_key: bool) -> Option<WarmOutcome> {
    if blocked {
        Some(WarmOutcome::SkippedUnavailable)
    } else if requires_key && !has_key {
        Some(WarmOutcome::SkippedNoCredential)
    } else {
        None
    }
}

/// Resolve one provider's endpoint/auth/model metadata and open one cheap
/// connection so the first turn finds a warm pool.
///
/// Split from the spawn so the decision logic is testable without a network
/// or an app handle: `warm` is the only part that touches the wire.
async fn warm_once(
    requested: Option<String>,
    warm: impl FnOnce(String, String) -> WarmFuture,
) -> WarmOutcome {
    let started = Instant::now();
    // An expiring OpenCode token is refreshed here, off the turn path.
    if matches!(requested.as_deref(), Some("opencode" | "opencode-go")) {
        let _ = crate::opencode_auth::ensure_fresh().await;
    }
    let turn = resolve_turn(requested.as_deref(), None, None, None);
    let credential = get_credential(&turn.provider);
    let blocked = credential
        .as_ref()
        .is_some_and(|credential| !credential.availability.is_available());
    let outcome = match warm_decision(
        blocked,
        provider_requires_key(&turn.provider),
        turn.api_key.is_some(),
    ) {
        Some(skip) => skip,
        None => match warm(turn.url.clone(), turn.provider.clone()).await {
            Ok(report) => WarmOutcome::Warmed {
                status: report.status,
                elapsed_ms: report.elapsed_ms,
            },
            Err(reason) => {
                // Non-fatal by design: the turn that follows pays the
                // handshake it would have paid without warmup.
                tracing::debug!(
                    target: "haru::provider_store",
                    provider = %turn.provider,
                    reason = %reason,
                    "provider warmup failed (non-fatal)"
                );
                WarmOutcome::Failed {
                    elapsed_ms: started.elapsed().as_millis() as u64,
                }
            }
        },
    };
    tracing::info!(
        target: "haru::provider_store",
        provider = %turn.provider,
        outcome = outcome.as_str(),
        elapsed_ms = started.elapsed().as_millis() as u64,
        "provider warmup finished"
    );
    outcome
}

/// Warm the configured (or named) provider in the background.
///
/// Never blocks and never fails the caller: the work runs on the async
/// runtime, duplicate calls are single-flighted, and a failed warmup just
/// leaves the first turn as it was. The first streaming turn never waits for
/// this - it takes no lock the turn needs and opens its own pooled connection.
pub fn warm_provider(provider: Option<&str>) -> WarmAdmission {
    let requested = provider
        .map(|p| p.trim().to_lowercase())
        .filter(|p| !p.is_empty());
    let key = requested.clone().unwrap_or_else(|| "<default>".to_string());
    let admission = WARM_STATE.lock().admit(&key, Instant::now());
    if admission != WarmAdmission::Started {
        tracing::debug!(
            target: "haru::provider_store",
            provider = %key,
            admission = admission.as_str(),
            "provider warmup not started"
        );
        return admission;
    }
    let spawn_key = key.clone();
    tauri::async_runtime::spawn(async move {
        let outcome = warm_once(requested, |url, provider| {
            Box::pin(async move {
                crate::llm::warmup::warm_origin(&url, &provider, crate::llm::warmup::WARM_TIMEOUT)
                    .await
            })
        })
        .await;
        let _ = outcome;
        WARM_STATE.lock().finish(&spawn_key, Instant::now());
    });
    admission
}

/// Tauri commands for managing provider credentials.
pub mod commands {
    use super::*;

    /// Fetch credentials off the async worker: the pool checkout + AES
    /// decrypt are blocking, so they must not run inline on a Tauri command.
    async fn credential_async(provider: String) -> Option<ProviderCredential> {
        tauri::async_runtime::spawn_blocking(move || super::get_credential(&provider))
            .await
            .unwrap_or(None)
    }

    /// Mask a stored row: the raw API key is never exposed.
    fn mask(
        provider: &str,
        has_key: bool,
        base_url: Option<String>,
        model: Option<String>,
        thinking_mode: Option<String>,
        thinking_level: Option<String>,
        availability: ProviderAvailability,
        availability_reason: Option<ProviderAvailabilityReason>,
        availability_checked_at: Option<i64>,
    ) -> serde_json::Value {
        // Never surface a Copilot row that points a token at a non-official
        // host. Reporting it as disconnected also keeps the frontend BYOK
        // path from reading the key and sending it to that endpoint.
        let (has_key, base_url) = if provider == "github-copilot" {
            match base_url.as_deref() {
                Some(base) => {
                    match crate::provider_models::validate_github_copilot_api_base(base) {
                        Ok(base) => (has_key, Some(base)),
                        Err(_) => (false, None),
                    }
                }
                None => (has_key, None),
            }
        } else {
            (has_key, base_url)
        };
        let preset = crate::provider_models::preset(provider);
        serde_json::json!({
            "provider": provider,
            "name": preset.as_ref().map(|p| p.name.clone()).unwrap_or_else(|| provider.to_string()),
            "default_model": preset.as_ref().map(|p| p.default_model),
            "default_base_url": preset.as_ref().map(|p| p.base_url.clone()),
            "has_key": has_key,
            "base_url": base_url,
            "model": model,
            "thinking_mode": thinking_mode,
            "thinking_level": thinking_level,
            "availability": availability.as_str(),
            "availability_reason": availability_reason.map(ProviderAvailabilityReason::as_str),
            "availability_checked_at": availability_checked_at,
            "availability_message": availability_reason.map(ProviderAvailabilityReason::user_message),
        })
    }

    /// Built-in defaults for a provider id, so callers never carry their own
    /// copy of an endpoint or model name.
    #[tauri::command]
    pub fn provider_defaults(provider: String) -> Result<serde_json::Value, String> {
        let provider = provider.trim().to_lowercase();
        let preset = crate::provider_models::preset(&provider)
            .ok_or_else(|| format!("Unknown provider '{provider}'"))?;
        Ok(serde_json::json!({
            "provider": provider,
            "name": preset.name.clone(),
            "base_url": preset.base_url.clone(),
            "model": preset.default_model,
        }))
    }

    /// Upsert credentials for a provider; `None` fields clear the stored value.
    #[tauri::command]
    pub async fn provider_set(
        provider: String,
        api_key: Option<String>,
        base_url: Option<String>,
        model: Option<String>,
    ) -> Result<serde_json::Value, String> {
        tauri::async_runtime::spawn_blocking(move || {
            let provider = provider.trim().to_lowercase();
            if provider.is_empty() {
                return Err("provider must not be empty".to_string());
            }
            let base_url = if provider == "github-copilot" {
                base_url
                    .map(|base| crate::provider_models::validate_github_copilot_api_base(&base))
                    .transpose()?
            } else {
                base_url
            };
            let now = chrono::Utc::now().timestamp_millis();
            let has_key = api_key.is_some();
            let encrypted_key = api_key.map(|key| crate::db::encrypt_content(&key));
            let conn = db_conn()?;
            ensure_column(&conn, "provider_credentials", "availability", "TEXT")?;
            ensure_column(&conn, "provider_credentials", "availability_reason", "TEXT")?;
            ensure_column(
                &conn,
                "provider_credentials",
                "availability_checked_at",
                "INTEGER",
            )?;
            conn.execute(
                "INSERT INTO provider_credentials
                   (provider, api_key, base_url, model, availability,
                    availability_reason, availability_checked_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, 'available', NULL, NULL, ?5)
                 ON CONFLICT(provider) DO UPDATE SET
                   api_key = COALESCE(excluded.api_key, provider_credentials.api_key),
                   base_url = COALESCE(excluded.base_url, provider_credentials.base_url),
                   model = COALESCE(excluded.model, provider_credentials.model),
                   availability = 'available',
                   availability_reason = NULL,
                   availability_checked_at = NULL,
                   updated_at = excluded.updated_at",
                params![provider, encrypted_key, base_url, model, now],
            )
            .map_err(|e| e.to_string())?;
            invalidate_provider_caches();
            crate::cli_bridge::export_provider_to_cli(&provider);
            Ok(mask(
                &provider,
                has_key,
                base_url,
                model,
                None,
                None,
                ProviderAvailability::Available,
                None,
                None,
            ))
        })
        .await
        .map_err(|e| format!("provider_set join failed: {}", e))?
    }

    /// Update only the selected model and thinking preference. Unlike
    /// `provider_save_config`, omitted credentials are never cleared; the model
    /// picker uses this on every selection.
    #[tauri::command]
    pub async fn provider_set_model(
        provider: String,
        model: Option<String>,
        thinking_mode: Option<String>,
        thinking_level: Option<String>,
    ) -> Result<(), String> {
        tauri::async_runtime::spawn_blocking(move || {
            let provider = provider.trim().to_lowercase();
            if provider.is_empty() {
                return Err("provider must not be empty".to_string());
            }
            let conn = db_conn()?;
            ensure_column(&conn, "provider_credentials", "thinking_mode", "TEXT")?;
            ensure_column(&conn, "provider_credentials", "thinking_level", "TEXT")?;
            let now = chrono::Utc::now().timestamp_millis();
            conn.execute(
                "UPDATE provider_credentials
                 SET model = ?1, thinking_mode = ?2, thinking_level = ?3, updated_at = ?4
                 WHERE provider = ?5",
                params![model, thinking_mode, thinking_level, now, provider],
            )
            .map_err(|e| e.to_string())?;
            invalidate_provider_caches();
            crate::cli_bridge::export_provider_to_cli(&provider);
            Ok(())
        })
        .await
        .map_err(|e| format!("provider_set_model join failed: {}", e))?
    }

    /// Get one provider's masked credentials.
    #[tauri::command]
    pub async fn provider_get(provider: String) -> Result<Option<serde_json::Value>, String> {
        tauri::async_runtime::spawn_blocking(move || {
            let provider = provider.trim().to_lowercase();
            let conn = db_conn()?;
            ensure_credential_columns(&conn)?;
            let mut stmt = prepare_credential_query(&conn, "WHERE provider = ?1", "")
                .map_err(|e| e.to_string())?;
            let mut rows = stmt
                .query_map(params![provider], |row| {
                    let provider_id: String = row.get(0)?;
                    let stored_key: Option<String> = row.get(1)?;
                    let base_url: Option<String> = row.get(2)?;
                    let model: Option<String> = row.get(3)?;
                    let thinking_mode: Option<String> = row.get(4)?;
                    let thinking_level: Option<String> = row.get(5)?;
                    let availability_raw: Option<String> = row.get(6)?;
                    let reason_raw: Option<String> = row.get(7)?;
                    let checked_at: Option<i64> = row.get(8)?;
                    let auth_source: Option<String> = row.get(9)?;
                    Ok(
                        credential_row_allowed(&provider_id, auth_source.as_deref()).then(|| {
                            mask(
                                &provider_id,
                                stored_key.as_deref().is_some_and(|k| !k.is_empty()),
                                base_url,
                                model,
                                thinking_mode,
                                thinking_level,
                                ProviderAvailability::from_db(availability_raw.as_deref()),
                                ProviderAvailabilityReason::from_db(reason_raw.as_deref()),
                                checked_at,
                            )
                        }),
                    )
                })
                .map_err(|e| e.to_string())?;
            match rows.next() {
                Some(row) => row.map_err(|e| e.to_string()),
                None => Ok(None),
            }
        })
        .await
        .map_err(|e| format!("provider_get join failed: {}", e))?
    }

    /// Read one provider's plaintext key.
    ///
    /// This is the only command that returns a secret, and it exists because the
    /// BYOK path in the webview has to sign its own requests. It is a deliberate
    /// narrowing of the "keys never leave Rust" property that `provider_list` /
    /// `provider_get` uphold by masking - but it is a *narrowing*, not a reversal:
    /// the webview already held this key, it just held it in plaintext
    /// `localStorage` where it survived on disk indefinitely. Here it is fetched
    /// on demand, lives in memory only, and is never persisted.
    ///
    /// Prefer `provider_list` for anything that does not sign a request.
    #[tauri::command]
    pub async fn provider_get_key(provider: String) -> Result<Option<String>, String> {
        let provider = provider.trim().to_lowercase();
        if provider.is_empty() {
            return Ok(None);
        }
        let credential = get_credential(&provider);
        if credential
            .as_ref()
            .is_some_and(|credential| !credential.availability.is_available())
        {
            return Ok(None);
        }
        if provider == "github-copilot" {
            if let Some(base) = credential
                .as_ref()
                .and_then(|credential| credential.base_url.as_deref())
            {
                if crate::provider_models::validate_github_copilot_api_base(base).is_err() {
                    return Ok(None);
                }
            }
        }
        Ok(credential.and_then(|c| c.api_key).filter(|k| !k.is_empty()))
    }

    /// List all providers' masked credentials.
    #[tauri::command]
    pub async fn provider_list() -> Result<Vec<serde_json::Value>, String> {
        // Repair an OpenCode account whose key column was cleared by an older
        // model-only save before reporting connection state.
        let _ = crate::opencode_auth::sync_from_account();
        tauri::async_runtime::spawn_blocking(move || {
            let conn = db_conn()?;
            ensure_credential_columns(&conn)?;
            let mut stmt = prepare_credential_query(&conn, "", "ORDER BY provider ASC")
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([], |row| {
                    let provider_id: String = row.get(0)?;
                    let stored_key: Option<String> = row.get(1)?;
                    let base_url: Option<String> = row.get(2)?;
                    let model: Option<String> = row.get(3)?;
                    let thinking_mode: Option<String> = row.get(4)?;
                    let thinking_level: Option<String> = row.get(5)?;
                    let availability_raw: Option<String> = row.get(6)?;
                    let reason_raw: Option<String> = row.get(7)?;
                    let checked_at: Option<i64> = row.get(8)?;
                    let auth_source: Option<String> = row.get(9)?;
                    Ok(
                        credential_row_allowed(&provider_id, auth_source.as_deref()).then(|| {
                            mask(
                                &provider_id,
                                stored_key.as_deref().is_some_and(|k| !k.is_empty()),
                                base_url,
                                model,
                                thinking_mode,
                                thinking_level,
                                ProviderAvailability::from_db(availability_raw.as_deref()),
                                ProviderAvailabilityReason::from_db(reason_raw.as_deref()),
                                checked_at,
                            )
                        }),
                    )
                })
                .map_err(|e| e.to_string())?;
            let mut out = Vec::new();
            for row in rows {
                if let Some(value) = row.map_err(|e| e.to_string())? {
                    out.push(value);
                }
            }
            Ok(out)
        })
        .await
        .map_err(|e| format!("provider_list join failed: {}", e))?
    }

    /// Delete stored credentials for a provider.
    #[tauri::command]
    pub async fn provider_clear(provider: String) -> Result<(), String> {
        tauri::async_runtime::spawn_blocking(move || {
            let provider = provider.trim().to_lowercase();
            let conn = db_conn()?;
            conn.execute(
                "DELETE FROM provider_credentials WHERE provider = ?1",
                params![provider],
            )
            .map_err(|e| e.to_string())?;
            invalidate_provider_caches();
            crate::cli_bridge::export_provider_to_cli(&provider);
            Ok(())
        })
        .await
        .map_err(|e| format!("provider_clear join failed: {}", e))?
    }

    /// Persist a provider's full configuration (credentials + selected model
    /// + thinking preference). `None` fields clear the stored value.
    #[tauri::command]
    pub async fn provider_save_config(
        provider: String,
        base_url: Option<String>,
        api_key: Option<String>,
        model: Option<String>,
        thinking_mode: Option<String>,
        thinking_level: Option<String>,
    ) -> Result<(), String> {
        tauri::async_runtime::spawn_blocking(move || {
            provider_save_config_sync(
                provider,
                base_url,
                api_key,
                model,
                thinking_mode,
                thinking_level,
            )
        })
        .await
        .map_err(|e| format!("provider_save_config join failed: {}", e))?
    }

    /// The body of [`provider_save_config`], synchronous.
    ///
    /// Split out so the legacy-credential migration in [`migrate_legacy_credential`]
    /// can run it from inside a turn, where there is no `spawn_blocking` to await.
    pub fn provider_save_config_sync(
        provider: String,
        base_url: Option<String>,
        api_key: Option<String>,
        model: Option<String>,
        thinking_mode: Option<String>,
        thinking_level: Option<String>,
    ) -> Result<(), String> {
        {
            let provider = provider.trim().to_lowercase();
            if provider.is_empty() {
                return Err("provider must not be empty".to_string());
            }
            let base_url = if provider == "github-copilot" {
                base_url
                    .map(|base| crate::provider_models::validate_github_copilot_api_base(&base))
                    .transpose()?
            } else {
                base_url
            };
            let conn = db_conn()?;
            ensure_column(&conn, "provider_credentials", "thinking_mode", "TEXT")?;
            ensure_column(&conn, "provider_credentials", "thinking_level", "TEXT")?;
            ensure_column(&conn, "provider_credentials", "availability", "TEXT")?;
            ensure_column(&conn, "provider_credentials", "availability_reason", "TEXT")?;
            ensure_column(
                &conn,
                "provider_credentials",
                "availability_checked_at",
                "INTEGER",
            )?;
            let now = chrono::Utc::now().timestamp_millis();
            let encrypted_key = api_key.map(|key| crate::db::encrypt_content(&key));
            conn.execute(
                "INSERT INTO provider_credentials
                   (provider, api_key, base_url, model, thinking_mode, thinking_level,
                    availability, availability_reason, availability_checked_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'available', NULL, NULL, ?7)
                 ON CONFLICT(provider) DO UPDATE SET
                   api_key = excluded.api_key,
                   base_url = excluded.base_url,
                   model = excluded.model,
                   thinking_mode = excluded.thinking_mode,
                   thinking_level = excluded.thinking_level,
                   availability = 'available',
                   availability_reason = NULL,
                   availability_checked_at = NULL,
                   updated_at = excluded.updated_at",
                params![
                    provider,
                    encrypted_key,
                    base_url,
                    model,
                    thinking_mode,
                    thinking_level,
                    now
                ],
            )
            .map_err(|e| e.to_string())?;
            invalidate_provider_caches();
            crate::cli_bridge::export_provider_to_cli(&provider);
            Ok(())
        }
    }

    /// Fetch a provider's models. OpenCode uses its official per-provider
    /// list and never substitutes a preset list; other providers fall back to
    /// the offline preset catalog when the live probe fails. Returns
    /// `{"models": [...], "source": "live"|"preset"|"error", "error": ...}`.
    #[tauri::command]
    pub async fn provider_list_models(
        provider: String,
        force: Option<bool>,
    ) -> Result<serde_json::Value, String> {
        let provider = provider.trim().to_lowercase();
        let cred = credential_async(provider.clone()).await;
        if let Some(credential) = cred
            .as_ref()
            .filter(|credential| !credential.availability.is_available())
        {
            return Ok(serde_json::json!({
                "models": [],
                "source": "unavailable",
                "error": null,
                "availability": credential.availability.as_str(),
                "availability_reason": credential.availability_reason.map(ProviderAvailabilityReason::as_str),
                "availability_checked_at": credential.availability_checked_at,
                "availability_message": credential.availability_reason.map(ProviderAvailabilityReason::user_message),
            }));
        }
        if provider == "opencode" || provider == "opencode-go" {
            let _ = crate::opencode_auth::ensure_fresh().await;
            // The account mirror may have been repaired by `ensure_fresh`, so
            // read the row again before deciding what this provider has.
            let cred = credential_async(provider.clone()).await;
            // Only this provider's own credential is sent to its own list.
            let api_key = cred
                .as_ref()
                .and_then(|credential| credential.api_key.clone())
                .filter(|key| !key.trim().is_empty());
            let catalog = if force.unwrap_or(false) {
                crate::provider_models::refresh_opencode_catalog_with_key(
                    &provider,
                    api_key.as_deref(),
                )
                .await
            } else {
                crate::provider_models::opencode_catalog_with_key(&provider, api_key.as_deref())
                    .await
            };
            return match catalog {
                Ok(models) if !models.is_empty() => Ok(serde_json::json!({
                    "models": models,
                    "source": "live",
                    "error": null,
                    "availability": "available",
                })),
                // No preset substitution for OpenCode: a static list could
                // offer a model this key is not entitled to (or a paid one).
                Ok(_) => Ok(serde_json::json!({
                    "models": [],
                    "source": "error",
                    "error": "OpenCode returned no chat models for this provider.",
                })),
                Err(error) => Ok(serde_json::json!({
                    "models": [],
                    "source": "error",
                    "error": error,
                })),
            };
        }
        let base_url = cred
            .as_ref()
            .and_then(|c| c.base_url.clone())
            .filter(|u| !u.trim().is_empty())
            .or_else(|| crate::provider_models::preset(&provider).map(|p| p.base_url))
            .unwrap_or_default();
        let base_url = if provider == "github-copilot" {
            crate::provider_models::validate_github_copilot_api_base(&base_url)?
        } else {
            base_url
        };
        let api_key = cred.as_ref().and_then(|c| c.api_key.clone());

        match crate::provider_models::fetch_models(&provider, &base_url, api_key.as_deref()).await {
            Ok(mut models) => {
                for model in &mut models {
                    if let Some(info) = crate::llm::catalog::model_info(&provider, &model.id) {
                        model.context = model.context.or(Some(info.context_window));
                    }
                }
                Ok(serde_json::json!({
                    "models": models,
                    "source": "live",
                    "error": null,
                    "availability": "available",
                }))
            }
            Err(e) => match crate::provider_models::preset(&provider) {
                Some(p) => {
                    let models: Vec<serde_json::Value> = p
                        .models
                        .iter()
                        .map(|id| {
                            serde_json::json!({
                                "id": id,
                                "name": null,
                                "context": crate::llm::catalog::model_info(&provider, id)
                                    .map(|info| info.context_window),
                                "supports_thinking": p.supports_thinking,
                                "thinking_levels": p.thinking_levels,
                            })
                        })
                        .collect();
                    Ok(serde_json::json!({
                        "models": models,
                        "source": "preset",
                        "error": e,
                    }))
                }
                None => Ok(serde_json::json!({
                    "models": [],
                    "source": "error",
                    "error": e,
                })),
            },
        }
    }

    /// Connectivity probe: fetch the provider's model list and report latency.
    /// `force` bypasses the model-list TTL so a retest always asks the endpoint.
    /// Returns `{"ok": bool, "latency_ms": u64, "error": Option<String>,
    /// "model_count": usize}`.
    #[tauri::command]
    pub async fn provider_test(
        provider: String,
        force: Option<bool>,
    ) -> Result<serde_json::Value, String> {
        let provider = provider.trim().to_lowercase();
        let cred = credential_async(provider.clone()).await;
        let start = std::time::Instant::now();
        let force = force.unwrap_or(false);

        if provider == "opencode" || provider == "opencode-go" {
            let _ = crate::opencode_auth::ensure_fresh().await;
            // The account mirror may have been repaired by `ensure_fresh`, so
            // read the row again before deciding what this provider has.
            let cred = credential_async(provider.clone()).await;
            let api_key = cred
                .as_ref()
                .and_then(|credential| credential.api_key.clone())
                .filter(|key| !key.trim().is_empty());
            let Some(api_key) = api_key else {
                return Ok(serde_json::json!({
                    "ok": false,
                    "latency_ms": start.elapsed().as_millis() as u64,
                    "error": "No key is saved for this provider.",
                    "model_count": 0,
                    "availability": ProviderAvailability::Available.as_str(),
                }));
            };
            let fetched = if force {
                crate::provider_models::refresh_opencode_catalog_with_key(&provider, Some(&api_key))
                    .await
            } else {
                crate::provider_models::opencode_catalog_with_key(&provider, Some(&api_key)).await
            };
            return match fetched {
                Ok(models) if !models.is_empty() => {
                    let _ = set_availability(&provider, ProviderAvailability::Available, None);
                    Ok(serde_json::json!({
                        "ok": true,
                        "latency_ms": start.elapsed().as_millis() as u64,
                        "error": null,
                        "model_count": models.len(),
                        "availability": ProviderAvailability::Available.as_str(),
                        "availability_reason": null,
                        "availability_checked_at": chrono::Utc::now().timestamp_millis(),
                    }))
                }
                Ok(_) => {
                    let reason = ProviderAvailabilityReason::ServiceUnavailable;
                    let _ = set_availability(
                        &provider,
                        ProviderAvailability::NetworkUnavailable,
                        Some(reason),
                    );
                    Ok(serde_json::json!({
                        "ok": false,
                        "latency_ms": start.elapsed().as_millis() as u64,
                        "error": reason.user_message(),
                        "model_count": 0,
                        "availability": ProviderAvailability::NetworkUnavailable.as_str(),
                        "availability_reason": reason.as_str(),
                    }))
                }
                Err(error) => {
                    let (availability, reason) = classify_opencode_probe_error(&provider, &error);
                    let _ = set_availability(&provider, availability, Some(reason));
                    Ok(serde_json::json!({
                        "ok": false,
                        "latency_ms": start.elapsed().as_millis() as u64,
                        "error": reason.user_message(),
                        "model_count": 0,
                        "availability": availability.as_str(),
                        "availability_reason": reason.as_str(),
                    }))
                }
            };
        }

        let Some(api_key) = cred
            .as_ref()
            .and_then(|credential| credential.api_key.clone())
            .filter(|key| !key.trim().is_empty())
        else {
            return Ok(serde_json::json!({
                "ok": false,
                "latency_ms": start.elapsed().as_millis() as u64,
                "error": "No key is saved for this provider.",
                "model_count": 0,
                "availability": ProviderAvailability::Available.as_str(),
            }));
        };
        let base_url = cred
            .as_ref()
            .and_then(|c| c.base_url.clone())
            .filter(|u| !u.trim().is_empty())
            .or_else(|| crate::provider_models::preset(&provider).map(|p| p.base_url))
            .unwrap_or_default();
        let base_url = if provider == "github-copilot" {
            crate::provider_models::validate_github_copilot_api_base(&base_url)?
        } else {
            base_url
        };

        let probe = probe_entitlement(
            &provider,
            &base_url,
            &api_key,
            cred.as_ref().and_then(|c| c.model.as_deref()),
        )
        .await;
        let _ = set_availability(&provider, probe.availability, probe.reason);
        Ok(serde_json::json!({
            "ok": probe.availability.is_available(),
            "latency_ms": probe.latency_ms,
            "error": probe.reason.map(ProviderAvailabilityReason::user_message),
            "model_count": probe.model_count,
            "availability": probe.availability.as_str(),
            "availability_reason": probe.reason.map(ProviderAvailabilityReason::as_str),
            "availability_checked_at": chrono::Utc::now().timestamp_millis(),
        }))
    }

    /// Warm the configured (or named) provider in the background: resolve its
    /// endpoint/auth metadata into the provider cache and open one pooled
    /// connection. Returns the admission decision immediately; the work never
    /// runs on this call. Frontends may call it on thread/composer focus.
    #[tauri::command]
    pub fn warm_provider(provider: Option<String>) -> String {
        super::warm_provider(provider.as_deref())
            .as_str()
            .to_string()
    }

    /// One local inference server found on loopback, with the models it serves.
    #[derive(Debug, Clone, Serialize)]
    pub struct LocalProviderDetection {
        pub provider: String,
        pub label: String,
        pub base_url: String,
        pub latency_ms: u64,
        pub models: Vec<crate::provider_models::ProviderModel>,
    }

    async fn probe_local_provider(
        provider: &str,
        label: &str,
        bases: &[&str],
    ) -> Option<LocalProviderDetection> {
        let started = Instant::now();
        for base in bases {
            let result = tokio::time::timeout(
                Duration::from_millis(1400),
                crate::provider_models::fetch_models(provider, base, None),
            )
            .await;
            if let Ok(Ok(models)) = result {
                if !models.is_empty() {
                    return Some(LocalProviderDetection {
                        provider: provider.to_string(),
                        label: label.to_string(),
                        base_url: (*base).to_string(),
                        latency_ms: started.elapsed().as_millis() as u64,
                        models,
                    });
                }
            }
        }
        None
    }

    /// Auto-detect local model servers on this computer (Ollama, LM Studio and
    /// llama.cpp) and return the models each one is currently serving. Probes
    /// loopback only, with a short per-endpoint timeout and no secrets.
    #[tauri::command]
    pub async fn provider_discover_local() -> Result<Vec<LocalProviderDetection>, String> {
        let (ollama, lmstudio, llamacpp) = tokio::join!(
            probe_local_provider(
                "ollama",
                "Ollama (local)",
                &["http://localhost:11434/v1", "http://127.0.0.1:11434/v1"],
            ),
            probe_local_provider(
                "lmstudio",
                "LM Studio (local)",
                &["http://localhost:1234/v1", "http://127.0.0.1:1234/v1"],
            ),
            probe_local_provider(
                "llamacpp",
                "llama.cpp server (local)",
                &["http://localhost:8080/v1", "http://127.0.0.1:8080/v1"],
            ),
        );
        Ok([ollama, lmstudio, llamacpp].into_iter().flatten().collect())
    }

    /// Auto-detect an endpoint's protocol and connectivity from a bare base
    /// URL. Probes both OpenAI-compatible (`/models` + Bearer auth) and
    /// Anthropic (`/v1/models` + x-api-key) shapes concurrently under a
    /// single 10s budget. Returns `{"protocol": "openai"|"anthropic"|"unknown",
    /// "ok": bool, "latency_ms": u64, "model_count": usize, "models": [...],
    /// "error": ...}`.
    #[tauri::command]
    pub async fn provider_detect(
        base_url: String,
        api_key: Option<String>,
    ) -> Result<serde_json::Value, String> {
        let base_url = base_url.trim().to_string();
        if base_url.is_empty() {
            return Err("base URL must not be empty".to_string());
        }
        let api_key = api_key.filter(|k| !k.trim().is_empty());

        let start = std::time::Instant::now();
        let key = api_key.as_deref();
        let probe = tokio::time::timeout(std::time::Duration::from_secs(10), async {
            tokio::join!(
                crate::provider_models::fetch_models("custom", &base_url, key),
                crate::provider_models::fetch_models("anthropic", &base_url, key),
            )
        })
        .await;
        let latency_ms = start.elapsed().as_millis() as u64;
        let provider = crate::llm::catalog::detect_provider(&base_url);

        // Prefer an OpenAI-compatible hit, then Anthropic, mirroring the old
        // sequential probe order - but both now run in parallel.
        match probe {
            Err(_) => Ok(serde_json::json!({
                "provider": provider,
                "protocol": "unknown",
                "ok": false,
                "latency_ms": latency_ms,
                "model_count": 0,
                "models": [],
                "error": format!("both protocol probes timed out after 10s ({base_url})"),
            })),
            Ok((Ok(models), _anthro_res)) => Ok(serde_json::json!({
                "provider": provider,
                "protocol": "openai",
                "ok": true,
                "latency_ms": latency_ms,
                "model_count": models.len(),
                "models": models,
                "error": null,
            })),
            Ok((Err(_openai_err), Ok(models))) => Ok(serde_json::json!({
                "provider": provider,
                "protocol": "anthropic",
                "ok": true,
                "latency_ms": latency_ms,
                "model_count": models.len(),
                "models": models,
                "error": null,
            })),
            Ok((Err(openai_err), Err(anthro_err))) => Ok(serde_json::json!({
                "provider": provider,
                "protocol": "unknown",
                "ok": false,
                "latency_ms": latency_ms,
                "model_count": 0,
                "models": [],
                "error": format!(
                    "openai-compatible probe: {} | anthropic probe: {}",
                    openai_err, anthro_err
                ),
            })),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_code_upgrade_required_is_a_plan_gate_not_a_bad_key() {
        let body = serde_json::json!({
            "error": {
                "message": "Go plans use the Provider API with credits. Add credits or upgrade to GOAT.",
                "type": "permission_error",
                "code": "upgrade_required"
            }
        });
        assert_eq!(
            classify_command_code_forbidden(Some(&body)),
            (
                ProviderAvailability::ModelsUnavailable,
                ProviderAvailabilityReason::PlanUpgradeRequired
            )
        );
        assert_eq!(
            ProviderAvailabilityReason::user_message(
                ProviderAvailabilityReason::PlanUpgradeRequired
            ),
            "Provider API access is not included in this plan. Add credits or upgrade to GOAT."
        );
    }

    #[test]
    fn command_code_authentication_error_is_distinct_from_the_plan_gate() {
        let body = serde_json::json!({
            "error": {
                "message": "Invalid 'Authorization' header or token.",
                "type": "authentication_error",
                "code": "UNAUTHORIZED"
            }
        });
        assert_eq!(
            classify_command_code_forbidden(Some(&body)),
            (
                ProviderAvailability::InvalidCredential,
                ProviderAvailabilityReason::CredentialRejected
            )
        );
    }

    #[test]
    fn unknown_403_is_not_promoted_to_a_valid_plan() {
        let body = serde_json::json!({
            "error": {
                "message": "something else",
                "type": "permission_error",
                "code": "model_region_unavailable"
            }
        });
        assert_eq!(
            classify_command_code_forbidden(Some(&body)),
            (
                ProviderAvailability::NetworkUnavailable,
                ProviderAvailabilityReason::ServiceUnavailable
            )
        );
    }

    #[test]
    fn older_rows_default_to_available_and_blocked_rows_do_not() {
        assert_eq!(
            ProviderAvailability::from_db(None),
            ProviderAvailability::Available
        );
        assert!(ProviderAvailability::Available.is_available());
        assert!(!ProviderAvailability::ModelsUnavailable.is_available());
        assert!(!ProviderAvailability::InvalidCredential.is_available());
        assert!(!ProviderAvailability::NetworkUnavailable.is_available());
    }

    // -- resolved-metadata cache --------------------------------------------

    fn sample_row(provider: &str, sealed_key: Option<&str>) -> CredentialRow {
        CredentialRow {
            provider: provider.to_string(),
            encrypted_key: sealed_key.map(str::to_string),
            base_url: Some(format!("https://{provider}.example/v1")),
            model: Some("test-model".to_string()),
            thinking_mode: None,
            thinking_level: None,
            availability: ProviderAvailability::Available,
            availability_reason: None,
            availability_checked_at: None,
            auth_source: None,
        }
    }

    #[test]
    fn a_route_base_only_applies_on_the_same_service() {
        // Go Chat Completions resolved, Go Messages route: same service, so
        // the route may move the turn to the Messages base.
        assert!(same_service_origin(
            "https://opencode.ai/inference/go/openai/v1/chat/completions",
            "https://opencode.ai/inference/go/anthropic/v1"
        ));
        // A user's proxy keeps its own URL.
        assert!(!same_service_origin(
            "https://proxy.example/v1/chat/completions",
            "https://opencode.ai/inference/openai/v1"
        ));
        assert!(!same_service_origin(
            "http://opencode.ai/inference/openai/v1",
            "https://opencode.ai/inference/openai/v1"
        ));
        assert!(!same_service_origin(
            "https://opencode.ai:444/inference/openai/v1",
            "https://opencode.ai/inference/openai/v1"
        ));
        assert!(!same_service_origin("not a url", "https://opencode.ai"));
    }

    #[test]
    fn an_account_mirror_is_allowed_for_both_opencode_providers() {
        assert!(credential_row_allowed(
            "opencode-go",
            Some("opencode-account")
        ));
        assert!(credential_row_allowed("opencode", Some("opencode-account")));
        assert!(credential_row_allowed("opencode-go", None));
        assert!(credential_row_allowed("opencode-go", Some("manual")));
    }

    #[test]
    fn a_go_403_is_a_plan_gate_and_a_zen_403_is_a_bad_credential() {
        assert_eq!(
            classify_opencode_probe_error("opencode-go", "opencode-go returned HTTP 403"),
            (
                ProviderAvailability::ModelsUnavailable,
                ProviderAvailabilityReason::PlanUpgradeRequired
            )
        );
        assert_eq!(
            classify_opencode_probe_error("opencode", "opencode returned HTTP 403"),
            (
                ProviderAvailability::InvalidCredential,
                ProviderAvailabilityReason::CredentialRejected
            )
        );
        assert_eq!(
            classify_opencode_probe_error("opencode", "opencode returned HTTP 401"),
            (
                ProviderAvailability::InvalidCredential,
                ProviderAvailabilityReason::CredentialRejected
            )
        );
        assert_eq!(
            classify_opencode_probe_error("opencode-go", "opencode-go returned HTTP 429"),
            (
                ProviderAvailability::NetworkUnavailable,
                ProviderAvailabilityReason::RateLimited
            )
        );
        assert_eq!(
            classify_opencode_probe_error("opencode-go", "connection refused"),
            (
                ProviderAvailability::NetworkUnavailable,
                ProviderAvailabilityReason::NetworkError
            )
        );
    }

    #[test]
    fn a_credential_row_is_memoized_until_invalidated() {
        let mut cache = CredentialCache::default();
        let now = Instant::now();
        cache.put("openai", sample_row("openai", None), 0, now);
        assert_eq!(
            cache.get("openai", now).map(|row| row.provider),
            Some("openai".to_string())
        );
        cache.invalidate();
        assert!(
            cache.get("openai", now).is_none(),
            "a saved key or logout must not keep serving the old row"
        );
    }

    #[test]
    fn a_row_read_before_a_write_is_not_reinserted_after_it() {
        let mut cache = CredentialCache::default();
        let generation_seen_before_read = cache.generation;
        // The user saves a new key while the old row is being read.
        cache.invalidate();
        cache.put(
            "openai",
            sample_row("openai", None),
            generation_seen_before_read,
            Instant::now(),
        );
        assert!(
            cache.get("openai", Instant::now()).is_none(),
            "a stale read must not repopulate the cache after a write"
        );
    }

    #[test]
    fn credential_rows_expire_even_without_an_invalidation() {
        let mut cache = CredentialCache::default();
        let now = Instant::now();
        cache.put("openai", sample_row("openai", None), 0, now);
        assert!(cache.get("openai", now).is_some());
        assert!(cache.get("openai", now + PROVIDER_CACHE_TTL).is_none());
    }

    #[test]
    fn a_denied_credential_keeps_its_denial_in_the_cache() {
        let mut row = sample_row("openai", None);
        row.availability = ProviderAvailability::ModelsUnavailable;
        let credential = row.into_credential();
        assert_eq!(
            credential.availability,
            ProviderAvailability::ModelsUnavailable
        );
        assert!(!credential.availability.is_available());
    }

    #[test]
    fn the_cache_holds_the_key_sealed_and_decrypts_only_per_call() {
        let plain = "sk-cache-secret";
        let sealed = crate::db::encrypt_content(plain);
        let row = sample_row("openai", Some(&sealed));
        assert_ne!(
            row.encrypted_key.as_deref(),
            Some(plain),
            "the cache must never hold the plaintext key"
        );
        assert_eq!(
            row.clone().into_credential().api_key.as_deref(),
            Some(plain)
        );
        assert_eq!(row.into_credential().api_key.as_deref(), Some(plain));
    }

    // -- warmup single-flight ----------------------------------------------

    #[test]
    fn one_warmup_per_provider_is_admitted_at_a_time() {
        let mut state = WarmState::default();
        let now = Instant::now();
        assert_eq!(state.admit("openai", now), WarmAdmission::Started);
        assert_eq!(
            state.admit("openai", now),
            WarmAdmission::AlreadyInFlight,
            "a duplicate must not open a second connection"
        );
        assert_eq!(
            state.admit("anthropic", now),
            WarmAdmission::Started,
            "providers warm independently"
        );
        state.finish("openai", now);
        assert_eq!(state.admit("openai", now), WarmAdmission::RecentlyWarmed);
        assert_eq!(
            state.admit("openai", now + WARM_COOLDOWN),
            WarmAdmission::Started
        );
    }

    #[test]
    fn a_failed_warmup_does_not_poison_later_attempts() {
        let mut state = WarmState::default();
        let now = Instant::now();
        assert_eq!(state.admit("openai", now), WarmAdmission::Started);
        // The failure path releases the slot exactly like success does.
        state.finish("openai", now);
        assert_eq!(
            state.admit("openai", now + WARM_COOLDOWN),
            WarmAdmission::Started
        );
    }

    #[test]
    fn warmup_never_reports_a_blocked_provider_as_warmed() {
        assert_eq!(
            warm_decision(true, true, true),
            Some(WarmOutcome::SkippedUnavailable)
        );
        assert_eq!(
            warm_decision(false, true, false),
            Some(WarmOutcome::SkippedNoCredential)
        );
        assert_eq!(warm_decision(false, true, true), None);
        assert_eq!(
            warm_decision(false, false, false),
            None,
            "a keyless local/custom provider is still worth warming"
        );
    }

    #[tokio::test]
    async fn a_failed_warmup_is_non_fatal() {
        let outcome = warm_once(Some("custom".to_string()), |_url, _provider| {
            Box::pin(async { Err("connection refused".to_string()) })
        })
        .await;
        assert!(
            matches!(outcome, WarmOutcome::Failed { .. }),
            "got {outcome:?}"
        );
    }

    #[tokio::test]
    async fn a_successful_warmup_reports_the_probe() {
        let outcome = warm_once(Some("custom".to_string()), |_url, _provider| {
            Box::pin(async {
                Ok(crate::llm::WarmReport {
                    origin: "http://127.0.0.1:1".to_string(),
                    status: Some(200),
                    elapsed_ms: 7,
                })
            })
        })
        .await;
        assert_eq!(
            outcome,
            WarmOutcome::Warmed {
                status: Some(200),
                elapsed_ms: 7
            }
        );
    }

    // -- provider choice -----------------------------------------------------

    #[test]
    fn provider_priority_is_request_then_config_then_first_configured() {
        let config = crate::config::AppConfig {
            ai_provider: Some("anthropic".to_string()),
            ..Default::default()
        };
        // 1. The request's explicit provider always wins.
        assert_eq!(
            choose_provider(Some("opencode-go"), &config).unwrap(),
            "opencode-go"
        );
        // 2. The legacy config choice is honored when the request names none.
        assert_eq!(choose_provider(None, &config).unwrap(), "anthropic");
        // 3. With neither, the first configured candidate in catalog order wins.
        let config = crate::config::AppConfig::default();
        let candidates = vec![
            "openai".to_string(),
            "opencode-go".to_string(),
            "deepseek".to_string(),
        ];
        assert_eq!(
            first_configured_provider(&candidates, |provider| {
                provider == "opencode-go" || provider == "deepseek"
            }),
            Some("opencode-go".to_string()),
            "catalog order decides between two configured providers"
        );
        // Nothing configured is an explicit error, never an invented openai.
        let error = choose_provider(None, &config).unwrap_err();
        assert!(error.contains("No AI provider is configured"), "{error}");
    }

    #[test]
    fn a_legacy_config_key_counts_as_configured_for_its_own_provider_only() {
        let config = crate::config::AppConfig {
            anthropic_api_key: Some("sk-ant".to_string()),
            ..Default::default()
        };
        assert_eq!(
            legacy_config_key("anthropic", &config).as_deref(),
            Some("sk-ant")
        );
        // An OpenAI-namespace key is never inherited by providers with their
        // own key namespace.
        assert_eq!(legacy_config_key("opencode-go", &config), None);
        assert_eq!(legacy_config_key("openai", &config), None);

        assert!(provider_has_usable_credential("anthropic", &config));
        assert!(!provider_has_usable_credential("openai", &config));
        let candidates = provider_candidates(&config);
        assert_eq!(
            first_configured_provider(&candidates, |provider| {
                provider_has_usable_credential(provider, &config)
            }),
            Some("anthropic".to_string()),
            "a configured provider is picked even though openai is first in the catalog"
        );
    }

    #[test]
    fn an_explicit_provider_choice_is_normalized_and_unknown_ids_are_rejected() {
        assert_eq!(
            validate_provider_choice("  OpenCode-Go ").unwrap(),
            "opencode-go"
        );
        assert_eq!(validate_provider_choice("custom").unwrap(), "custom");
        let error = validate_provider_choice("definitely-not-a-provider").unwrap_err();
        assert!(error.contains("Unknown provider"), "{error}");
        assert!(validate_provider_choice("   ").is_err());
    }
}
