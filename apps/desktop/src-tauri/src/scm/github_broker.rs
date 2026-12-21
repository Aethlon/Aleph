//! Aleph dashboard-brokered GitHub OAuth Device Flow.
//!
//! The desktop sends the start/poll calls to the Aleph backend, which owns the
//! GitHub OAuth App Client ID and verifies the flow. The returned access token
//! is stored encrypted in the local SCM credential store; it is never returned
//! to the frontend.

use std::time::Duration;

use serde_json::Value;

use crate::scm::credentials::save_connection;
use crate::scm::types::{ScmAuthKind, ScmOAuthDeviceStart, ScmProviderConnection, ScmProviderKind};

fn client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .user_agent(format!("haru-desktop/{}", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|error| format!("Could not create GitHub broker client: {error}"))
}

fn apply_device_auth(
    mut request: reqwest::RequestBuilder,
    app: &tauri::AppHandle,
) -> reqwest::RequestBuilder {
    if let Ok(Some((device_id, credential))) = crate::network::aethlon_link::linked_sync_auth(app) {
        request = request
            .header("Authorization", format!("Bearer {credential}"))
            .header("X-Aleph-Device-Id", device_id);
    }
    request
}

fn error_message(body: &str, fallback: &str) -> String {
    serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|value| {
            value
                .get("error")
                .or_else(|| value.get("message"))
                .and_then(|item| item.as_str())
                .map(str::to_string)
        })
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| fallback.to_string())
}

pub async fn start_brokered_device_flow(
    app: &tauri::AppHandle,
    host: Option<String>,
) -> Result<ScmOAuthDeviceStart, String> {
    let base = crate::network::aethlon_link::dashboard_base_url();
    let url = format!("{base}/api/integrations/github/device/start");
    let request = client()?.post(&url).json(&serde_json::json!({
        "host": host.unwrap_or_else(|| "github.com".to_string()),
    }));
    let response = apply_device_auth(request, app)
        .send()
        .await
        .map_err(|error| format!("GitHub broker unreachable: {error}"))?;
    let status = response.status();
    let body = response.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(error_message(
            &body,
            &format!("GitHub broker start failed ({status})."),
        ));
    }
    let value: Value = serde_json::from_str(&body)
        .map_err(|_| "GitHub broker returned an invalid start response.".to_string())?;
    let flow_id = value
        .get("flowId")
        .or_else(|| value.get("flow_id"))
        .and_then(Value::as_str)
        .ok_or_else(|| "GitHub broker response is missing flowId.".to_string())?;
    Ok(ScmOAuthDeviceStart {
        flow_id: format!("broker:{flow_id}"),
        verification_url: value
            .get("verificationUrl")
            .or_else(|| value.get("verification_url"))
            .and_then(Value::as_str)
            .unwrap_or("https://github.com/login/device")
            .to_string(),
        user_code: value
            .get("userCode")
            .or_else(|| value.get("user_code"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        interval_secs: value
            .get("intervalSecs")
            .or_else(|| value.get("interval_secs"))
            .and_then(Value::as_u64)
            .unwrap_or(5),
        expires_in_secs: value
            .get("expiresInSecs")
            .or_else(|| value.get("expires_in_secs"))
            .and_then(Value::as_u64)
            .unwrap_or(900),
    })
}

pub async fn poll_brokered_device_flow(
    app: &tauri::AppHandle,
    flow_id: &str,
) -> Result<Option<ScmProviderConnection>, String> {
    let base = crate::network::aethlon_link::dashboard_base_url();
    let url = format!("{base}/api/integrations/github/device/poll");
    let request = client()?.post(&url).json(&serde_json::json!({
        "flowId": flow_id,
    }));
    let response = apply_device_auth(request, app)
        .send()
        .await
        .map_err(|error| format!("GitHub broker unreachable: {error}"))?;
    let status = response.status();
    let body = response.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(error_message(
            &body,
            &format!("GitHub broker poll failed ({status})."),
        ));
    }
    let value: Value = serde_json::from_str(&body)
        .map_err(|_| "GitHub broker returned an invalid poll response.".to_string())?;
    if value.get("pending").and_then(Value::as_bool) == Some(true)
        || value.get("status").and_then(Value::as_str) == Some("pending")
    {
        return Ok(None);
    }
    let token = value
        .get("accessToken")
        .or_else(|| value.get("access_token"))
        .and_then(Value::as_str)
        .filter(|token| !token.trim().is_empty())
        .ok_or_else(|| "GitHub broker did not return an access token.".to_string())?;
    let host = value
        .get("host")
        .and_then(Value::as_str)
        .filter(|host| !host.trim().is_empty())
        .unwrap_or("github.com");
    let account = value
        .get("account")
        .and_then(Value::as_str)
        .filter(|account| !account.trim().is_empty());
    let scopes = value
        .get("scopes")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
        .unwrap_or_else(|| vec!["repo".to_string()]);
    let base_url = crate::scm::credentials::default_base_url(ScmProviderKind::Github, host);
    let label = account
        .map(|login| format!("GitHub ({login})"))
        .unwrap_or_else(|| format!("GitHub ({host})"));
    let connection = save_connection(
        ScmProviderKind::Github,
        &label,
        host,
        Some(&base_url),
        ScmAuthKind::Oauth,
        account,
        Some(token),
        None,
        &scopes,
    )?;
    Ok(Some(connection))
}
