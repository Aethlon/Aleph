//! WebSocket connection helpers for relay control/data sockets and local
//! service WebSocket handshakes.

use std::sync::Arc;
use std::time::Duration;

use rustls::ClientConfig;
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Error as WsError;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::handshake::client::Response as WsHandshakeResponse;
use tokio_tungstenite::tungstenite::http::header::{HeaderName, HeaderValue};
use tokio_tungstenite::tungstenite::http::{Request, Uri};
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::{
    Connector, MaybeTlsStream, WebSocketStream, client_async_with_config,
    connect_async_tls_with_config,
};

use crate::error::{Error, Result};
use crate::protocol::{PROTOCOL_HEADER, PROTOCOL_VERSION};

pub type RelaySocket = WebSocketStream<MaybeTlsStream<TcpStream>>;
pub type LocalSocket = WebSocketStream<TcpStream>;

/// Bounded WebSocket configuration: limits incoming messages/frames and the
/// write buffer so a slow peer creates backpressure rather than unbounded RAM.
pub fn ws_config(max_message: usize) -> WebSocketConfig {
    WebSocketConfig::default()
        .max_message_size(Some(max_message))
        .max_frame_size(Some(max_message))
        .max_write_buffer_size(max_message.saturating_mul(2).saturating_add(1024))
        .read_buffer_size(16 * 1024)
        .write_buffer_size(16 * 1024)
}

fn map_ws_error(err: WsError) -> Error {
    match err {
        WsError::Http(resp) => {
            let status = resp.status().as_u16();
            let body = resp.body().clone().unwrap_or_default();
            let (code, message) = crate::transport::http::parse_error_body(&body);
            let message = if message.is_empty() {
                format!("relay WebSocket handshake returned HTTP {status}")
            } else {
                message
            };
            if status == 401 || status == 403 {
                Error::Unauthorized(message)
            } else {
                Error::Relay {
                    status,
                    code,
                    message,
                }
            }
        }
        WsError::Url(e) => Error::Config(format!("WebSocket URL error: {e}")),
        WsError::Io(e) => Error::Io(format!("WebSocket I/O: {e}")),
        WsError::Tls(e) => Error::Http(format!("WebSocket TLS error: {e}")),
        WsError::ConnectionClosed | WsError::AlreadyClosed => {
            Error::WebSocket("connection closed".into())
        }
        WsError::Capacity(e) => Error::Protocol(format!("WebSocket capacity limit: {e}")),
        other => Error::WebSocket(other.to_string()),
    }
}

fn add_header(req: &mut Request<()>, name: &str, value: &str) -> Result<()> {
    let name = HeaderName::from_bytes(name.as_bytes())
        .map_err(|_| Error::Protocol("invalid header name from relay".into()))?;
    let value = HeaderValue::from_str(value)
        .map_err(|_| Error::Protocol("invalid header value from relay".into()))?;
    req.headers_mut().append(name, value);
    Ok(())
}

/// Open an authenticated relay WebSocket (`/v1/connect` or `/v1/stream`).
/// TLS uses the supplied rustls configuration with standard verification.
pub async fn connect_relay_ws(
    tls: &Arc<ClientConfig>,
    url: &str,
    bearer: &str,
    timeout: Duration,
    max_message: usize,
) -> Result<RelaySocket> {
    let uri: Uri = url
        .parse()
        .map_err(|e| Error::Config(format!("invalid relay WebSocket URL: {e}")))?;
    let mut request = uri.into_client_request().map_err(map_ws_error)?;
    add_header(&mut request, "Authorization", &format!("Bearer {bearer}"))?;
    add_header(&mut request, PROTOCOL_HEADER, &PROTOCOL_VERSION.to_string())?;
    add_header(
        &mut request,
        "User-Agent",
        &format!("aethlon-connect/{}", env!("CARGO_PKG_VERSION")),
    )?;

    let config = ws_config(max_message);
    let connect = connect_async_tls_with_config(
        request,
        Some(config),
        true,
        Some(Connector::Rustls(tls.clone())),
    );
    match tokio::time::timeout(timeout, connect).await {
        Ok(Ok((ws, _response))) => Ok(ws),
        Ok(Err(err)) => Err(map_ws_error(err)),
        Err(_) => Err(Error::Timeout(format!("WebSocket connection to {url}"))),
    }
}

const HOP_HEADERS: &[&str] = &[
    "host",
    "connection",
    "upgrade",
    "sec-websocket-key",
    "sec-websocket-version",
    "sec-websocket-extensions",
    "sec-websocket-accept",
    "content-length",
    "transfer-encoding",
    "proxy-connection",
    "proxy-authorization",
    "proxy-authenticate",
    "keep-alive",
    "te",
    "trailer",
];

/// Filter incoming headers for a local WebSocket handshake and append the
/// local-only injected headers. Any incoming header whose lowercase name
/// matches an injected header is stripped first (case-insensitively).
pub fn prepare_local_ws_headers(
    headers: &[(String, String)],
    injected: &[(String, String)],
) -> Vec<(String, String)> {
    let injected_names: Vec<String> = injected
        .iter()
        .map(|(name, _)| name.to_ascii_lowercase())
        .collect();
    let mut out = Vec::with_capacity(headers.len() + injected.len());
    for (name, value) in headers {
        let lower = name.to_ascii_lowercase();
        if HOP_HEADERS.contains(&lower.as_str()) || injected_names.iter().any(|n| n == &lower) {
            continue;
        }
        out.push((name.clone(), value.clone()));
    }
    out.extend(injected.iter().cloned());
    out
}

/// Open a WebSocket to an explicitly registered loopback destination. The path
/// and query come from the relay's request metadata; the destination is always
/// `127.0.0.1:<registered local port>`.
pub async fn connect_local_ws(
    local_port: u16,
    path_and_query: &str,
    headers: &[(String, String)],
    timeout: Duration,
    max_message: usize,
) -> Result<(LocalSocket, WsHandshakeResponse)> {
    connect_local_ws_with_headers(
        local_port,
        path_and_query,
        headers,
        &[],
        timeout,
        max_message,
    )
    .await
}

/// Like [`connect_local_ws`], but strips any incoming header matching an
/// injected header name (case-insensitive) and appends the injected headers to
/// the local handshake request.
pub async fn connect_local_ws_with_headers(
    local_port: u16,
    path_and_query: &str,
    headers: &[(String, String)],
    injected: &[(String, String)],
    timeout: Duration,
    max_message: usize,
) -> Result<(LocalSocket, WsHandshakeResponse)> {
    if !path_and_query.starts_with('/') {
        return Err(Error::Protocol("local WebSocket path is invalid".into()));
    }
    let uri: Uri = format!("ws://127.0.0.1:{local_port}{path_and_query}")
        .parse()
        .map_err(|e| Error::Protocol(format!("invalid local WebSocket URI: {e}")))?;
    let mut request = uri.into_client_request().map_err(map_ws_error)?;
    request.headers_mut().insert(
        HeaderName::from_static("host"),
        HeaderValue::from_str(&format!("127.0.0.1:{local_port}"))
            .map_err(|_| Error::Protocol("invalid local host header".into()))?,
    );
    for (name, value) in prepare_local_ws_headers(headers, injected) {
        add_header(&mut request, &name, &value)?;
    }

    let tcp =
        match tokio::time::timeout(timeout, TcpStream::connect(("127.0.0.1", local_port))).await {
            Ok(Ok(s)) => s,
            Ok(Err(e)) => return Err(Error::Io(format!("connect to 127.0.0.1:{local_port}: {e}"))),
            Err(_) => return Err(Error::Timeout(format!("connect to 127.0.0.1:{local_port}"))),
        };
    let _ = tcp.set_nodelay(true);
    let config = ws_config(max_message);
    match tokio::time::timeout(
        timeout,
        client_async_with_config(request, tcp, Some(config)),
    )
    .await
    {
        Ok(Ok(pair)) => Ok(pair),
        Ok(Err(err)) => Err(map_ws_error(err)),
        Err(_) => Err(Error::Timeout(format!(
            "local WebSocket handshake with 127.0.0.1:{local_port}"
        ))),
    }
}

/// Probe a relay WebSocket endpoint for the doctor command.
pub async fn probe_relay_ws(
    tls: &Arc<ClientConfig>,
    url: &str,
    bearer: &str,
    timeout: Duration,
) -> Result<()> {
    use futures_util::StreamExt;
    let mut ws = connect_relay_ws(tls, url, bearer, timeout, 64 * 1024).await?;
    let message = tokio::time::timeout(timeout, ws.next())
        .await
        .map_err(|_| Error::Timeout("waiting for relay hello".into()))?;
    match message {
        Some(Ok(tokio_tungstenite::tungstenite::Message::Text(text))) => {
            #[derive(serde::Deserialize)]
            struct TypeOnly {
                #[serde(rename = "type")]
                kind: String,
            }
            let parsed: TypeOnly = serde_json::from_str(&text)
                .map_err(|_| Error::Protocol("relay probe sent malformed hello".into()))?;
            if parsed.kind != "hello" {
                return Err(Error::Protocol("relay probe did not receive hello".into()));
            }
            Ok(())
        }
        Some(Ok(_)) => Err(Error::Protocol(
            "relay probe received a non-text message".into(),
        )),
        Some(Err(e)) => Err(map_ws_error(e)),
        None => Err(Error::WebSocket("relay closed before hello".into())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_ws_headers_strip_matching_and_inject() {
        let incoming = vec![
            ("X-Aethlon-Gateway".to_string(), "spoofed".to_string()),
            ("x-aethlon-gateway".to_string(), "spoofed2".to_string()),
            ("Sec-WebSocket-Protocol".to_string(), "chat".to_string()),
            ("Upgrade".to_string(), "websocket".to_string()),
            ("Authorization".to_string(), "Bearer client".to_string()),
        ];
        let injected = vec![
            ("X-Aethlon-Gateway".to_string(), "local-secret".to_string()),
            ("authorization".to_string(), "Bearer injected".to_string()),
        ];
        let out = prepare_local_ws_headers(&incoming, &injected);
        let gateways: Vec<&str> = out
            .iter()
            .filter(|(n, _)| n.eq_ignore_ascii_case("x-aethlon-gateway"))
            .map(|(_, v)| v.as_str())
            .collect();
        assert_eq!(gateways, vec!["local-secret"]);
        let auths: Vec<&str> = out
            .iter()
            .filter(|(n, _)| n.eq_ignore_ascii_case("authorization"))
            .map(|(_, v)| v.as_str())
            .collect();
        assert_eq!(auths, vec!["Bearer injected"]);
        assert!(
            out.iter()
                .any(|(n, v)| n == "Sec-WebSocket-Protocol" && v == "chat")
        );
        assert!(!out.iter().any(|(n, _)| n.eq_ignore_ascii_case("upgrade")));
    }

    #[test]
    fn local_ws_headers_without_injection_preserve_behavior() {
        let incoming = vec![
            ("Authorization".to_string(), "Bearer client".to_string()),
            ("Host".to_string(), "evil".to_string()),
        ];
        let out = prepare_local_ws_headers(&incoming, &[]);
        assert_eq!(
            out,
            vec![("Authorization".to_string(), "Bearer client".to_string())]
        );
    }
}
