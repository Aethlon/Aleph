//! Protected loopback IPC between CLI commands and the connector daemon.
//!
//! Security properties: binds to 127.0.0.1 only, requires a random 256-bit
//! bearer token stored in a 0600 file, validates the Host header against DNS
//! rebinding, rejects browser Origin headers, limits bodies to 64 KiB and
//! handles one request per connection.

use std::convert::Infallible;
use std::time::Duration;

use bytes::Bytes;
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::Incoming;
use hyper::server::conn::http1 as server_http1;
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use serde_json::{Value, json};
use tokio::net::TcpListener;

use crate::config::{DaemonInfo, load_daemon_info};
use crate::connector::Connector;
use crate::error::{Error, Result};
use crate::transport::http::request;
use crate::transport::tls::build_tls_config;

const IPC_BODY_LIMIT: usize = 64 * 1024;
const IPC_RESPONSE_LIMIT: usize = 4 * 1024 * 1024;

/// Call the running daemon over loopback IPC.
pub async fn ipc_call(method: &str, path: &str, body: Option<Value>) -> Result<Value> {
    let info = load_daemon_info()?;
    let tls = build_tls_config()?;
    let url = format!("http://127.0.0.1:{}{}", info.port, path);
    let headers = vec![(
        "Authorization".to_string(),
        format!("Bearer {}", info.token),
    )];
    let payload = match body {
        Some(v) => Some(Bytes::from(serde_json::to_vec(&v)?)),
        None => None,
    };
    let response = match request(
        &tls,
        method,
        &url,
        &headers,
        payload,
        Duration::from_secs(30),
        IPC_RESPONSE_LIMIT,
    )
    .await
    {
        Ok(resp) => resp,
        Err(Error::Io(msg)) if msg.contains("refused") || msg.contains("os error 10061") => {
            return Err(Error::NotRunning);
        }
        Err(err) => return Err(err),
    };
    let value: Value = serde_json::from_slice(&response.body).unwrap_or(Value::Null);
    if (200..300).contains(&response.status) {
        return Ok(value);
    }
    let (code, message) = crate::transport::http::parse_error_body(&response.body);
    let message = if message.is_empty() {
        format!("daemon returned HTTP {}", response.status)
    } else {
        message
    };
    if response.status == 401 {
        return Err(Error::Unauthorized(format!(
            "local IPC authentication failed; restart the connector daemon ({message})"
        )));
    }
    Err(Error::Relay {
        status: response.status,
        code,
        message,
    })
}

/// Returns true when a live daemon answers the authenticated status call.
pub async fn daemon_is_running() -> bool {
    ipc_call("GET", "/ipc/status", None).await.is_ok()
}

pub fn validate_ipc_tunnel_id(id: &str) -> Result<()> {
    if !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        Ok(())
    } else {
        Err(Error::Config("tunnel identifier is invalid".into()))
    }
}

/// Run the loopback IPC HTTP server for the lifetime of the connector daemon.
pub async fn serve_ipc(
    listener: TcpListener,
    info: DaemonInfo,
    connector: Connector,
) -> Result<()> {
    let expected_hosts = [
        format!("127.0.0.1:{}", info.port),
        format!("localhost:{}", info.port),
    ];
    let token = info.token.clone();
    let mut connections = tokio::task::JoinSet::new();
    loop {
        tokio::select! {
            _ = connector.wait_shutdown() => break,
            accepted = listener.accept() => {
                let (stream, peer) = match accepted {
                    Ok(pair) => pair,
                    Err(err) => {
                        tracing::warn!(error = %err, "IPC accept failed");
                        continue;
                    }
                };
                if !peer.ip().is_loopback() {
                    continue;
                }
                let token = token.clone();
                let hosts = expected_hosts.clone();
                let connector = connector.clone();
                connections.spawn(async move {
                    let service = service_fn(move |req: Request<Incoming>| {
                        let token = token.clone();
                        let hosts = hosts.clone();
                        let connector = connector.clone();
                        async move { Ok::<_, Infallible>(handle_ipc(req, &token, &hosts, &connector).await) }
                    });
                    let io = TokioIo::new(stream);
                    let _ = server_http1::Builder::new()
                        .keep_alive(false)
                        .serve_connection(io, service)
                        .await;
                });
            }
        }
        // Reap finished connection tasks without blocking the accept loop.
        while connections.try_join_next().is_some() {}
    }
    drop(listener);
    // Let the shutdown response flush before the daemon exits.
    let _ = tokio::time::timeout(Duration::from_secs(2), async {
        while connections.join_next().await.is_some() {}
    })
    .await;
    connections.abort_all();
    Ok(())
}

fn secure_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn json_response(status: StatusCode, value: &Value) -> Response<Full<Bytes>> {
    let body = serde_json::to_vec(value).unwrap_or_else(|_| b"{}".to_vec());
    Response::builder()
        .status(status)
        .header("Content-Type", "application/json; charset=utf-8")
        .header("Cache-Control", "no-store")
        .header("X-Content-Type-Options", "nosniff")
        .body(Full::new(Bytes::from(body)))
        .unwrap_or_else(|_| Response::new(Full::new(Bytes::from_static(b"{}"))))
}

fn ipc_error(err: &Error) -> Response<Full<Bytes>> {
    let (status, code) = match err {
        Error::Unauthorized(_) => (StatusCode::UNAUTHORIZED, "unauthorized"),
        Error::Config(_) => (StatusCode::BAD_REQUEST, "invalid_request"),
        Error::Relay { status, .. } => {
            let s = StatusCode::from_u16(*status).unwrap_or(StatusCode::BAD_GATEWAY);
            if s.is_client_error() {
                (s, "relay_error")
            } else {
                (StatusCode::BAD_GATEWAY, "relay_error")
            }
        }
        Error::Timeout(_) => (StatusCode::GATEWAY_TIMEOUT, "timeout"),
        Error::Protocol(_) => (StatusCode::BAD_GATEWAY, "relay_error"),
        _ => (StatusCode::INTERNAL_SERVER_ERROR, "internal_error"),
    };
    json_response(
        status,
        &json!({"error": {"code": code, "message": err.to_string()}}),
    )
}

fn unauthorized() -> Response<Full<Bytes>> {
    json_response(
        StatusCode::UNAUTHORIZED,
        &json!({"error": {"code": "unauthorized", "message": "local IPC authentication required"}}),
    )
}

async fn handle_ipc(
    req: Request<Incoming>,
    expected_token: &str,
    expected_hosts: &[String],
    connector: &Connector,
) -> Response<Full<Bytes>> {
    // Reject browser-originated requests (CSRF / DNS rebinding).
    if req.headers().contains_key("origin") || req.headers().contains_key("referer") {
        return unauthorized();
    }
    let host_ok = req
        .headers()
        .get("host")
        .and_then(|v| v.to_str().ok())
        .map(|h| expected_hosts.iter().any(|e| e.eq_ignore_ascii_case(h)))
        .unwrap_or(false);
    if !host_ok {
        return unauthorized();
    }
    let auth_ok = req
        .headers()
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(|t| secure_eq(t.as_bytes(), expected_token.as_bytes()))
        .unwrap_or(false);
    if !auth_ok {
        return unauthorized();
    }

    let method = req.method().clone();
    let path = req.uri().path().to_string();
    let body_bytes = match Limited::new(req.into_body(), IPC_BODY_LIMIT)
        .collect()
        .await
    {
        Ok(collected) => collected.to_bytes(),
        Err(_) => {
            return json_response(
                StatusCode::PAYLOAD_TOO_LARGE,
                &json!({"error": {"code": "request_too_large", "message": "IPC request body is too large"}}),
            );
        }
    };

    match (method.clone(), path.as_str()) {
        (Method::GET, "/ipc/status") => json_response(StatusCode::OK, &json!(connector.status())),
        (Method::GET, "/ipc/tunnels") => json_response(
            StatusCode::OK,
            &json!({"tunnels": connector.list_tunnels()}),
        ),
        (Method::POST, "/ipc/refresh") => match connector.refresh_tunnels().await {
            Ok(tunnels) => json_response(StatusCode::OK, &json!({"tunnels": tunnels})),
            Err(err) => ipc_error(&err),
        },
        (Method::POST, "/ipc/expose") => {
            #[derive(serde::Deserialize)]
            struct ExposeBody {
                local_port: u16,
                #[serde(default)]
                name: Option<String>,
            }
            let parsed: ExposeBody = match serde_json::from_slice(&body_bytes) {
                Ok(v) => v,
                Err(_) => {
                    return json_response(
                        StatusCode::BAD_REQUEST,
                        &json!({"error": {"code": "invalid_request", "message": "body must be JSON with local_port"}}),
                    );
                }
            };
            match connector.expose(parsed.local_port, parsed.name).await {
                Ok(tunnel) => json_response(StatusCode::OK, &json!(tunnel)),
                Err(err) => ipc_error(&err),
            }
        }
        (Method::POST, "/ipc/shutdown") => {
            connector.shutdown();
            json_response(StatusCode::OK, &json!({"stopping": true}))
        }
        _ => {
            if let Some(rest) = path.strip_prefix("/ipc/tunnels/") {
                if let Some(id) = rest.strip_suffix("/close") {
                    if method == Method::POST {
                        if validate_ipc_tunnel_id(id).is_err() {
                            return ipc_error(&Error::Config(
                                "tunnel identifier is invalid".into(),
                            ));
                        }
                        return match connector.close_tunnel(id).await {
                            Ok(tunnel) => json_response(StatusCode::OK, &json!(tunnel)),
                            Err(err) => ipc_error(&err),
                        };
                    }
                } else if !rest.contains('/') && method == Method::GET {
                    if validate_ipc_tunnel_id(rest).is_err() {
                        return ipc_error(&Error::Config("tunnel identifier is invalid".into()));
                    }
                    return match connector.tunnel(rest) {
                        Some(tunnel) => json_response(StatusCode::OK, &json!(tunnel)),
                        None => json_response(
                            StatusCode::NOT_FOUND,
                            &json!({"error": {"code": "tunnel_not_found", "message": "tunnel not found"}}),
                        ),
                    };
                }
            }
            json_response(
                StatusCode::NOT_FOUND,
                &json!({"error": {"code": "not_found", "message": "unknown IPC endpoint"}}),
            )
        }
    }
}
