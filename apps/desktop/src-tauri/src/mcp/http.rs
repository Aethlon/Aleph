use anyhow::{anyhow, bail, Result};
use reqwest::{
    blocking::Client,
    header::{HeaderMap, HeaderName, HeaderValue},
    Url,
};
use serde_json::Value;
use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Read},
};

const MAX_REPLY: u64 = 8 * 1024 * 1024;
pub const HTTP_PROTOCOL: &str = "2025-11-25";
pub const STATELESS_PROTOCOL: &str = "2026-07-28";

pub struct HttpConnection {
    client: Client,
    url: Url,
    headers: HeaderMap,
    pub version: String,
    session: Option<HeaderValue>,
}

impl HttpConnection {
    pub fn use_stateless(&mut self) {
        self.version = STATELESS_PROTOCOL.into();
        self.session = None;
    }

    pub fn parse_endpoint(url: &str) -> Result<Url> {
        let url = Url::parse(url).map_err(|_| anyhow!("Enter an absolute MCP server URL."))?;
        anyhow::ensure!(
            matches!(url.scheme(), "http" | "https")
                && url.host().is_some()
                && url.username().is_empty()
                && url.password().is_none()
                && url.fragment().is_none(),
            "Enter an HTTP or HTTPS MCP URL without embedded credentials or a fragment."
        );
        Ok(url)
    }

    pub fn new(url: &str, headers: HashMap<String, String>) -> Result<(Self, Vec<String>)> {
        let url = Self::parse_endpoint(url)?;
        let mut request_headers = HeaderMap::new();
        let mut secrets = Vec::new();
        for (key, mut value) in headers {
            let name = HeaderName::from_bytes(key.as_bytes())
                .map_err(|_| anyhow!("Invalid MCP header name."))?;
            anyhow::ensure!(
                !matches!(
                    name.as_str(),
                    "host"
                        | "content-length"
                        | "accept"
                        | "content-type"
                        | "mcp-session-id"
                        | "mcp-protocol-version"
                        | "mcp-method"
                        | "mcp-name"
                ),
                "That header is managed by HARU."
            );
            for _ in 0..16 {
                let Some((prefix, rest)) = value.split_once("${env:") else {
                    break;
                };
                let (variable, suffix) = rest
                    .split_once('}')
                    .ok_or_else(|| anyhow!("Invalid MCP environment reference."))?;
                anyhow::ensure!(
                    !variable.is_empty()
                        && variable
                            .chars()
                            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_'),
                    "Invalid MCP environment reference."
                );
                let resolved = std::env::var(variable).map_err(|_| {
                    anyhow!("Set {variable} in HARU’s environment before connecting.")
                })?;
                anyhow::ensure!(
                    !resolved.contains("${env:"),
                    "Nested MCP environment references are unsupported."
                );
                if !resolved.is_empty() {
                    secrets.push(resolved.clone());
                }
                value = format!("{prefix}{resolved}{suffix}");
            }
            anyhow::ensure!(
                !value.contains("${env:"),
                "Too many MCP environment references."
            );
            if !value.is_empty() {
                secrets.push(value.clone());
            }
            let mut header =
                HeaderValue::from_str(&value).map_err(|_| anyhow!("Invalid MCP header value."))?;
            header.set_sensitive(true);
            request_headers.insert(name, header);
        }
        if url.scheme() == "http" && !request_headers.is_empty() {
            anyhow::ensure!(
                matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]")),
                "Use HTTPS for a hosted MCP URL with custom headers."
            );
        }
        let client = Client::builder()
            .timeout(super::client::REQUEST_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        Ok((
            Self {
                client,
                url,
                headers: request_headers,
                version: HTTP_PROTOCOL.into(),
                session: None,
            },
            secrets,
        ))
    }

    pub fn exchange(
        &mut self,
        payload: &str,
        id: Option<u64>,
        method: &str,
    ) -> Result<Option<Value>> {
        let mut request = self
            .client
            .post(self.url.clone())
            .headers(self.headers.clone())
            .header("accept", "application/json, text/event-stream")
            .header("content-type", "application/json");
        if method != "initialize" {
            request = request.header("mcp-protocol-version", &self.version);
        }
        if self.version == STATELESS_PROTOCOL {
            request = request.header("mcp-method", method);
            let mut body: Value = serde_json::from_str(payload)?;
            if method == "tools/call" {
                if let Some(name) = body["params"]["name"].as_str() {
                    request = request.header("mcp-name", name);
                }
            }
            body["params"]["_meta"] = serde_json::json!({
                "io.modelcontextprotocol/protocolVersion": self.version,
                "io.modelcontextprotocol/clientInfo": { "name": "HARU", "version": env!("CARGO_PKG_VERSION") }
            });
            request = request.body(serde_json::to_vec(&body)?);
        } else {
            request = request.body(payload.to_owned());
        }
        if let Some(session) = &self.session {
            request = request.header("mcp-session-id", session);
        }
        let response = request
            .send()
            .map_err(|_| anyhow!("Could not reach the MCP endpoint."))?;
        let status = response.status();
        if status.as_u16() == 401 || status.as_u16() == 403 {
            bail!(
                "MCP authorization failed (HTTP {status}). Check the server’s credential header."
            );
        }
        anyhow::ensure!(status.is_success(), "MCP endpoint returned HTTP {status}.");
        if method == "initialize" {
            self.session = response.headers().get("mcp-session-id").cloned();
        }
        let Some(id) = id else { return Ok(None) };
        let is_stream = response
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|value| value.starts_with("text/event-stream"));
        let mut body = response.take(MAX_REPLY + 1);
        let reply = if is_stream {
            read_stream_reply(body, id)?
        } else {
            let mut bytes = Vec::new();
            body.read_to_end(&mut bytes)?;
            anyhow::ensure!(
                bytes.len() as u64 <= MAX_REPLY,
                "MCP reply exceeded the size limit."
            );
            let result: Value = serde_json::from_slice(&bytes)
                .map_err(|_| anyhow!("The URL did not return MCP JSON."))?;
            anyhow::ensure!(
                result["id"].as_u64() == Some(id),
                "MCP response ID did not match."
            );
            result
        };
        Ok(Some(reply))
    }
}

fn read_stream_reply(body: impl Read, id: u64) -> Result<Value> {
    let mut data = String::new();
    for line in BufReader::new(body).lines() {
        let line = line?;
        if let Some(value) = line.strip_prefix("data:") {
            if !data.is_empty() {
                data.push('\n');
            }
            data.push_str(value.strip_prefix(' ').unwrap_or(value));
        } else if line.is_empty() && !data.is_empty() {
            if let Ok(value) = serde_json::from_str::<Value>(&data) {
                if value["id"].as_u64() == Some(id) {
                    return Ok(value);
                }
            }
            data.clear();
        }
    }
    bail!("The MCP event stream closed without a matching reply.");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_matching_reply_after_pending_notifications() {
        let events = b": connected\n\ndata: {\"method\":\"notifications/progress\"}\n\ndata: {\"id\":4,\ndata: \"result\":{\"tools\":[]}}\n\n";
        assert_eq!(
            read_stream_reply(&events[..], 4).unwrap()["result"]["tools"],
            serde_json::json!([])
        );
        assert!(read_stream_reply(&events[..], 5).is_err());
    }
}
