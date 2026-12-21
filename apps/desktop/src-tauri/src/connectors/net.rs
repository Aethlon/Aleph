//! Outbound URL safety, bounded output and secret redaction helpers.
//!
//! Connector egress mirrors the Crew safety floor: only http(s), never cloud
//! metadata endpoints, and by default never loopback / private / link-local /
//! LAN hosts. `allow_private: true` in a webhook or generic HTTP connector can
//! opt into loopback/LAN targets, but metadata, link-local and multicast
//! destinations stay blocked.

use std::net::{IpAddr, Ipv4Addr};

/// Response bodies are capped at 64 KiB before they are parsed or returned.
pub const MAX_RESPONSE_BYTES: usize = 64 * 1024;
/// Outbound connector requests time out after 20 seconds.
pub const REQUEST_TIMEOUT_SECS: u64 = 20;

fn normalize_host(host: &str) -> String {
    host.trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim_end_matches('.')
        .to_ascii_lowercase()
}

fn metadata_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            v4 == Ipv4Addr::new(169, 254, 169, 254)
                || v4 == Ipv4Addr::new(169, 254, 170, 2)
                || v4 == Ipv4Addr::new(100, 100, 100, 200)
        }
        IpAddr::V6(v6) => {
            // AWS IMDSv2 IPv6 endpoint (fd00:ec2::254).
            v6.segments() == [0xfd00, 0x0ec2, 0, 0, 0, 0, 0, 0x0254]
        }
    }
}

fn ip_safety_reason(ip: IpAddr, allow_private: bool) -> Option<String> {
    if metadata_ip(ip) {
        return Some(format!(
            "address '{ip}' is a cloud metadata endpoint and is blocked"
        ));
    }
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            if v4.is_unspecified() || v4.is_multicast() || v4.is_broadcast() || o[0] == 0 {
                return Some(format!(
                    "address '{v4}' is not a valid public destination and is blocked"
                ));
            }
            if v4.is_link_local() {
                return Some(format!("address '{v4}' is link-local and is blocked"));
            }
            let private =
                v4.is_loopback() || v4.is_private() || (o[0] == 100 && (64..=127).contains(&o[1]));
            if private && !allow_private {
                return Some(format!(
                    "address '{v4}' is a loopback/private/LAN address and is blocked"
                ));
            }
            None
        }
        IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return ip_safety_reason(IpAddr::V4(mapped), allow_private);
            }
            let first = v6.segments()[0];
            if v6.is_unspecified() || v6.is_multicast() {
                return Some(format!(
                    "address '{v6}' is not a valid public destination and is blocked"
                ));
            }
            if (first & 0xffc0) == 0xfe80 {
                return Some(format!("address '{v6}' is link-local and is blocked"));
            }
            let private = v6.is_loopback() || (first & 0xfe00) == 0xfc00;
            if private && !allow_private {
                return Some(format!(
                    "address '{v6}' is a loopback/private address and is blocked"
                ));
            }
            None
        }
    }
}

/// Returns why a hostname/IP literal is unsafe, or `None` when it is allowed.
pub fn host_safety_reason(host: &str, allow_private: bool) -> Option<String> {
    let host = normalize_host(host);
    if host.is_empty() {
        return Some("URL host is empty".to_string());
    }
    if host == "metadata"
        || host == "metadata.google.internal"
        || host.ends_with(".metadata.google.internal")
        || host == "metadata.azure.internal"
        || host == "instance-data"
        || host == "169.254.169.254"
        || host == "fd00:ec2::254"
    {
        return Some(format!(
            "host '{host}' is a cloud metadata endpoint and is blocked"
        ));
    }
    if host == "localhost" || host.ends_with(".localhost") {
        return if allow_private {
            None
        } else {
            Some(format!("host '{host}' is a loopback host and is blocked"))
        };
    }
    if host.ends_with(".internal") {
        return Some(format!("host '{host}' is an internal host and is blocked"));
    }
    if host.ends_with(".local") || host.ends_with(".lan") || host.ends_with(".home.arpa") {
        return if allow_private {
            None
        } else {
            Some(format!("host '{host}' is a local/LAN host and is blocked"))
        };
    }
    if let Ok(ip) = host.parse::<IpAddr>() {
        return ip_safety_reason(ip, allow_private);
    }
    None
}

/// Returns why a raw URL is unsafe, or `None` when it is allowed.
pub fn url_safety_reason(raw: &str, allow_private: bool) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Some("URL is empty".to_string());
    }
    let parsed = match url::Url::parse(trimmed) {
        Ok(url) => url,
        Err(_) => return Some(format!("URL '{trimmed}' is not a valid absolute URL")),
    };
    let scheme = parsed.scheme().to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return Some(format!(
            "URL scheme '{scheme}' is not allowed (use http or https)"
        ));
    }
    let Some(host) = parsed.host_str() else {
        return Some("URL has no host".to_string());
    };
    host_safety_reason(host, allow_private)
}

/// Validate a URL and return the parsed value or a clear safety error.
pub fn validate_url(raw: &str, allow_private: bool) -> Result<url::Url, String> {
    let trimmed = raw.trim();
    let parsed =
        url::Url::parse(trimmed).map_err(|_| format!("URL '{trimmed}' is not a valid URL."))?;
    if let Some(reason) = url_safety_reason(trimmed, allow_private) {
        return Err(format!("Unsafe URL: {reason}."));
    }
    Ok(parsed)
}

/// Replace any occurrence of a stored secret value in text with `***`.
pub fn redact_secrets(text: &str, secrets: &[String]) -> String {
    let mut out = text.to_string();
    for secret in secrets {
        let secret = secret.trim();
        if secret.len() < 4 {
            continue;
        }
        if out.contains(secret) {
            out = out.replace(secret, "***");
        }
        let encoded = urlencoding::encode(secret);
        if encoded != secret && out.contains(encoded.as_ref()) {
            out = out.replace(encoded.as_ref(), "***");
        }
    }
    out
}

/// Bound a string for audit detail / error messages.
pub fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    if max_chars == 0 {
        return String::new();
    }
    let mut out: String = text.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metadata_loopback_and_lan_hosts_are_blocked_by_default() {
        for url in [
            "http://localhost:8080/hook",
            "http://127.0.0.1/hook",
            "http://10.0.0.5/hook",
            "http://192.168.1.20/hook",
            "http://172.16.0.2/hook",
            "http://169.254.169.254/latest/meta-data/",
            "http://metadata.google.internal/computeMetadata/v1/",
            "http://[::1]/hook",
            "http://[fc00::1]/hook",
            "http://[::ffff:127.0.0.1]/hook",
            "http://printer.local/hook",
            "http://service.internal/hook",
            "file:///etc/passwd",
            "ftp://example.com/file",
        ] {
            assert!(
                url_safety_reason(url, false).is_some(),
                "{url} should be blocked by default"
            );
        }
    }

    #[test]
    fn public_https_is_allowed() {
        assert!(url_safety_reason("https://api.github.com/user", false).is_none());
        assert!(url_safety_reason("https://hooks.example.com/haru", false).is_none());
        assert!(url_safety_reason("https://8.8.8.8/dns", false).is_none());
    }

    #[test]
    fn allow_private_opens_loopback_and_lan_but_never_metadata() {
        assert!(url_safety_reason("http://127.0.0.1:9000/hook", true).is_none());
        assert!(url_safety_reason("http://localhost:9000/hook", true).is_none());
        assert!(url_safety_reason("http://192.168.1.5/hook", true).is_none());
        assert!(url_safety_reason("http://169.254.169.254/latest/meta-data/", true).is_some());
        assert!(url_safety_reason("http://metadata.google.internal/x", true).is_some());
        assert!(url_safety_reason("http://service.internal/x", true).is_some());
        assert!(url_safety_reason("http://[fd00:ec2::254]/x", true).is_some());
        assert!(url_safety_reason("file:///etc/passwd", true).is_some());
    }

    #[test]
    fn secrets_are_redacted_in_errors() {
        let text =
            "request ab to https://api.example.com?token=supersecret123 failed with supersecret123";
        let redacted = redact_secrets(text, &["supersecret123".to_string(), "ab".to_string()]);
        assert!(!redacted.contains("supersecret123"));
        assert!(redacted.contains("***"));
        // Secrets shorter than 4 chars are not redacted to avoid mangling output.
        assert!(redacted.contains("ab"));
    }

    #[test]
    fn audit_detail_truncation_bounds_length() {
        let text = "x".repeat(2000);
        let out = truncate_chars(&text, 500);
        assert_eq!(out.chars().count(), 500);
        assert!(out.ends_with('…'));
    }
}
