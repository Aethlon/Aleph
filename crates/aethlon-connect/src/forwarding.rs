//! Local forwarding: bridges relay data WebSockets to explicitly registered
//! loopback services over HTTP/1.1 or WebSocket.

use std::pin::Pin;
use std::task::{Context as TaskContext, Poll};
use std::time::Duration;

use bytes::Bytes;
use futures_util::stream::SplitSink;
use futures_util::{SinkExt, StreamExt};
use http_body_util::BodyExt;
use hyper::body::{Body, Frame};
use hyper::client::conn::http1;
use hyper::http::{HeaderMap, Method, Request, Uri};
use hyper_util::rt::TokioIo;
use tokio::sync::mpsc;
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::protocol::frame::Utf8Bytes;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::protocol::{CloseFrame, Message};
use tokio_util::sync::CancellationToken;

use crate::connector::Connector;
use crate::error::{Error, Result};
use crate::protocol::{
    ClientControl, HeaderPair, KIND_DATA, KIND_END, KIND_WS_BINARY, KIND_WS_CLOSE, KIND_WS_TEXT,
    MessageType, OpenMessage, StreamMessage, data_frame, end_frame, parse_ws_close, ws_close_frame,
    ws_frame,
};
use crate::transport::ws::{RelaySocket, connect_local_ws_with_headers, connect_relay_ws};

type BoxError = Box<dyn std::error::Error + Send + Sync>;
type RelaySink = SplitSink<RelaySocket, Message>;

const WRITE_TIMEOUT: Duration = Duration::from_secs(30);
const LOCAL_HTTP_CHUNK: usize = 64 * 1024;

/// One request received from the relay control channel.
pub struct RequestContext {
    pub request_id: String,
    pub tunnel_id: String,
    pub ticket: String,
    pub mode: crate::protocol::StreamMode,
    pub method: String,
    pub path: String,
    pub scheme: String,
    pub remote_addr: String,
    pub headers: Vec<HeaderPair>,
    pub local_port: u16,
}

pub async fn handle_request(
    connector: Connector,
    ctx: RequestContext,
    ctrl: mpsc::Sender<ClientControl>,
    cancel: CancellationToken,
) -> Result<()> {
    match ctx.mode {
        crate::protocol::StreamMode::Http => forward_http(connector, ctx, ctrl, cancel).await,
        crate::protocol::StreamMode::Ws => forward_ws(connector, ctx, ctrl, cancel).await,
    }
}

/// Hyper request body backed by a bounded channel fed by data WebSocket frames.
struct ChannelBody {
    rx: mpsc::Receiver<std::result::Result<Frame<Bytes>, BoxError>>,
}

impl Body for ChannelBody {
    type Data = Bytes;
    type Error = BoxError;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
    ) -> Poll<Option<std::result::Result<Frame<Self::Data>, Self::Error>>> {
        self.rx.poll_recv(cx)
    }
}

async fn send_text(sink: &mut RelaySink, message: &StreamMessage) -> bool {
    let text = match serde_json::to_string(message) {
        Ok(t) => t,
        Err(_) => return false,
    };
    matches!(
        timeout(WRITE_TIMEOUT, sink.send(Message::text(text))).await,
        Ok(Ok(()))
    )
}

async fn send_binary(sink: &mut RelaySink, frame: Vec<u8>) -> bool {
    matches!(
        timeout(WRITE_TIMEOUT, sink.send(Message::binary(frame))).await,
        Ok(Ok(()))
    )
}

async fn reject_request(
    ctrl: &mpsc::Sender<ClientControl>,
    request_id: String,
    status: u16,
    code: &str,
    message: &str,
) {
    let _ = ctrl
        .send(ClientControl::RequestRejected {
            request_id,
            status,
            code: code.to_string(),
            message: message.to_string(),
        })
        .await;
}

fn is_hop_header(name: &str) -> bool {
    matches!(
        name,
        "connection"
            | "proxy-connection"
            | "keep-alive"
            | "proxy-authenticate"
            | "proxy-authorization"
            | "te"
            | "trailer"
            | "transfer-encoding"
            | "upgrade"
    )
}

fn connection_tokens(headers: &HeaderMap) -> Vec<String> {
    let mut out = Vec::new();
    for value in headers.get_all("connection") {
        if let Ok(text) = value.to_str() {
            for token in text.split(',') {
                let token = token.trim().to_ascii_lowercase();
                if !token.is_empty() {
                    out.push(token);
                }
            }
        }
    }
    out
}

/// Defense in depth: strip the relay's reserved session cookie even though the
/// relay already removed it.
fn strip_relay_cookie(value: &str) -> String {
    value
        .split(';')
        .filter_map(|part| {
            let trimmed = part.trim();
            let name = trimmed.split('=').next().unwrap_or("").trim();
            if name.eq_ignore_ascii_case("aethlon_session") || trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        })
        .collect::<Vec<_>>()
        .join("; ")
}

fn build_local_http_request(
    ctx: &RequestContext,
    injected: &[HeaderPair],
) -> Result<Request<ChannelBody>> {
    if !ctx.path.starts_with('/') {
        return Err(Error::Protocol(
            "local request path must start with '/'".into(),
        ));
    }
    let method = Method::from_bytes(ctx.method.as_bytes())
        .map_err(|_| Error::Protocol("invalid HTTP method from relay".into()))?;
    let uri: Uri = ctx
        .path
        .parse()
        .map_err(|_| Error::Protocol("invalid request target from relay".into()))?;
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header("Host", format!("127.0.0.1:{}", ctx.local_port));
    let conn_tokens = ctx
        .headers
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case("connection"))
        .flat_map(|(_, v)| v.split(',').map(|t| t.trim().to_ascii_lowercase()))
        .collect::<Vec<_>>();
    let injected_names: Vec<String> = injected
        .iter()
        .map(|(name, _)| name.to_ascii_lowercase())
        .collect();
    for (name, value) in &ctx.headers {
        let lower = name.to_ascii_lowercase();
        if is_hop_header(&lower)
            || conn_tokens.iter().any(|t| t == &lower)
            || injected_names.iter().any(|n| n == &lower)
            || matches!(
                lower.as_str(),
                "host" | "content-length" | "expect" | "transfer-encoding" | "upgrade"
            )
        {
            continue;
        }
        let value = if lower == "cookie" {
            let stripped = strip_relay_cookie(value);
            if stripped.is_empty() {
                continue;
            }
            stripped
        } else {
            value.clone()
        };
        builder = builder.header(name.as_str(), value.as_str());
    }
    for (name, value) in injected {
        builder = builder.header(name.as_str(), value.as_str());
    }
    // Placeholder body; replaced by the channel body by the caller.
    builder
        .body(ChannelBody {
            rx: mpsc::channel(1).1,
        })
        .map_err(|_| Error::Protocol("could not build local HTTP request".into()))
}

fn sanitize_response_headers(headers: &HeaderMap) -> Vec<HeaderPair> {
    let tokens = connection_tokens(headers);
    let mut out = Vec::with_capacity(headers.len());
    for (name, value) in headers {
        let lower = name.as_str().to_ascii_lowercase();
        if is_hop_header(&lower) || tokens.iter().any(|t| t == &lower) || lower == "content-length"
        {
            continue;
        }
        if lower == "set-cookie" {
            let text = value.to_str().unwrap_or("");
            let cookie_name = text.split('=').next().unwrap_or("").trim();
            if cookie_name.eq_ignore_ascii_case("aethlon_session") {
                continue;
            }
        }
        if let Ok(text) = value.to_str() {
            out.push((name.as_str().to_string(), text.to_string()));
        }
    }
    out
}

async fn forward_http(
    connector: Connector,
    ctx: RequestContext,
    _ctrl: mpsc::Sender<ClientControl>,
    cancel: CancellationToken,
) -> Result<()> {
    let config = connector.config().clone();
    let data_url = config.ws_url("/v1/stream")?;
    let data_ws = connect_relay_ws(
        connector.tls(),
        &data_url,
        &ctx.ticket,
        config.connect_timeout,
        config.max_message_size,
    )
    .await?;
    let (mut sink, mut stream) = data_ws.split();

    // Reader: relay Open message, request body frames, cancellation.
    let (body_tx, body_rx) = mpsc::channel::<std::result::Result<Frame<Bytes>, BoxError>>(8);
    let reader_cancel = cancel.clone();
    let expected_request = ctx.request_id.clone();
    let mut reader = tokio::spawn(async move {
        let mut body_tx = Some(body_tx);
        loop {
            let message = tokio::select! {
                _ = reader_cancel.cancelled() => break,
                msg = stream.next() => msg,
            };
            match message {
                None => {
                    reader_cancel.cancel();
                    break;
                }
                Some(Err(_)) => {
                    reader_cancel.cancel();
                    break;
                }
                Some(Ok(Message::Text(text))) => {
                    if let Ok(meta) = serde_json::from_str::<MessageType>(&text) {
                        match meta.kind.as_str() {
                            "open" => {
                                if let Ok(open) = serde_json::from_str::<OpenMessage>(&text) {
                                    if open.kind != "open"
                                        || open.request_id != expected_request
                                        || open.mode != "http"
                                    {
                                        reader_cancel.cancel();
                                        break;
                                    }
                                }
                            }
                            "cancel" => {
                                reader_cancel.cancel();
                                break;
                            }
                            _ => {}
                        }
                    }
                }
                Some(Ok(Message::Binary(data))) => {
                    let Some(kind) = data.first().copied() else {
                        reader_cancel.cancel();
                        break;
                    };
                    match kind {
                        KIND_DATA => {
                            let payload = Bytes::copy_from_slice(&data[1..]);
                            if let Some(tx) = &body_tx {
                                if tx.send(Ok(Frame::data(payload))).await.is_err() {
                                    // Local service stopped reading the body.
                                    body_tx = None;
                                }
                            }
                        }
                        KIND_END => {
                            body_tx = None;
                        }
                        _ => {
                            reader_cancel.cancel();
                            break;
                        }
                    }
                }
                Some(Ok(Message::Close(_))) => {
                    reader_cancel.cancel();
                    break;
                }
                Some(Ok(Message::Ping(_))) | Some(Ok(Message::Pong(_))) => {}
                Some(Ok(Message::Frame(_))) => {}
            }
        }
    });

    // Connect to the explicitly registered loopback destination.
    let tcp = match timeout(
        config.local_connect_timeout,
        tokio::net::TcpStream::connect(("127.0.0.1", ctx.local_port)),
    )
    .await
    {
        Ok(Ok(tcp)) => tcp,
        Ok(Err(err)) => {
            tracing::debug!(request_id = %ctx.request_id, port = ctx.local_port, error = %err, "local HTTP connect failed");
            finish_http_with_error(
                &mut sink,
                &mut reader,
                &cancel,
                502,
                "upstream_unreachable",
                "The local service is not reachable.",
            )
            .await;
            return Ok(());
        }
        Err(_) => {
            finish_http_with_error(
                &mut sink,
                &mut reader,
                &cancel,
                504,
                "upstream_timeout",
                "The local service did not accept the connection in time.",
            )
            .await;
            return Ok(());
        }
    };
    let _ = tcp.set_nodelay(true);

    let injected = connector.injected_headers_for_port(ctx.local_port);
    let mut request = build_local_http_request(&ctx, &injected)?;
    *request.body_mut() = ChannelBody { rx: body_rx };
    let (mut sender, connection) = match http1::handshake(TokioIo::new(tcp)).await {
        Ok(pair) => pair,
        Err(err) => {
            tracing::debug!(request_id = %ctx.request_id, error = %err, "local HTTP handshake failed");
            finish_http_with_error(
                &mut sink,
                &mut reader,
                &cancel,
                502,
                "upstream_error",
                "The local service did not speak valid HTTP.",
            )
            .await;
            return Ok(());
        }
    };
    let conn_cancel = cancel.clone();
    let conn_task = tokio::spawn(async move {
        tokio::select! {
            _ = conn_cancel.cancelled() => {}
            _ = connection => {}
        }
    });

    let response = tokio::select! {
        _ = cancel.cancelled() => {
            conn_task.abort();
            let _ = timeout(Duration::from_millis(500), sink.close()).await;
            reader.abort();
            return Ok(());
        }
        response = sender.send_request(request) => response,
    };
    let response = match response {
        Ok(resp) => resp,
        Err(err) => {
            conn_task.abort();
            tracing::debug!(request_id = %ctx.request_id, error = %err, "local HTTP request failed");
            finish_http_with_error(
                &mut sink,
                &mut reader,
                &cancel,
                502,
                "upstream_error",
                "The local service did not accept the request.",
            )
            .await;
            return Ok(());
        }
    };

    let status = response.status().as_u16();
    let headers = sanitize_response_headers(response.headers());
    if !send_text(&mut sink, &StreamMessage::Response { status, headers }).await {
        conn_task.abort();
        cancel.cancel();
        let _ = timeout(Duration::from_millis(500), reader).await;
        return Ok(());
    }

    let mut body = response.into_body();
    let mut completed = false;
    loop {
        let frame = tokio::select! {
            _ = cancel.cancelled() => break,
            frame = body.frame() => frame,
        };
        match frame {
            None => {
                if send_binary(&mut sink, end_frame()).await {
                    completed = true;
                }
                break;
            }
            Some(Ok(frame)) => {
                if let Ok(data) = frame.into_data() {
                    for chunk in data.chunks(LOCAL_HTTP_CHUNK) {
                        if !send_binary(&mut sink, data_frame(chunk)).await {
                            cancel.cancel();
                            break;
                        }
                    }
                    if cancel.is_cancelled() {
                        break;
                    }
                }
                // Trailers are intentionally not forwarded; the relay framing
                // protocol has no trailer representation.
            }
            Some(Err(err)) => {
                tracing::debug!(request_id = %ctx.request_id, error = %err, "local HTTP response body failed");
                cancel.cancel();
                break;
            }
        }
    }
    conn_task.abort();
    let _ = completed;
    let _ = timeout(Duration::from_millis(800), sink.close()).await;
    cancel.cancel();
    if timeout(Duration::from_millis(800), &mut reader)
        .await
        .is_err()
    {
        reader.abort();
    }
    Ok(())
}

async fn finish_http_with_error(
    sink: &mut RelaySink,
    reader: &mut tokio::task::JoinHandle<()>,
    cancel: &CancellationToken,
    status: u16,
    code: &str,
    message: &str,
) {
    let _ = send_text(
        sink,
        &StreamMessage::Error {
            status,
            code: code.to_string(),
            message: message.to_string(),
        },
    )
    .await;
    let _ = timeout(Duration::from_millis(800), sink.close()).await;
    cancel.cancel();
    if timeout(Duration::from_millis(800), &mut *reader)
        .await
        .is_err()
    {
        reader.abort();
    }
}

async fn forward_ws(
    connector: Connector,
    ctx: RequestContext,
    ctrl: mpsc::Sender<ClientControl>,
    cancel: CancellationToken,
) -> Result<()> {
    let config = connector.config().clone();

    // Attempt the local WebSocket handshake first so a refusal can be returned
    // to the browser as a normal HTTP 502 before the relay upgrades it.
    let injected = connector.injected_headers_for_port(ctx.local_port);
    let (local_ws, local_response) = match connect_local_ws_with_headers(
        ctx.local_port,
        &ctx.path,
        &ctx.headers,
        &injected,
        config.local_connect_timeout,
        config.max_message_size,
    )
    .await
    {
        Ok(pair) => pair,
        Err(err) => {
            tracing::debug!(request_id = %ctx.request_id, port = ctx.local_port, error = %err, "local WebSocket handshake failed");
            reject_request(
                &ctrl,
                ctx.request_id,
                502,
                "upstream_unreachable",
                "The local service refused the WebSocket connection.",
            )
            .await;
            return Ok(());
        }
    };
    let mut ready_headers: Vec<HeaderPair> = Vec::new();
    if let Some(protocol) = local_response
        .headers()
        .get("sec-websocket-protocol")
        .and_then(|v| v.to_str().ok())
    {
        ready_headers.push(("Sec-WebSocket-Protocol".to_string(), protocol.to_string()));
    }

    let data_url = config.ws_url("/v1/stream")?;
    let data_ws = match connect_relay_ws(
        connector.tls(),
        &data_url,
        &ctx.ticket,
        config.connect_timeout,
        config.max_message_size,
    )
    .await
    {
        Ok(ws) => ws,
        Err(err) => {
            let mut local_ws = local_ws;
            let _ = timeout(Duration::from_millis(300), local_ws.close(None)).await;
            reject_request(
                &ctrl,
                ctx.request_id,
                502,
                "data_stream_failed",
                "The connector could not open a data stream.",
            )
            .await;
            return Err(err);
        }
    };
    let (mut data_sink, mut data_stream) = data_ws.split();

    // Wait for the relay's Open message before reporting ws_ready.
    let open = tokio::select! {
        _ = cancel.cancelled() => {
            let _ = timeout(Duration::from_millis(300), data_sink.close()).await;
            return Ok(());
        }
        msg = timeout(config.connect_timeout, data_stream.next()) => msg,
    };
    let open_ok = match open {
        Ok(Some(Ok(Message::Text(text)))) => serde_json::from_str::<OpenMessage>(&text)
            .map(|o| o.kind == "open" && o.request_id == ctx.request_id && o.mode == "ws")
            .unwrap_or(false),
        _ => false,
    };
    if !open_ok {
        let _ = timeout(Duration::from_millis(300), data_sink.close()).await;
        return Err(Error::Protocol(
            "relay did not open the WebSocket data stream".into(),
        ));
    }
    if !send_text(
        &mut data_sink,
        &StreamMessage::WsReady {
            status: 101,
            headers: ready_headers,
        },
    )
    .await
    {
        return Err(Error::WebSocket("could not send ws_ready".into()));
    }

    let (mut local_sink, mut local_stream) = local_ws.split();
    let bridge = cancel.child_token();

    // Relay/browser -> local application.
    let b1 = bridge.clone();
    let pump_to_local = async move {
        loop {
            let message = tokio::select! {
                _ = b1.cancelled() => break,
                msg = data_stream.next() => msg,
            };
            match message {
                Some(Ok(Message::Binary(data))) => {
                    let Some(kind) = data.first().copied() else {
                        break;
                    };
                    let payload = &data[1..];
                    let send_result = match kind {
                        KIND_WS_TEXT => match std::str::from_utf8(payload) {
                            Ok(text) => local_sink.send(Message::text(text.to_string())).await,
                            Err(_) => {
                                let _ = local_sink
                                    .send(Message::Close(Some(CloseFrame {
                                        code: CloseCode::Protocol,
                                        reason: Utf8Bytes::from_static("invalid UTF-8 text frame"),
                                    })))
                                    .await;
                                break;
                            }
                        },
                        KIND_WS_BINARY => {
                            local_sink
                                .send(Message::binary(Bytes::copy_from_slice(payload)))
                                .await
                        }
                        KIND_WS_CLOSE => {
                            let (code, reason) = parse_ws_close(payload);
                            let frame = CloseFrame {
                                code: CloseCode::from(code),
                                reason: Utf8Bytes::from(reason),
                            };
                            let _ = local_sink.send(Message::Close(Some(frame))).await;
                            break;
                        }
                        _ => break,
                    };
                    if send_result.is_err() {
                        break;
                    }
                }
                Some(Ok(Message::Ping(payload))) => {
                    if local_sink.send(Message::Ping(payload)).await.is_err() {
                        break;
                    }
                }
                Some(Ok(Message::Pong(payload))) => {
                    if local_sink.send(Message::Pong(payload)).await.is_err() {
                        break;
                    }
                }
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => {
                    let _ = local_sink.send(Message::Close(None)).await;
                    break;
                }
                Some(Ok(Message::Text(_))) | Some(Ok(Message::Frame(_))) => break,
            }
        }
        let _ = timeout(Duration::from_millis(300), local_sink.close()).await;
        b1.cancel();
    };

    // Local application -> relay/browser.
    let b2 = bridge.clone();
    let pump_to_relay = async move {
        loop {
            let message = tokio::select! {
                _ = b2.cancelled() => break,
                msg = local_stream.next() => msg,
            };
            match message {
                Some(Ok(Message::Text(text))) => {
                    if !send_binary(&mut data_sink, ws_frame(KIND_WS_TEXT, text.as_bytes())).await {
                        break;
                    }
                }
                Some(Ok(Message::Binary(data))) => {
                    if !send_binary(&mut data_sink, ws_frame(KIND_WS_BINARY, &data)).await {
                        break;
                    }
                }
                Some(Ok(Message::Ping(payload))) => {
                    if timeout(WRITE_TIMEOUT, data_sink.send(Message::Ping(payload)))
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
                Some(Ok(Message::Pong(payload))) => {
                    if timeout(WRITE_TIMEOUT, data_sink.send(Message::Pong(payload)))
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
                Some(Ok(Message::Close(frame))) => {
                    let (code, reason) = match frame {
                        Some(f) => (u16::from(f.code), f.reason.to_string()),
                        None => (1000, String::new()),
                    };
                    let _ = send_binary(&mut data_sink, ws_close_frame(code, &reason)).await;
                    // Give the relay a moment to deliver the close envelope
                    // before the data socket is torn down.
                    tokio::select! {
                        _ = b2.cancelled() => {}
                        _ = tokio::time::sleep(Duration::from_millis(250)) => {}
                    }
                    break;
                }
                Some(Ok(Message::Frame(_))) => {}
                None | Some(Err(_)) => break,
            }
        }
        let _ = timeout(Duration::from_millis(300), data_sink.close()).await;
        b2.cancel();
    };

    tokio::join!(pump_to_local, pump_to_relay);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::StreamMode;

    fn test_ctx(headers: Vec<HeaderPair>) -> RequestContext {
        RequestContext {
            request_id: "req_1".into(),
            tunnel_id: "tun_test".into(),
            ticket: "ticket".into(),
            mode: StreamMode::Http,
            method: "GET".into(),
            path: "/api/v1/status?x=1".into(),
            scheme: "https".into(),
            remote_addr: "127.0.0.1:1234".into(),
            headers,
            local_port: 4318,
        }
    }

    #[test]
    fn injected_http_headers_replace_client_supplied_ones() {
        let ctx = test_ctx(vec![
            ("X-Aethlon-Gateway".into(), "spoofed".into()),
            ("x-aethlon-gateway".into(), "spoofed2".into()),
            ("Authorization".into(), "Bearer client".into()),
            ("Accept".into(), "text/event-stream".into()),
        ]);
        let injected: Vec<HeaderPair> = vec![
            ("X-Aethlon-Gateway".into(), "local-secret".into()),
            ("authorization".into(), "Bearer injected".into()),
        ];
        let req = build_local_http_request(&ctx, &injected).unwrap();
        let gateways: Vec<&str> = req
            .headers()
            .get_all("x-aethlon-gateway")
            .iter()
            .map(|v| v.to_str().unwrap())
            .collect();
        assert_eq!(gateways, vec!["local-secret"]);
        let auths: Vec<&str> = req
            .headers()
            .get_all("authorization")
            .iter()
            .map(|v| v.to_str().unwrap())
            .collect();
        assert_eq!(auths, vec!["Bearer injected"]);
        assert_eq!(req.headers().get("accept").unwrap(), "text/event-stream");
        assert_eq!(req.headers().get("host").unwrap(), "127.0.0.1:4318");
    }

    #[test]
    fn http_forwarding_preserves_sanitization_without_injection() {
        let ctx = test_ctx(vec![
            ("Cookie".into(), "a=1; aethlon_session=secret; b=2".into()),
            ("Connection".into(), "x-remove-me".into()),
            ("X-Remove-Me".into(), "gone".into()),
            ("X-Keep".into(), "ok".into()),
        ]);
        let req = build_local_http_request(&ctx, &[]).unwrap();
        assert_eq!(req.headers().get("cookie").unwrap(), "a=1; b=2");
        assert!(req.headers().get("x-remove-me").is_none());
        assert_eq!(req.headers().get("x-keep").unwrap(), "ok");
    }
}
