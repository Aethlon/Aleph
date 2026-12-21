//! Authenticated Aleph dashboard theme preference bridge.
//!
//! The desktop keeps the local theme preference as the offline source of truth.
//! This module only exposes the two authenticated dashboard calls the sync
//! layer needs:
//!
//! - `GET  /api/preferences/theme` -> `{ theme: string | null, updatedAt: string | null }`
//! - `PUT  /api/preferences/theme` with `{ theme }` -> `{ theme, updatedAt }`
//!
//! The session access token comes from `crate::aleph_auth::access_token` and is
//! only ever placed in the `Authorization` header. It is never returned to the
//! frontend, logged, or sent to a configurable origin. Release builds always
//! talk to the trusted production dashboard origin; debug builds may opt into
//! an explicitly configured loopback origin for local dashboard development.

use serde::{Deserialize, Serialize};
use std::time::Duration;
use tauri::AppHandle;

const PRODUCTION_BASE_URL: &str = "https://aleph.aethlon.xyz";
const THEME_PATH: &str = "/api/preferences/theme";
const REQUEST_TIMEOUT_SECS: u64 = 20;
const MAX_ERROR_CHARS: usize = 300;

#[cfg(any(debug_assertions, test))]
const DEBUG_BASE_URL_ENV: &str = "HARU_ALEPH_THEME_BASE_URL";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AlephThemeGetResponse {
    #[serde(default)]
    pub theme: Option<String>,
    #[serde(default, alias = "updated_at")]
    pub updated_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AlephThemeSetResponse {
    pub theme: String,
    #[serde(default, alias = "updated_at")]
    pub updated_at: String,
}

fn truncate_chars(value: &str, max: usize) -> String {
    if value.chars().count() <= max {
        value.to_string()
    } else {
        format!("{}...", value.chars().take(max).collect::<String>())
    }
}

fn redact_secret(value: &str, secret: &str) -> String {
    if secret.is_empty() {
        value.to_string()
    } else {
        value.replace(secret, "[redacted]")
    }
}

fn validate_theme_input(theme: &str) -> Result<String, String> {
    let trimmed = theme.trim();
    if trimmed.is_empty() {
        return Err("Theme id is required.".to_string());
    }
    if trimmed.len() > 64
        || !trimmed.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-' || byte == b'_'
        })
    {
        return Err("Theme id is invalid.".to_string());
    }
    Ok(trimmed.to_string())
}

#[cfg(any(debug_assertions, test))]
fn parse_loopback_origin(raw: &str) -> Result<String, String> {
    let parsed = url::Url::parse(raw.trim())
        .map_err(|_| format!("{DEBUG_BASE_URL_ENV} must be a valid loopback URL."))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(format!("{DEBUG_BASE_URL_ENV} must use http or https."));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(format!(
            "{DEBUG_BASE_URL_ENV} must not include credentials."
        ));
    }
    let is_loopback = match parsed.host() {
        Some(url::Host::Domain(domain)) => domain.eq_ignore_ascii_case("localhost"),
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    };
    if !is_loopback {
        return Err(format!(
            "{DEBUG_BASE_URL_ENV} must point to a loopback host."
        ));
    }
    if parsed.query().is_some() || parsed.fragment().is_some() {
        return Err(format!(
            "{DEBUG_BASE_URL_ENV} must be an origin without query or fragment."
        ));
    }
    if !(parsed.path().is_empty() || parsed.path() == "/") {
        return Err(format!(
            "{DEBUG_BASE_URL_ENV} must be an origin without a path."
        ));
    }
    let mut origin = parsed;
    origin.set_path("");
    origin.set_query(None);
    origin.set_fragment(None);
    Ok(origin.as_str().trim_end_matches('/').to_string())
}

fn resolve_base_url() -> Result<String, String> {
    #[cfg(debug_assertions)]
    {
        if let Ok(raw) = std::env::var(DEBUG_BASE_URL_ENV) {
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                return parse_loopback_origin(trimmed);
            }
        }
    }
    Ok(PRODUCTION_BASE_URL.to_string())
}

fn client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(REQUEST_TIMEOUT_SECS))
        .user_agent(format!("aleph-desktop/{}", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|error| format!("Could not create Aleph theme HTTP client: {error}"))
}

fn dashboard_error(status: reqwest::StatusCode, body: &str, token: &str) -> String {
    let payload: serde_json::Value = serde_json::from_str(body).unwrap_or(serde_json::Value::Null);
    let raw_message = payload
        .get("error")
        .or_else(|| payload.get("message"))
        .and_then(|value| value.as_str())
        .unwrap_or(body)
        .trim();
    let message = if raw_message.is_empty() {
        format!("request failed ({status})")
    } else {
        truncate_chars(&redact_secret(raw_message, token), MAX_ERROR_CHARS)
    };
    format!("Aleph theme request rejected ({status}): {message}")
}

async fn fetch_theme(base_url: &str, token: &str) -> Result<AlephThemeGetResponse, String> {
    let response = client()?
        .get(format!("{base_url}{THEME_PATH}"))
        .bearer_auth(token)
        .header("Accept", "application/json")
        .send()
        .await
        .map_err(|error| format!("Could not reach the Aleph dashboard: {error}"))?;
    let status = response.status();
    let body = response.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(dashboard_error(status, &body, token));
    }
    serde_json::from_str::<AlephThemeGetResponse>(&body)
        .map_err(|error| format!("Aleph dashboard returned an invalid theme preference: {error}"))
}

async fn save_theme(
    base_url: &str,
    token: &str,
    theme: &str,
) -> Result<AlephThemeSetResponse, String> {
    let response = client()?
        .put(format!("{base_url}{THEME_PATH}"))
        .bearer_auth(token)
        .header("Accept", "application/json")
        .json(&serde_json::json!({ "theme": theme }))
        .send()
        .await
        .map_err(|error| format!("Could not reach the Aleph dashboard: {error}"))?;
    let status = response.status();
    let body = response.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(dashboard_error(status, &body, token));
    }
    serde_json::from_str::<AlephThemeSetResponse>(&body)
        .map_err(|error| format!("Aleph dashboard returned an invalid theme update: {error}"))
}

/// Read the signed-in user's dashboard theme preference.
#[tauri::command]
pub async fn aleph_theme_get(app: AppHandle) -> Result<AlephThemeGetResponse, String> {
    let base_url = resolve_base_url()?;
    let token = crate::aleph_auth::access_token(&app).await?;
    fetch_theme(&base_url, &token).await
}

/// Save the signed-in user's dashboard theme preference.
#[tauri::command]
pub async fn aleph_theme_set(
    app: AppHandle,
    theme: String,
) -> Result<AlephThemeSetResponse, String> {
    let theme = validate_theme_input(&theme)?;
    let base_url = resolve_base_url()?;
    let token = crate::aleph_auth::access_token(&app).await?;
    save_theme(&base_url, &token, &theme).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn production_origin_is_the_trusted_dashboard() {
        assert_eq!(PRODUCTION_BASE_URL, "https://aleph.aethlon.xyz");
    }

    #[test]
    fn debug_loopback_origin_accepts_only_loopback_origins() {
        assert_eq!(
            parse_loopback_origin("http://127.0.0.1:3000/").unwrap(),
            "http://127.0.0.1:3000"
        );
        assert_eq!(
            parse_loopback_origin("http://localhost:3000").unwrap(),
            "http://localhost:3000"
        );
        assert_eq!(
            parse_loopback_origin("http://[::1]:3000").unwrap(),
            "http://[::1]:3000"
        );

        for rejected in [
            "https://evil.example",
            "http://10.0.0.5:3000",
            "http://127.0.0.1.evil.example:3000",
            "http://user:pass@127.0.0.1:3000",
            "http://127.0.0.1:3000/prefix",
            "http://127.0.0.1:3000/?next=https://evil.example",
            "ftp://127.0.0.1:3000",
        ] {
            assert!(
                parse_loopback_origin(rejected).is_err(),
                "expected {rejected} to be rejected"
            );
        }
    }

    #[test]
    fn theme_input_is_bounded_to_builtin_id_shape() {
        assert_eq!(
            validate_theme_input(" tokyo-night ").unwrap(),
            "tokyo-night"
        );
        assert_eq!(
            validate_theme_input("opencode-light").unwrap(),
            "opencode-light"
        );
        assert_eq!(validate_theme_input("crew").unwrap(), "crew");

        for rejected in [
            "",
            "  ",
            "Nord",
            "two words",
            "bad/id",
            "custom-dark!",
            &"a".repeat(65),
        ] {
            assert!(
                validate_theme_input(rejected).is_err(),
                "expected {rejected:?} to be rejected"
            );
        }
    }

    #[test]
    fn theme_payloads_accept_camel_and_snake_case() {
        let camel: AlephThemeGetResponse =
            serde_json::from_str(r#"{"theme":"nord","updatedAt":"2026-12-19T12:00:00.000Z"}"#)
                .unwrap();
        assert_eq!(camel.theme.as_deref(), Some("nord"));
        assert_eq!(
            camel.updated_at.as_deref(),
            Some("2026-12-19T12:00:00.000Z")
        );

        let snake: AlephThemeGetResponse =
            serde_json::from_str(r#"{"theme":null,"updated_at":null}"#).unwrap();
        assert_eq!(snake.theme, None);
        assert_eq!(snake.updated_at, None);

        let saved: AlephThemeSetResponse =
            serde_json::from_str(r#"{"theme":"sand","updated_at":"2026-12-19T12:00:01.000Z"}"#)
                .unwrap();
        assert_eq!(saved.theme, "sand");
        assert_eq!(saved.updated_at, "2026-12-19T12:00:01.000Z");
    }

    #[test]
    fn dashboard_errors_never_echo_the_access_token() {
        let message = dashboard_error(
            reqwest::StatusCode::UNAUTHORIZED,
            r#"{"error":"bad bearer super-secret-token"}"#,
            "super-secret-token",
        );
        assert!(message.contains("401"));
        assert!(message.contains("[redacted]"));
        assert!(!message.contains("super-secret-token"));
    }
}
