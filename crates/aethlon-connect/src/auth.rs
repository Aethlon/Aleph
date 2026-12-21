//! Enrollment, credential parsing and local IPC token generation.

use std::sync::Arc;
use std::time::Duration;

use rustls::ClientConfig;

use crate::config::{Credentials, normalize_relay_url};
use crate::error::{Error, Result};
use crate::transport::http::request_json;

#[derive(serde::Deserialize)]
struct EnrollResponse {
    device_id: String,
    credential: String,
}

/// Exchange a one-time enrollment token for a revocable device credential.
/// The enrollment token is sent only in the POST body over TLS (or loopback
/// HTTP during local testing) and is never included in logs or URLs.
pub async fn enroll(
    tls: &Arc<ClientConfig>,
    relay_url: &str,
    enrollment_token: &str,
    device_name: &str,
) -> Result<Credentials> {
    let relay_url = normalize_relay_url(relay_url)?;
    let token = enrollment_token.trim();
    if token.is_empty() {
        return Err(Error::Config("enrollment token is required".into()));
    }
    let name = device_name.trim();
    if name.is_empty() || name.len() > 64 {
        return Err(Error::Config(
            "device name must be between 1 and 64 characters".into(),
        ));
    }
    let body = serde_json::json!({
        "token": token,
        "device_name": name,
    });
    let url = format!("{relay_url}/api/v1/enroll");
    let response = request_json(
        tls,
        "POST",
        &url,
        None,
        Some(&body),
        Duration::from_secs(15),
    )
    .await?;
    let parsed: EnrollResponse = response.json()?;
    if !parsed.device_id.starts_with("dev_") || !parsed.credential.starts_with("acd_") {
        return Err(Error::Protocol(
            "relay enrollment response did not contain valid credentials".into(),
        ));
    }
    Ok(Credentials {
        relay_url,
        device_id: parsed.device_id,
        credential: parsed.credential,
        device_name: Some(name.to_string()),
    })
}

/// Generate a random 256-bit local IPC bearer token (hex encoded).
pub fn generate_ipc_token() -> Result<String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes)
        .map_err(|e| Error::Other(format!("OS randomness unavailable: {e}")))?;
    let mut out = String::with_capacity(64);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    Ok(out)
}

/// Default device name derived from the host environment.
pub fn default_device_name() -> String {
    for key in ["AETHLON_DEVICE_NAME", "HOSTNAME", "COMPUTERNAME"] {
        if let Ok(v) = std::env::var(key) {
            let v = v.trim();
            if !v.is_empty() {
                return v.chars().take(64).collect();
            }
        }
    }
    "connector".to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ipc_tokens_are_random_and_long() {
        let a = generate_ipc_token().unwrap();
        let b = generate_ipc_token().unwrap();
        assert_eq!(a.len(), 64);
        assert_ne!(a, b);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
    }
}
