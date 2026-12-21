//! Minimal async HTTP/1.1 client used for enrollment, relay REST calls and the
//! local IPC client. It supports plain HTTP (loopback) and HTTPS via rustls.

use std::sync::Arc;
use std::time::Duration;

use bytes::{Bytes, BytesMut};
use http_body_util::{BodyExt, Full};
use hyper::client::conn::http1;
use hyper::{Method, Request};
use hyper_util::rt::TokioIo;
use rustls::ClientConfig;
use rustls::pki_types::ServerName;
use serde::de::DeserializeOwned;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use url::Url;

use crate::error::{Error, Result};

pub trait IoStream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> IoStream for T {}

#[derive(Debug, Clone)]
pub struct HttpResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Bytes,
}

impl HttpResponse {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    pub fn json<T: DeserializeOwned>(&self) -> Result<T> {
        serde_json::from_slice(&self.body)
            .map_err(|e| Error::Protocol(format!("invalid JSON from relay: {e}")))
    }

    /// Convert a non-2xx response into a structured relay error.
    pub fn into_result(self) -> Result<HttpResponse> {
        if (200..300).contains(&self.status) {
            return Ok(self);
        }
        let (code, message) = parse_error_body(&self.body);
        let message = if message.is_empty() {
            format!("HTTP {}", self.status)
        } else {
            message
        };
        if self.status == 401 || self.status == 403 {
            return Err(Error::Unauthorized(message));
        }
        Err(Error::Relay {
            status: self.status,
            code,
            message,
        })
    }
}

pub fn parse_error_body(body: &[u8]) -> (String, String) {
    #[derive(serde::Deserialize)]
    struct Envelope {
        error: Detail,
    }
    #[derive(serde::Deserialize)]
    struct Detail {
        #[serde(default)]
        code: String,
        #[serde(default)]
        message: String,
    }
    match serde_json::from_slice::<Envelope>(body) {
        Ok(env) => (env.error.code, env.error.message),
        Err(_) => (String::new(), String::new()),
    }
}

/// Connect a TCP (and, for https, TLS) stream with a bounded timeout.
pub async fn connect_stream(
    tls: &Arc<ClientConfig>,
    url: &Url,
    timeout: Duration,
) -> Result<Box<dyn IoStream>> {
    let host = url
        .host_str()
        .ok_or_else(|| Error::Config("URL has no host".into()))?
        .to_string();
    let default_port = if url.scheme() == "https" { 443 } else { 80 };
    let port = url.port().unwrap_or(default_port);
    let connect = async {
        let tcp = TcpStream::connect((host.as_str(), port))
            .await
            .map_err(|e| Error::Io(format!("connect {host}:{port}: {e}")))?;
        let _ = tcp.set_nodelay(true);
        match url.scheme() {
            "https" => {
                let server_name = ServerName::try_from(host.clone())
                    .map_err(|_| Error::Config(format!("invalid TLS server name {host:?}")))?;
                let connector = TlsConnector::from(tls.clone());
                let stream = connector
                    .connect(server_name, tcp)
                    .await
                    .map_err(|e| Error::Http(format!("TLS handshake with {host} failed: {e}")))?;
                Ok(Box::new(stream) as Box<dyn IoStream>)
            }
            "http" => Ok(Box::new(tcp) as Box<dyn IoStream>),
            other => Err(Error::Config(format!("unsupported URL scheme {other}"))),
        }
    };
    match tokio::time::timeout(timeout, connect).await {
        Ok(result) => result,
        Err(_) => Err(Error::Timeout(format!("connecting to {host}:{port}"))),
    }
}

/// Send one HTTP request and read a bounded response body.
///
/// `headers` are added in order. Host, Content-Length and Connection are
/// managed by this function. The whole operation is bounded by `timeout`.
#[allow(clippy::too_many_arguments)]
pub async fn request(
    tls: &Arc<ClientConfig>,
    method: &str,
    url: &str,
    headers: &[(String, String)],
    body: Option<Bytes>,
    timeout: Duration,
    max_response_bytes: usize,
) -> Result<HttpResponse> {
    let parsed = Url::parse(url)?;
    if parsed.scheme() != "http" && parsed.scheme() != "https" {
        return Err(Error::Config("URL must use http or https".into()));
    }
    let authority = parsed[url::Position::BeforeHost..url::Position::AfterPort].to_string();
    let mut path = parsed.path().to_string();
    if path.is_empty() {
        path.push('/');
    }
    if let Some(q) = parsed.query() {
        path.push('?');
        path.push_str(q);
    }
    let method = Method::from_bytes(method.as_bytes())
        .map_err(|_| Error::Config(format!("invalid HTTP method {method:?}")))?;
    let mut builder = Request::builder()
        .method(method)
        .uri(path)
        .header("Host", authority.as_str())
        .header(
            "User-Agent",
            format!("aethlon-connect/{}", env!("CARGO_PKG_VERSION")),
        )
        .header("Accept", "application/json");
    for (name, value) in headers {
        if name.eq_ignore_ascii_case("host")
            || name.eq_ignore_ascii_case("content-length")
            || name.eq_ignore_ascii_case("connection")
        {
            continue;
        }
        builder = builder.header(name.as_str(), value.as_str());
    }
    let request = builder
        .body(Full::new(body.unwrap_or_default()))
        .map_err(|e| Error::Http(format!("build request: {e}")))?;

    let work = async {
        let stream = connect_stream(tls, &parsed, timeout).await?;
        let (mut sender, connection) = http1::handshake(TokioIo::new(stream))
            .await
            .map_err(|e| Error::Http(format!("HTTP handshake: {e}")))?;
        let conn_task = tokio::spawn(async move {
            let _ = connection.await;
        });
        let response = match sender.send_request(request).await {
            Ok(r) => r,
            Err(e) => {
                conn_task.abort();
                return Err(Error::Http(format!("send request: {e}")));
            }
        };
        let status = response.status().as_u16();
        let mut resp_headers = Vec::with_capacity(response.headers().len());
        for (name, value) in response.headers() {
            if let Ok(v) = value.to_str() {
                resp_headers.push((name.as_str().to_string(), v.to_string()));
            }
        }
        let mut incoming = response.into_body();
        let mut buf = BytesMut::new();
        loop {
            match incoming.frame().await {
                None => break,
                Some(Err(e)) => {
                    conn_task.abort();
                    return Err(Error::Http(format!("read response body: {e}")));
                }
                Some(Ok(frame)) => {
                    if let Ok(data) = frame.into_data() {
                        if buf.len().saturating_add(data.len()) > max_response_bytes {
                            conn_task.abort();
                            return Err(Error::Protocol(
                                "relay response exceeded the configured size limit".into(),
                            ));
                        }
                        buf.extend_from_slice(&data);
                    }
                }
            }
        }
        conn_task.abort();
        Ok(HttpResponse {
            status,
            headers: resp_headers,
            body: buf.freeze(),
        })
    };
    match tokio::time::timeout(timeout, work).await {
        Ok(result) => result,
        Err(_) => Err(Error::Timeout(format!("HTTP request to {authority}"))),
    }
}

/// Convenience wrapper for a JSON request with a body.
pub async fn request_json(
    tls: &Arc<ClientConfig>,
    method: &str,
    url: &str,
    bearer: Option<&str>,
    json_body: Option<&serde_json::Value>,
    timeout: Duration,
) -> Result<HttpResponse> {
    let mut headers = Vec::new();
    if let Some(token) = bearer {
        headers.push(("Authorization".to_string(), format!("Bearer {token}")));
    }
    let body = if let Some(value) = json_body {
        headers.push(("Content-Type".to_string(), "application/json".to_string()));
        Some(Bytes::from(serde_json::to_vec(value)?))
    } else {
        None
    };
    request(tls, method, url, &headers, body, timeout, 2 << 20)
        .await?
        .into_result()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_relay_error_envelopes() {
        let (code, message) = parse_error_body(
            br#"{"error":{"code":"invalid_port","message":"local_port must be valid"}}"#,
        );
        assert_eq!(code, "invalid_port");
        assert_eq!(message, "local_port must be valid");
        let (code, message) = parse_error_body(b"not json");
        assert!(code.is_empty() && message.is_empty());
    }
}
