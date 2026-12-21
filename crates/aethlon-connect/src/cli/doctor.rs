//! `aethlon-connect doctor`: end-to-end diagnostics with honest PASS/FAIL/SKIP.

use std::collections::BTreeSet;
use std::net::IpAddr;
use std::time::Duration;

use bytes::Bytes;
use serde::Serialize;
use tokio::net::TcpStream;
use url::Url;

use crate::config::{Credentials, normalize_relay_url};
use crate::error::Result;
use crate::protocol::TunnelInfo;
use crate::transport::http::{request, request_json};
use crate::transport::tls::{build_tls_config, probe_tls};
use crate::transport::ws::probe_relay_ws;

#[derive(Clone, Debug, Serialize)]
pub struct Check {
    pub name: String,
    pub status: String,
    pub detail: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct DoctorReport {
    pub ok: bool,
    pub checks: Vec<Check>,
    pub passed: usize,
    pub failed: usize,
    pub skipped: usize,
}

impl DoctorReport {
    fn new() -> Self {
        Self {
            ok: true,
            checks: Vec::new(),
            passed: 0,
            failed: 0,
            skipped: 0,
        }
    }

    fn add(&mut self, name: &str, status: &str, detail: impl Into<String>) {
        match status {
            "pass" => self.passed += 1,
            "fail" => {
                self.failed += 1;
                self.ok = false;
            }
            _ => self.skipped += 1,
        }
        self.checks.push(Check {
            name: name.to_string(),
            status: status.to_string(),
            detail: detail.into(),
        });
    }

    pub fn render_human(&self) -> String {
        let mut out = String::new();
        out.push_str("Aethlon Connect doctor\n\n");
        let width = self
            .checks
            .iter()
            .map(|c| c.name.len())
            .max()
            .unwrap_or(10)
            .min(34);
        for c in &self.checks {
            let tag = match c.status.as_str() {
                "pass" => "PASS",
                "fail" => "FAIL",
                _ => "SKIP",
            };
            out.push_str(&format!(
                "[{tag}] {:width$}  {}\n",
                c.name,
                c.detail,
                width = width
            ));
        }
        out.push_str(&format!(
            "\n{} passed, {} failed, {} skipped\n",
            self.passed, self.failed, self.skipped
        ));
        out
    }
}

pub async fn run_doctor(creds: &Credentials, port: Option<u16>) -> Result<DoctorReport> {
    let mut report = DoctorReport::new();
    let tls = build_tls_config()?;
    let relay = match normalize_relay_url(&creds.relay_url) {
        Ok(r) => r,
        Err(err) => {
            report.add("configuration", "fail", err.to_string());
            return Ok(report);
        }
    };
    let parsed = Url::parse(&relay)?;
    let host = parsed.host_str().unwrap_or("").to_string();
    let default_port = if parsed.scheme() == "https" { 443 } else { 80 };
    let relay_port = parsed.port().unwrap_or(default_port);

    // 1. DNS resolution.
    let dns = tokio::time::timeout(
        Duration::from_secs(5),
        tokio::net::lookup_host((host.as_str(), relay_port)),
    )
    .await;
    match dns {
        Ok(Ok(addrs)) => {
            let ips: Vec<String> = addrs.map(|a| a.ip().to_string()).collect();
            if ips.is_empty() {
                report.add(
                    "dns",
                    "fail",
                    format!("{host} did not resolve to any address"),
                );
            } else {
                let shown: Vec<String> = ips.iter().take(3).cloned().collect();
                let suffix = if ips.len() > 3 { ", ..." } else { "" };
                report.add(
                    "dns",
                    "pass",
                    format!("{host} resolved to {}{}", shown.join(", "), suffix),
                );
            }
        }
        Ok(Err(err)) => report.add("dns", "fail", format!("could not resolve {host}: {err}")),
        Err(_) => report.add("dns", "fail", format!("DNS lookup for {host} timed out")),
    }

    // 2. TLS certificate verification.
    if parsed.scheme() == "https" {
        match probe_tls(&tls, &host, relay_port, Duration::from_secs(8)).await {
            Ok(()) => report.add(
                "tls",
                "pass",
                format!("{host}:{relay_port} presented a valid certificate chain for {host}"),
            ),
            Err(err) => report.add("tls", "fail", err.to_string()),
        }
    } else {
        report.add(
            "tls",
            "skip",
            "relay uses plain HTTP (local testing only); use https:// in production",
        );
    }

    // 3. Relay connectivity.
    let health_url = format!("{relay}/healthz");
    match request(
        &tls,
        "GET",
        &health_url,
        &[],
        None,
        Duration::from_secs(8),
        64 * 1024,
    )
    .await
    {
        Ok(resp) if resp.status == 200 => {
            let body_ok = serde_json::from_slice::<serde_json::Value>(&resp.body)
                .ok()
                .and_then(|v| v.get("status").and_then(|s| s.as_str()).map(|s| s == "ok"))
                .unwrap_or(false);
            if body_ok {
                report.add(
                    "relay",
                    "pass",
                    format!("{relay}/healthz returned status ok"),
                );
            } else {
                report.add(
                    "relay",
                    "fail",
                    "health endpoint returned an unexpected body",
                );
            }
        }
        Ok(resp) => report.add(
            "relay",
            "fail",
            format!("health endpoint returned HTTP {}", resp.status),
        ),
        Err(err) => report.add("relay", "fail", err.to_string()),
    }

    // 4. Credential validity + tunnel list.
    let tunnels_url = format!("{relay}/api/v1/tunnels");
    let mut tunnels: Vec<TunnelInfo> = Vec::new();
    match request_json(
        &tls,
        "GET",
        &tunnels_url,
        Some(&creds.credential),
        None,
        Duration::from_secs(8),
    )
    .await
    {
        Ok(resp) => {
            #[derive(serde::Deserialize)]
            struct List {
                #[serde(default)]
                tunnels: Vec<TunnelInfo>,
            }
            match resp.json::<List>() {
                Ok(list) => {
                    tunnels = list.tunnels;
                    report.add(
                        "credential",
                        "pass",
                        format!(
                            "device {} accepted; {} active tunnel(s) registered",
                            creds.device_id,
                            tunnels.len()
                        ),
                    );
                }
                Err(err) => report.add("credential", "fail", err.to_string()),
            }
        }
        Err(err) => report.add("credential", "fail", err.to_string()),
    }

    // 5. WebSocket connectivity (probe handshake does not disturb a running daemon).
    let ws_url = if let Some(rest) = relay.strip_prefix("https://") {
        format!("wss://{rest}/v1/connect?probe=1")
    } else if let Some(rest) = relay.strip_prefix("http://") {
        format!("ws://{rest}/v1/connect?probe=1")
    } else {
        String::new()
    };
    match probe_relay_ws(&tls, &ws_url, &creds.credential, Duration::from_secs(8)).await {
        Ok(()) => report.add(
            "websocket",
            "pass",
            "authenticated WebSocket handshake, protocol 1 hello and close succeeded",
        ),
        Err(err) => report.add("websocket", "fail", err.to_string()),
    }

    // 6. Local service reachability.
    let mut ports: BTreeSet<u16> = BTreeSet::new();
    if let Some(p) = port {
        ports.insert(p);
    }
    for t in &tunnels {
        ports.insert(t.local_port);
    }
    if ports.is_empty() {
        report.add(
            "local_service",
            "skip",
            "no tunnel ports registered; pass --port to check a local service",
        );
    } else {
        for p in ports {
            let name = format!("local_127.0.0.1:{p}");
            match tokio::time::timeout(Duration::from_secs(2), TcpStream::connect(("127.0.0.1", p)))
                .await
            {
                Ok(Ok(_)) => report.add(&name, "pass", "TCP connection accepted"),
                Ok(Err(err)) => report.add(&name, "fail", format!("connection failed: {err}")),
                Err(_) => report.add(&name, "fail", "connection timed out"),
            }
        }
    }

    // 7. Tunnel authorization.
    if tunnels.is_empty() {
        report.add(
            "tunnel_authorization",
            "pass",
            "no tunnels registered; nothing is exposed",
        );
    } else {
        let all_private = tunnels.iter().all(|t| t.access == "private");
        if !all_private {
            report.add(
                "tunnel_authorization",
                "fail",
                "one or more tunnels do not use the private access policy",
            );
        } else {
            let sample = &tunnels[0];
            let url = Url::parse(&sample.url).ok();
            let local_host = url
                .as_ref()
                .and_then(|u| u.host_str())
                .map(|h| {
                    h.ends_with(".localhost") || h == "localhost" || h.parse::<IpAddr>().is_ok()
                })
                .unwrap_or(false);
            if local_host {
                report.add(
                    "tunnel_authorization",
                    "skip",
                    format!(
                        "{} tunnel(s) are private; local preview URLs need local DNS so the unauthenticated request probe was skipped",
                        tunnels.len()
                    ),
                );
            } else {
                let probe_url = format!("{}/", sample.url.trim_end_matches('/'));
                match request(
                    &tls,
                    "GET",
                    &probe_url,
                    &[],
                    Some(Bytes::new()),
                    Duration::from_secs(8),
                    64 * 1024,
                )
                .await
                {
                    Ok(resp) if resp.status == 401 || resp.status == 403 => report.add(
                        "tunnel_authorization",
                        "pass",
                        format!(
                            "{} tunnel(s) are private; an unauthenticated request to {} was rejected with HTTP {}",
                            tunnels.len(),
                            sample.id,
                            resp.status
                        ),
                    ),
                    Ok(resp) if resp.status == 200 => report.add(
                        "tunnel_authorization",
                        "fail",
                        format!(
                            "unauthenticated request to {} returned HTTP 200; access control is not enforced",
                            sample.id
                        ),
                    ),
                    Ok(resp) => report.add(
                        "tunnel_authorization",
                        "fail",
                        format!(
                            "unauthenticated request to {} returned unexpected HTTP {}",
                            sample.id, resp.status
                        ),
                    ),
                    Err(err) => report.add(
                        "tunnel_authorization",
                        "fail",
                        format!("could not probe preview URL: {err}"),
                    ),
                }
            }
        }
    }

    Ok(report)
}
