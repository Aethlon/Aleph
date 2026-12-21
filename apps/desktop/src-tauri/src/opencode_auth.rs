//! OpenCode account sign-in (device OAuth).
//!
//! OpenCode Console exposes an RFC 8628 device flow. Signing in here is what
//! makes OpenCode's model catalog usable without asking the user for an API
//! key: the access token is stored encrypted, refreshed before it expires, and
//! handed to the provider store as the `opencode` credential. The token is
//! never returned to the webview (only the account label and expiry are).
//!
//! The account token is mirrored into both the `opencode` (Zen) and
//! `opencode-go` rows. A Go mirror preserves a real manually-saved Go API key,
//! so signing in never overwrites one.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use lazy_static::lazy_static;
use parking_lot::Mutex;
use serde::Serialize;
use serde_json::json;

use crate::provider_models::ProviderModel;

const CONSOLE: &str = "https://opencode.ai/console";
const CLIENT_ID: &str = "opencode-desktop";
const DEVICE_GRANT: &str = "urn:ietf:params:oauth:grant-type:device_code";
const OPENCODE_BASE: &str = "https://opencode.ai/inference/openai/v1";

struct Flow {
    device_code: String,
    created: Instant,
    expires_in: u64,
}

lazy_static! {
    static ref FLOWS: Mutex<HashMap<String, Flow>> = Mutex::new(HashMap::new());
}

#[derive(Debug, Clone, Serialize)]
pub struct DeviceStart {
    pub flow_id: String,
    pub user_code: String,
    pub verification_url: String,
    pub interval: u64,
    pub expires_in: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct AccountInfo {
    pub connected: bool,
    pub email: Option<String>,
    pub org_name: Option<String>,
    pub expires_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DevicePoll {
    pub status: String,
    pub account: Option<AccountInfo>,
    pub error: Option<String>,
}

fn client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(|e| format!("HTTP client error: {e}"))
}

/// How long the in-memory view of the account token is trusted before the DB
/// is read again. The token itself lives for hours; this only bounds
/// cross-path staleness.
const ACCOUNT_CACHE_TTL: Duration = Duration::from_secs(60);

/// The token is refreshed this long before it expires.
const REFRESH_MARGIN_MS: i64 = 5 * 60 * 1000;

/// In-memory freshness view of the OpenCode account. Holds the expiry
/// timestamp only - never the access or refresh token.
struct AccountFreshness {
    expires_at: i64,
    checked_at: Instant,
}

lazy_static! {
    static ref ACCOUNT_FRESHNESS: Mutex<Option<AccountFreshness>> = Mutex::new(None);
    /// Last mirror sync into the provider rows. With a still-valid token,
    /// `ensure_fresh` used to re-run two encrypted upserts every single call
    /// (every model list, provider test and harness session).
    static ref LAST_ACCOUNT_SYNC: Mutex<Option<Instant>> = Mutex::new(None);
}

/// Forget the memoized account facts after anything that can change them.
fn account_changed() {
    *ACCOUNT_FRESHNESS.lock() = None;
    *LAST_ACCOUNT_SYNC.lock() = None;
}

fn freshness_is_fresh(view: Option<&AccountFreshness>, now_ms: i64, now: Instant) -> bool {
    view.is_some_and(|view| {
        now.saturating_duration_since(view.checked_at) < ACCOUNT_CACHE_TTL
            && view.expires_at > now_ms + REFRESH_MARGIN_MS
    })
}

fn freshness_is_known(now_ms: i64) -> bool {
    freshness_is_fresh(ACCOUNT_FRESHNESS.lock().as_ref(), now_ms, Instant::now())
}

fn remember_freshness(expires_at: i64) {
    *ACCOUNT_FRESHNESS.lock() = Some(AccountFreshness {
        expires_at,
        checked_at: Instant::now(),
    });
}

fn sync_is_due(last: Option<Instant>, now: Instant) -> bool {
    !last.is_some_and(|at| now.saturating_duration_since(at) < ACCOUNT_CACHE_TTL)
}

/// Mirror the account token into the provider rows at most once per
/// [`ACCOUNT_CACHE_TTL`].
fn sync_if_due() {
    let mut last = LAST_ACCOUNT_SYNC.lock();
    if !sync_is_due(*last, Instant::now()) {
        return;
    }
    *last = Some(Instant::now());
    drop(last);
    let _ = sync_from_account();
}

fn db() -> Result<crate::db::DbPooledConn, String> {
    let app = crate::agent::permission_store::app_handle()
        .ok_or_else(|| "HARU app handle not initialized".to_string())?;
    let conn = crate::db::get_global_db_connection(app)?;
    conn.execute(
        "CREATE TABLE IF NOT EXISTS opencode_account (
           id INTEGER PRIMARY KEY CHECK (id = 1),
           access_token TEXT NOT NULL,
           refresh_token TEXT NOT NULL,
           expires_at INTEGER NOT NULL,
           email TEXT,
           org_name TEXT,
           updated_at INTEGER NOT NULL
         )",
        [],
    )
    .map_err(|e| e.to_string())?;
    Ok(conn)
}

fn encrypt(value: &str) -> String {
    crate::db::encrypt_content(value)
}

fn decrypt(value: &str) -> Result<String, String> {
    crate::db::decrypt_content(value).map_err(|e| e.to_string())
}

fn account_row() -> Option<(String, String, i64, Option<String>, Option<String>)> {
    let conn = db().ok()?;
    conn.query_row(
        "SELECT access_token, refresh_token, expires_at, email, org_name
         FROM opencode_account WHERE id = 1",
        [],
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, Option<String>>(4)?,
            ))
        },
    )
    .ok()
}

fn status_from_row(
    row: Option<(String, String, i64, Option<String>, Option<String>)>,
) -> AccountInfo {
    match row {
        Some((_, _, expires_at, email, org_name)) => AccountInfo {
            connected: true,
            email,
            org_name,
            expires_at: Some(expires_at),
        },
        None => AccountInfo {
            connected: false,
            email: None,
            org_name: None,
            expires_at: None,
        },
    }
}

/// Mirror the account token into the Go row. `preserve_existing_key` keeps a
/// real Go API key, and a mirror failure must never break Zen sign-in.
fn mirror_to_go(access: &str) {
    let base_url = crate::provider_models::preset("opencode-go")
        .map(|preset| preset.base_url)
        .unwrap_or_else(|| "https://opencode.ai/inference/go/openai/v1".to_string());
    let model = crate::provider_models::cached_opencode_default("opencode-go").unwrap_or_default();
    if let Err(error) = crate::provider_store::store_opencode_account(
        "opencode-go",
        access,
        &base_url,
        &model,
        true,
    ) {
        tracing::warn!(
            error = %error,
            "could not mirror the OpenCode account into the Go row"
        );
    }
}

/// Save the token set and mirror the access token into the OpenCode provider
/// rows: `opencode` (Zen) and `opencode-go`, the latter preserving a real Go
/// API key.
fn store_tokens(
    access: String,
    refresh: String,
    expires_at: i64,
    email: Option<String>,
    org_name: Option<String>,
    model: Option<String>,
) -> Result<AccountInfo, String> {
    account_changed();
    let conn = db()?;
    conn.execute(
        "INSERT INTO opencode_account
           (id, access_token, refresh_token, expires_at, email, org_name, updated_at)
         VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT(id) DO UPDATE SET
           access_token = excluded.access_token,
           refresh_token = excluded.refresh_token,
           expires_at = excluded.expires_at,
           email = excluded.email,
           org_name = excluded.org_name,
           updated_at = excluded.updated_at",
        rusqlite::params![
            encrypt(&access),
            encrypt(&refresh),
            expires_at,
            email,
            org_name,
            chrono::Utc::now().timestamp_millis(),
        ],
    )
    .map_err(|e| e.to_string())?;
    // Release the pooled connection before the store checks out its own.
    drop(conn);
    crate::provider_store::store_opencode_account(
        "opencode",
        &access,
        OPENCODE_BASE,
        model.as_deref().unwrap_or_default(),
        false,
    )?;
    mirror_to_go(&access);
    remember_freshness(expires_at);
    Ok(AccountInfo {
        connected: true,
        email,
        org_name,
        expires_at: Some(expires_at),
    })
}

fn token_expiry(value: &serde_json::Value) -> i64 {
    let seconds = value
        .get("expires_in")
        .and_then(|v| v.as_i64())
        .filter(|v| *v > 0)
        .unwrap_or(3600);
    chrono::Utc::now().timestamp_millis() + seconds * 1000
}

async fn fetch_identity(token: &str) -> (Option<String>, Option<String>) {
    let Ok(client) = client() else {
        return (None, None);
    };
    let user = client
        .get(format!("{CONSOLE}/api/user"))
        .bearer_auth(token)
        .send()
        .await
        .ok();
    let email = match user {
        Some(response) if response.status().is_success() => response
            .json::<serde_json::Value>()
            .await
            .ok()
            .and_then(|v| v.get("email").and_then(|e| e.as_str()).map(str::to_string)),
        _ => None,
    };
    let org = client
        .get(format!("{CONSOLE}/api/orgs"))
        .bearer_auth(token)
        .send()
        .await
        .ok();
    let org_name = match org {
        Some(response) if response.status().is_success() => response
            .json::<serde_json::Value>()
            .await
            .ok()
            .and_then(|v| {
                v.as_array()
                    .and_then(|rows| rows.first())
                    .and_then(|row| row.get("name"))
                    .and_then(|n| n.as_str())
                    .map(str::to_string)
            }),
        _ => None,
    };
    (email, org_name)
}

/// The first runnable model from the account's entitled Zen list, preferring a
/// free one. Only rows from that list are considered - there is no fallback to
/// another provider or to a model the account is not entitled to.
fn pick_default_model(models: &[ProviderModel]) -> Option<String> {
    crate::provider_models::default_model_from(models)
}

#[tauri::command]
pub async fn opencode_auth_start() -> Result<DeviceStart, String> {
    let response = client()?
        .post(format!("{CONSOLE}/auth/device/code"))
        .json(&json!({ "client_id": CLIENT_ID, "supports_org_scope": true }))
        .send()
        .await
        .map_err(|e| format!("Could not reach OpenCode Console: {e}"))?;
    let status = response.status();
    let body = response
        .json::<serde_json::Value>()
        .await
        .map_err(|e| format!("OpenCode returned an invalid device response: {e}"))?;
    if !status.is_success() {
        return Err(format!(
            "OpenCode sign-in failed (HTTP {}): {}",
            status.as_u16(),
            body.get("message")
                .or_else(|| body.get("error"))
                .and_then(|v| v.as_str())
                .unwrap_or("no detail")
        ));
    }
    let device_code = body
        .get("device_code")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "OpenCode did not return a device code".to_string())?
        .to_string();
    let user_code = body
        .get("user_code")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "OpenCode did not return a user code".to_string())?
        .to_string();
    let verification_url = body
        .get("verification_uri_complete")
        .and_then(|v| v.as_str())
        .map(|raw| {
            // Console returns this path-relative (`/console/device?...`).
            if raw.starts_with("http://") || raw.starts_with("https://") {
                raw.to_string()
            } else if raw.starts_with('/') {
                format!("https://opencode.ai{raw}")
            } else {
                format!("https://opencode.ai/{raw}")
            }
        })
        .unwrap_or_else(|| {
            format!(
                "https://opencode.ai/console/device?user_code={user_code}&client_id={CLIENT_ID}"
            )
        });
    let interval = body
        .get("interval")
        .and_then(|v| v.as_u64())
        .unwrap_or(5)
        .max(2);
    let expires_in = body
        .get("expires_in")
        .and_then(|v| v.as_u64())
        .unwrap_or(300);
    let flow_id = uuid::Uuid::new_v4().to_string();
    FLOWS.lock().insert(
        flow_id.clone(),
        Flow {
            device_code,
            created: Instant::now(),
            expires_in,
        },
    );
    Ok(DeviceStart {
        flow_id,
        user_code,
        verification_url,
        interval,
        expires_in,
    })
}

#[tauri::command]
pub async fn opencode_auth_poll(flow_id: String) -> Result<DevicePoll, String> {
    let (device_code, expired) = {
        let flows = FLOWS.lock();
        let flow = flows
            .get(&flow_id)
            .ok_or_else(|| "This sign-in attempt expired. Start again.".to_string())?;
        (
            flow.device_code.clone(),
            flow.created.elapsed() > Duration::from_secs(flow.expires_in),
        )
    };
    if expired {
        FLOWS.lock().remove(&flow_id);
        return Ok(DevicePoll {
            status: "expired".to_string(),
            account: None,
            error: Some("The code expired. Start sign-in again.".to_string()),
        });
    }
    let response = client()?
        .post(format!("{CONSOLE}/auth/device/token"))
        .json(&json!({
            "grant_type": DEVICE_GRANT,
            "device_code": device_code,
            "client_id": CLIENT_ID,
        }))
        .send()
        .await
        .map_err(|e| format!("Could not poll OpenCode sign-in: {e}"))?;
    let body = response
        .json::<serde_json::Value>()
        .await
        .map_err(|e| format!("OpenCode returned an invalid token response: {e}"))?;
    if let Some(access) = body.get("access_token").and_then(|v| v.as_str()) {
        let refresh = body
            .get("refresh_token")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string();
        let (identity, console) = tokio::join!(
            fetch_identity(access),
            crate::provider_models::opencode_console_catalog(access),
        );
        let (email, org_name) = identity;
        // The Console list is the account's entitled set (and is never
        // cached). It only seeds the Zen default; Go resolves its own default.
        let model = console
            .ok()
            .as_deref()
            .map(|rows| crate::provider_models::console_models_for("opencode", rows))
            .and_then(|models| pick_default_model(&models));
        let account = store_tokens(
            access.to_string(),
            refresh,
            token_expiry(&body),
            email,
            org_name,
            model,
        )?;
        FLOWS.lock().remove(&flow_id);
        return Ok(DevicePoll {
            status: "connected".to_string(),
            account: Some(account),
            error: None,
        });
    }
    match body.get("error").and_then(|v| v.as_str()) {
        Some("authorization_pending") | Some("slow_down") => Ok(DevicePoll {
            status: "pending".to_string(),
            account: None,
            error: None,
        }),
        Some(error) => {
            FLOWS.lock().remove(&flow_id);
            Ok(DevicePoll {
                status: "error".to_string(),
                account: None,
                error: Some(format!("OpenCode sign-in failed: {error}")),
            })
        }
        None => Ok(DevicePoll {
            status: "pending".to_string(),
            account: None,
            error: None,
        }),
    }
}

#[tauri::command]
pub fn opencode_auth_status() -> Result<AccountInfo, String> {
    Ok(status_from_row(account_row()))
}

#[derive(Debug, Clone, Serialize)]
pub struct OpenCodeUsageWindow {
    pub id: String,
    pub label: String,
    pub percent: f64,
    pub limited: bool,
    pub resets_at_ms: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct OpenCodeUsageLimits {
    pub available: bool,
    pub source: Option<String>,
    pub windows: Vec<OpenCodeUsageWindow>,
    pub error: Option<String>,
}

fn parse_reset_ms(value: Option<&serde_json::Value>) -> Option<i64> {
    let value = value?;
    if let Some(ms) = value.as_i64() {
        return Some(if ms < 10_000_000_000 { ms * 1000 } else { ms });
    }
    value
        .as_str()
        .and_then(|text| chrono::DateTime::parse_from_rfc3339(text).ok())
        .map(|dt| dt.timestamp_millis())
}

fn parse_usage_window(
    id: &str,
    label: &str,
    value: Option<&serde_json::Value>,
) -> Option<OpenCodeUsageWindow> {
    let obj = value?.as_object()?;
    let percent = obj
        .get("percent")
        .or_else(|| obj.get("usedPercent"))
        .or_else(|| obj.get("used_percent"))
        .and_then(|v| v.as_f64())
        .or_else(|| {
            let used = obj
                .get("usedMicroCents")
                .or_else(|| obj.get("used_micro_cents"))
                .and_then(|v| v.as_f64())?;
            let limit = obj
                .get("limitMicroCents")
                .or_else(|| obj.get("limit_micro_cents"))
                .and_then(|v| v.as_f64())?;
            if limit > 0.0 {
                Some((used / limit) * 100.0)
            } else {
                None
            }
        })?;
    let limited = obj
        .get("limited")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let resets_at_ms = parse_reset_ms(
        obj.get("resetsAt")
            .or_else(|| obj.get("resets_at"))
            .or_else(|| obj.get("resetsAtMs")),
    );
    Some(OpenCodeUsageWindow {
        id: id.to_string(),
        label: label.to_string(),
        percent: percent.clamp(0.0, 100.0),
        limited,
        resets_at_ms,
    })
}

/// Read the signed-in OpenCode account's Go usage windows. Best-effort: an
/// account without a Go subscription or a provider error returns
/// `available: false` instead of failing the settings/crew UI.
#[tauri::command]
pub async fn opencode_usage_limits() -> Result<OpenCodeUsageLimits, String> {
    let _ = ensure_fresh().await;
    let Some((access, _, _, _, _)) = account_row() else {
        return Ok(OpenCodeUsageLimits {
            available: false,
            source: None,
            windows: Vec::new(),
            error: Some("Sign in to an OpenCode account to read usage limits.".to_string()),
        });
    };
    let token = decrypt(&access)?;
    let response = client()?
        .get("https://opencode.ai/zen/go/v1/usage")
        .bearer_auth(token)
        .header("Accept", "application/json")
        .send()
        .await
        .map_err(|e| format!("Could not read OpenCode usage: {e}"))?;
    let status = response.status();
    let body: serde_json::Value = response.json().await.unwrap_or(serde_json::Value::Null);
    if !status.is_success() {
        let detail = body
            .get("error")
            .and_then(|e| e.get("message").or_else(|| Some(e)))
            .and_then(|v| v.as_str())
            .unwrap_or("Usage limits are unavailable for this account.");
        return Ok(OpenCodeUsageLimits {
            available: false,
            source: Some("opencode".to_string()),
            windows: Vec::new(),
            error: Some(detail.to_string()),
        });
    }
    let usage = body.get("usage").unwrap_or(&body);
    let mut windows = Vec::new();
    if let Some(window) = parse_usage_window("rolling", "5-hour limit", usage.get("rolling")) {
        windows.push(window);
    }
    if let Some(window) = parse_usage_window("weekly", "Weekly limit", usage.get("weekly")) {
        windows.push(window);
    }
    if let Some(window) = parse_usage_window("monthly", "Monthly limit", usage.get("monthly")) {
        windows.push(window);
    }
    Ok(OpenCodeUsageLimits {
        available: !windows.is_empty(),
        source: Some("opencode".to_string()),
        windows,
        error: None,
    })
}

#[tauri::command]
pub fn opencode_auth_logout() -> Result<(), String> {
    account_changed();
    let conn = db()?;
    conn.execute("DELETE FROM opencode_account WHERE id = 1", [])
        .map_err(|e| e.to_string())?;
    drop(conn);
    // The account token is mirrored into provider rows with auth_source
    // 'opencode-account'. Remove only those; a manually saved key survives.
    // The Go clear removes the mirror only: a real Go API key is untouched.
    crate::provider_store::clear_opencode_mirror("opencode")?;
    crate::provider_store::clear_opencode_mirror("opencode-go")?;
    crate::provider_models::invalidate_opencode_catalog();
    Ok(())
}

/// Re-mirror the stored account token into the OpenCode provider rows without
/// waiting for a refresh.
///
/// The Go mirror preserves an existing Go API key. The model picker updates
/// only the model, but older builds saved a provider config that cleared the
/// key; this repairs that state and keeps `provider_list` truthful.
pub fn sync_from_account() -> Result<(), String> {
    let Some((access, _, _, _, _)) = account_row() else {
        return Ok(());
    };
    let token = decrypt(&access)?;
    // A warm official list names the current default; otherwise the column is
    // left alone and resolution falls back to the cached/preset default.
    let model = crate::provider_models::cached_opencode_default("opencode").unwrap_or_default();
    crate::provider_store::store_opencode_account(
        "opencode",
        &token,
        OPENCODE_BASE,
        &model,
        false,
    )?;
    mirror_to_go(&token);
    // A direct caller (e.g. `provider_list`) just did the work; the gate in
    // `ensure_fresh` must not repeat it immediately.
    *LAST_ACCOUNT_SYNC.lock() = Some(Instant::now());
    Ok(())
}

/// Access token for the provider resolver. Refreshed by [`ensure_fresh`] on
/// the async paths; this read never blocks.
pub fn access_token() -> Option<String> {
    let (access, _, expires_at, _, _) = account_row()?;
    if expires_at <= chrono::Utc::now().timestamp_millis() {
        return None;
    }
    decrypt(&access).ok()
}

/// Refresh the token when it is close to expiry. Safe to call on every async
/// provider path; a no-op when the token is still fresh.
pub async fn ensure_fresh() -> Result<(), String> {
    let now_ms = chrono::Utc::now().timestamp_millis();
    // Known-fresh from the in-memory view: no DB read, no token refresh.
    if freshness_is_known(now_ms) {
        sync_if_due();
        return Ok(());
    }
    let Some((access, refresh, expires_at, _, _)) = account_row() else {
        account_changed();
        return Ok(());
    };
    if expires_at > now_ms + REFRESH_MARGIN_MS {
        remember_freshness(expires_at);
        sync_if_due();
        return Ok(());
    }
    let refresh = decrypt(&refresh)?;
    let response = client()?
        .post(format!("{CONSOLE}/auth/device/token"))
        .json(&json!({
            "grant_type": "refresh_token",
            "refresh_token": refresh,
            "client_id": CLIENT_ID,
        }))
        .send()
        .await
        .map_err(|e| format!("Could not refresh the OpenCode session: {e}"))?;
    let body = response
        .json::<serde_json::Value>()
        .await
        .map_err(|e| format!("OpenCode returned an invalid refresh response: {e}"))?;
    let Some(next_access) = body.get("access_token").and_then(|v| v.as_str()) else {
        // A rejected refresh is unrecoverable without a new device login.
        let _ = opencode_auth_logout();
        return Err("OpenCode session expired. Connect the account again.".to_string());
    };
    let next_refresh = body
        .get("refresh_token")
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .unwrap_or_else(|| decrypt(&refresh).unwrap_or_default());
    let (email, org_name) = fetch_identity(next_access).await;
    let _ = access;
    store_tokens(
        next_access.to_string(),
        next_refresh,
        token_expiry(&body),
        email,
        org_name,
        None,
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(expires_at: i64, checked_at: Instant) -> AccountFreshness {
        AccountFreshness {
            expires_at,
            checked_at,
        }
    }

    #[test]
    fn a_token_is_known_fresh_only_outside_the_refresh_margin() {
        let now = Instant::now();
        let now_ms = 1_000_000;
        assert!(freshness_is_fresh(
            Some(&view(now_ms + REFRESH_MARGIN_MS + 1, now)),
            now_ms,
            now
        ));
        assert!(
            !freshness_is_fresh(Some(&view(now_ms + REFRESH_MARGIN_MS, now)), now_ms, now),
            "a token inside the margin needs a refresh, not a shortcut"
        );
    }

    #[test]
    fn an_old_or_missing_view_is_reread_from_the_db() {
        let now = Instant::now();
        let stale = view(i64::MAX, now - ACCOUNT_CACHE_TTL);
        assert!(!freshness_is_fresh(Some(&stale), 0, now));
        assert!(!freshness_is_fresh(None, 0, now));
    }

    #[test]
    fn the_mirror_sync_runs_at_most_once_per_window() {
        let now = Instant::now();
        assert!(sync_is_due(None, now));
        assert!(!sync_is_due(Some(now), now));
        assert!(sync_is_due(Some(now - ACCOUNT_CACHE_TTL), now));
    }

    fn model(id: &str, free: Option<bool>, api: &str) -> ProviderModel {
        ProviderModel {
            id: id.to_string(),
            name: None,
            context: None,
            max_output: None,
            supports_thinking: true,
            thinking_levels: Vec::new(),
            routes: vec![crate::provider_models::ModelRoute::new(api, None)],
            deprecated: false,
            replacement: None,
            free,
            metadata: None,
        }
    }

    #[test]
    fn the_default_model_is_free_and_runnable() {
        let models = vec![
            model("paid-chat", Some(false), "chat-completions"),
            model("free-responses", Some(true), "responses"),
            model("free-embedding", Some(true), "embeddings"),
        ];
        assert_eq!(
            pick_default_model(&models).as_deref(),
            Some("free-responses")
        );
        assert_eq!(
            pick_default_model(&[model("paid-chat", Some(false), "chat-completions")]),
            None,
            "there is no automatic paid fallback"
        );
        assert_eq!(
            pick_default_model(&[model("unpriced", None, "chat-completions")]),
            None,
            "unknown cost is not free"
        );
        assert_eq!(pick_default_model(&[]), None);
        assert_eq!(
            pick_default_model(&[model("embedding", Some(true), "embeddings")]),
            None,
            "a model the harness cannot run is never a default"
        );
    }
}
