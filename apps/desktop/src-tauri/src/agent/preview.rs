//! Shared plumbing for local preview webviews.
//!
//! Both the design-mode picker and the browser DevTools window load a user
//! dev server in a dedicated Tauri webview. They must agree on what counts as
//! a local URL and on the WebView2 environment arguments, because Windows
//! rejects a second environment with different options on the shared user-data
//! folder (`ERROR_INVALID_STATE`).

use serde::Serialize;
use std::time::Duration;
use tauri::{AppHandle, Manager};

/// Must stay byte-identical to `app.windows[*].additionalBrowserArgs` in
/// `apps/desktop/src-tauri/tauri.conf.json`. WebView2 rejects a window whose environment
/// options differ from the live shared user-data folder (ERROR_INVALID_STATE),
/// which leaves a registered but dead preview webview.
pub const PREVIEW_BROWSER_ARGS: &str =
    "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection \
     --enable-features=ParallelDownloading --process-per-site --disk-cache-size=33554432";

/// Parse a local preview URL. Only loopback HTTP(S) is accepted: these
/// webviews deliberately have no capabilities, and a remotely hosted page in
/// one would be a second, uninspected browser inside the app.
pub fn parse_loopback(input: &str) -> Result<url::Url, String> {
    let parsed = url::Url::parse(input.trim()).map_err(|e| format!("Invalid preview URL: {e}"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err("Local previews only support http:// and https:// URLs".to_string());
    }
    let host = parsed
        .host()
        .ok_or_else(|| "Preview URL has no host".to_string())?;
    let loopback = match host {
        url::Host::Domain(domain) => {
            domain.eq_ignore_ascii_case("localhost") || domain.ends_with(".localhost")
        }
        url::Host::Ipv4(ip) => ip.is_loopback(),
        url::Host::Ipv6(ip) => ip.is_loopback(),
    };
    if !loopback {
        return Err(
            "Local previews are limited to local dev servers (localhost or 127.0.0.1)".to_string(),
        );
    }
    Ok(parsed)
}

/// What a loopback probe found. `reachable: false` is a normal answer, not a
/// command error: the preview pane uses it to show a recovery state instead of
/// mounting an iframe that would render Chromium's refused-connection page.
#[derive(Debug, Clone, Serialize)]
pub struct LoopbackProbe {
    pub reachable: bool,
    pub url: String,
    pub host: String,
    pub port: u16,
    pub error: Option<String>,
}

/// Parse a loopback preview URL into the host and TCP port a probe needs.
pub fn probe_target(input: &str) -> Result<(url::Url, String, u16), String> {
    let parsed = parse_loopback(input)?;
    let host = parsed
        .host_str()
        .ok_or_else(|| "Preview URL has no host".to_string())?
        .trim_matches(|c| c == '[' || c == ']')
        .to_string();
    let port = parsed
        .port_or_known_default()
        .ok_or_else(|| "Preview URL has no port".to_string())?;
    Ok((parsed.clone(), host, port))
}

/// Open a TCP connection to the preview host. A refused connection is the
/// normal "dev server is not running" answer; only an invalid URL is an error.
pub async fn probe_loopback(input: &str) -> Result<LoopbackProbe, String> {
    let (parsed, host, port) = probe_target(input)?;
    // A hostname can resolve to both ::1 and 127.0.0.1 while a dev server
    // listens on only one family. Try every resolved address, not just the
    // first, and keep each attempt short so the pane still settles quickly.
    let addresses: Vec<std::net::SocketAddr> = match parsed.host() {
        Some(url::Host::Ipv4(ip)) => vec![std::net::SocketAddr::from((ip, port))],
        Some(url::Host::Ipv6(ip)) => vec![std::net::SocketAddr::from((ip, port))],
        Some(url::Host::Domain(domain)) => {
            let lookup = tokio::time::timeout(
                Duration::from_millis(600),
                tokio::net::lookup_host((domain, port)),
            )
            .await
            .map_err(|_| "host lookup timed out after 600 ms".to_string())?
            .map_err(|err| err.to_string())?;
            lookup.take(4).collect()
        }
        None => return Err("Preview URL has no host".to_string()),
    };
    if addresses.is_empty() {
        return Err("the host resolved to no address".to_string());
    }
    let mut errors = Vec::new();
    for address in addresses {
        match tokio::time::timeout(
            Duration::from_millis(450),
            tokio::net::TcpStream::connect(address),
        )
        .await
        {
            Ok(Ok(stream)) => {
                drop(stream);
                return Ok(LoopbackProbe {
                    reachable: true,
                    url: parsed.to_string(),
                    host,
                    port,
                    error: None,
                });
            }
            Ok(Err(err)) => errors.push(format!("{address}: {err}")),
            Err(_) => errors.push(format!("{address}: timed out")),
        }
    }
    Ok(LoopbackProbe {
        reachable: false,
        url: parsed.to_string(),
        host,
        port,
        error: Some(errors.join("; ")),
    })
}

/// Place a preview to the right of the agent window, matching its height.
pub fn beside_agent(app: &AppHandle) -> Option<(f64, f64, f64)> {
    let agent = app.get_webview_window("agent")?;
    let position = agent.outer_position().ok()?;
    let size = agent.outer_size().ok()?;
    let scale = agent.scale_factor().ok()?;
    if scale <= 0.0 {
        return None;
    }
    let x = (position.x as f64 + size.width as f64) / scale + 8.0;
    let y = position.y as f64 / scale;
    let height = size.height as f64 / scale;
    Some((x, y, height))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_loopback_preview_urls_are_allowed() {
        assert!(parse_loopback("http://localhost:3000").is_ok());
        assert!(parse_loopback("http://127.0.0.1:5173/app").is_ok());
        assert!(parse_loopback("http://[::1]:8080").is_ok());
        assert!(parse_loopback("http://dev.localhost:3000").is_ok());
        assert!(parse_loopback("https://example.com").is_err());
        assert!(parse_loopback("file:///C:/secret.html").is_err());
        assert!(parse_loopback("javascript:alert(1)").is_err());
        // LAN addresses and public IPs are not local dev servers.
        assert!(parse_loopback("http://192.168.1.8:3000").is_err());
        assert!(parse_loopback("http://8.8.8.8").is_err());
    }

    #[test]
    fn probe_target_reads_the_port_and_defaults() {
        let (_, host, port) = probe_target("http://localhost:3000/app").unwrap();
        assert_eq!(host, "localhost");
        assert_eq!(port, 3000);
        let (_, _, port) = probe_target("http://127.0.0.1").unwrap();
        assert_eq!(port, 80);
        let (_, _, port) = probe_target("https://127.0.0.1").unwrap();
        assert_eq!(port, 443);
        assert!(probe_target("https://example.com").is_err());
    }

    #[test]
    fn preview_browser_args_match_the_configured_windows() {
        let config = include_str!("../../tauri.conf.json");
        assert!(
            config.contains(PREVIEW_BROWSER_ARGS),
            "preview args diverged from tauri.conf.json"
        );
    }
}
